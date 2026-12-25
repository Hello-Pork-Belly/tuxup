use tuxup_core::{Action, IdempotencyCheck, Plan, Step, VerifyRetry};

use crate::error::CatalogError;
use crate::schema::{App, Catalog, UninstallStep};

fn volume_owner_step(app: &App) -> Option<Step> {
    let owner = app.volume_owner.as_ref()?;
    let host_paths: Vec<String> = app
        .volumes
        .iter()
        .filter_map(|volume| volume.split_once(':').map(|(host, _)| host.to_string()))
        .collect();
    if host_paths.is_empty() {
        return None;
    }

    let check_script = r#"set -eu; owner="$1"; shift; uid="${owner%%:*}"; gid="${owner#*:}"; for dir do [ -d "$dir" ] || exit 1; if find "$dir" \( ! -uid "$uid" -o ! -gid "$gid" \) -print -quit | grep -q .; then exit 1; fi; done"#;
    let mut check_args = vec![
        "-c".to_string(),
        check_script.to_string(),
        "tuxup-volume-owner".to_string(),
        owner.clone(),
    ];
    check_args.extend(host_paths.iter().cloned());

    // Creating and recursively chowning these directories preserves existing data.
    let action_script =
        r#"set -eu; owner="$1"; shift; install -d -m 0755 -- "$@"; chown -R "$owner" -- "$@""#;
    let mut action_args = vec![
        "-c".to_string(),
        action_script.to_string(),
        "tuxup-volume-owner".to_string(),
        owner.clone(),
    ];
    action_args.extend(host_paths);

    Some(
        Step::new(
            format!("prepare-{}-data-dirs", app.id),
            format!(
                "Prepare {} data directories for the declared volume owner",
                app.name
            ),
            Action::Command {
                program: "sh".to_string(),
                args: action_args,
                sudo: true,
            },
            IdempotencyCheck::CommandSucceeds {
                program: "sh".to_string(),
                args: check_args,
            },
        )
        .with_sudo(true),
    )
}

/// Build the deterministic install plan for a catalog application.
pub fn build_plan(app: &App) -> Plan {
    let mut steps = Vec::new();
    steps.push(Step::new(
        format!("guard-{}", app.id),
        format!("Verify {} is not an unmanaged container", app.name),
        Action::CheckContainerOwnership {
            container: app.id.clone(),
            app_id: app.id.clone(),
            sudo: app.sudo,
            require_exists: false,
        },
        IdempotencyCheck::Always,
    ));
    if let Some(step) = volume_owner_step(app) {
        steps.push(step);
    }

    let mut args = vec![
        "run".to_string(),
        "-d".to_string(),
        "--name".to_string(),
        app.id.clone(),
        "--restart".to_string(),
        "unless-stopped".to_string(),
        "--memory".to_string(),
        format!("{}m", app.ram_mib),
        "--label".to_string(),
        "managed-by=tuxup".to_string(),
        "--label".to_string(),
        format!("tuxup.app={}", app.id),
    ];
    for port in &app.ports {
        args.push("-p".to_string());
        args.push(port.to_string());
    }
    for volume in &app.volumes {
        args.push("-v".to_string());
        args.push(volume.clone());
    }
    args.push(app.image.clone());

    let running = IdempotencyCheck::CommandOutputEquals {
        program: "docker".to_string(),
        args: vec![
            "inspect".to_string(),
            "-f".to_string(),
            "{{.State.Running}}|{{index .Config.Labels \"managed-by\"}}|{{index .Config.Labels \"tuxup.app\"}}".to_string(),
            app.id.clone(),
        ],
        expected: format!("true|tuxup|{}", app.id),
    };

    let install = Step::new(
        format!("install-{}", app.id),
        format!("Start {} container", app.name),
        Action::Command {
            program: "docker".to_string(),
            args,
            sudo: app.sudo,
        },
        running,
    )
    .with_rollback(Action::RemoveManagedContainer {
        name: app.id.clone(),
        app_id: app.id.clone(),
    });
    steps.push(install);

    if let Some(healthcheck) = &app.healthcheck {
        let probe = IdempotencyCheck::CommandSucceeds {
            program: "sh".to_string(),
            args: vec!["-c".to_string(), healthcheck.command.clone()],
        };
        steps.push(
            Step::new(
                format!("healthcheck-{}", app.id),
                format!("Verify {} healthcheck", app.name),
                Action::Command {
                    program: "sh".to_string(),
                    args: vec!["-c".to_string(), healthcheck.command.clone()],
                    sudo: app.sudo,
                },
                probe,
            )
            .with_read_only()
            .with_verify_retry(VerifyRetry::from_interval_seconds(
                healthcheck.interval_seconds,
            )),
        );
    }

    Plan::new(app.id.clone(), app.name.clone(), steps)
}

/// Build the clean uninstall plan declared by a catalog application.
pub fn build_uninstall_plan(app: &App) -> Result<Plan, CatalogError> {
    if app.uninstall.is_empty() {
        return Err(CatalogError::EmptyUninstallPlan(app.id.clone()));
    }

    let mut errors = Vec::new();
    for step in &app.uninstall {
        if let Err(reason) = step.validate_for_app(&app.id) {
            errors.push(reason);
        }
    }
    if !errors.is_empty() {
        return Err(CatalogError::Validation(errors));
    }

    let mut steps = Vec::with_capacity(app.uninstall.len() + 1);
    steps.push(Step::new(
        format!("guard-uninstall-{}", app.id),
        format!("Verify {} container ownership before uninstall", app.name),
        Action::CheckContainerOwnership {
            container: app.id.clone(),
            app_id: app.id.clone(),
            sudo: app.sudo,
            require_exists: true,
        },
        IdempotencyCheck::Always,
    ));
    for (index, uninstall) in app.uninstall.iter().enumerate() {
        let command = uninstall.canonical_command(&app.id);
        steps.push(
            Step::new(
                format!("uninstall-{}-{index}", app.id),
                format!("Uninstall {}: {command}", app.name),
                uninstall_action(app, uninstall),
                IdempotencyCheck::Always,
            )
            .with_sudo(app.sudo),
        );
    }
    Ok(Plan::new(
        format!("{}-uninstall", app.id),
        app.name.clone(),
        steps,
    ))
}

fn uninstall_action(app: &App, step: &UninstallStep) -> Action {
    match step {
        UninstallStep::RemoveManagedContainer
        | UninstallStep::DockerRmForce { .. }
        | UninstallStep::DockerRmForceLong { .. } => Action::RemoveManagedContainer {
            name: app.id.clone(),
            app_id: app.id.clone(),
        },
        UninstallStep::RmRf { path } => command_action(app, "rm", ["-rf", path]),
        UninstallStep::RmF { path } => command_action(app, "rm", ["-f", path]),
        UninstallStep::SystemctlDisableNow { unit } => {
            command_action(app, "systemctl", ["disable", "--now", unit])
        }
        UninstallStep::SystemctlDisable { unit } => {
            command_action(app, "systemctl", ["disable", unit])
        }
        UninstallStep::SystemctlStop { unit } => command_action(app, "systemctl", ["stop", unit]),
        UninstallStep::Unsupported { .. } => {
            unreachable!("uninstall steps are validated before actions are built")
        }
    }
}

fn command_action<const N: usize>(app: &App, program: &str, args: [&str; N]) -> Action {
    Action::Command {
        program: program.to_string(),
        args: args.into_iter().map(ToString::to_string).collect(),
        sudo: app.sudo,
    }
}

/// Resolve an app id to a plan, failing clearly when unknown.
pub fn plan_for(catalog: &Catalog, app_id: &str) -> Result<Plan, CatalogError> {
    let app = catalog
        .app(app_id)
        .ok_or_else(|| CatalogError::UnknownApp(app_id.to_string()))?;
    Ok(build_plan(app))
}

/// Resolve an app id to its clean uninstall plan.
pub fn uninstall_plan_for(catalog: &Catalog, app_id: &str) -> Result<Plan, CatalogError> {
    let app = catalog
        .app(app_id)
        .ok_or_else(|| CatalogError::UnknownApp(app_id.to_string()))?;
    build_uninstall_plan(app)
}

/// Validate host port conflicts and environment keys before deploying an app.
pub fn validate_app_deployment(
    app: &App,
    installed_apps: &[&App],
    env_overrides: &[(String, String)],
) -> Result<(), CatalogError> {
    let mut errors = Vec::new();
    for (k, _) in env_overrides {
        if k.trim().is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            errors.push(format!("invalid environment key `{k}`"));
        }
    }
    for existing in installed_apps {
        if existing.id == app.id {
            continue;
        }
        for p in &app.ports {
            if existing
                .ports
                .iter()
                .any(|ep| ep.host == p.host && ep.protocol == p.protocol)
            {
                errors.push(format!(
                    "host port {}/{:?} conflicts with installed app `{}`",
                    p.host, p.protocol, existing.id
                ));
            }
        }
    }
    if !errors.is_empty() {
        return Err(CatalogError::Validation(errors));
    }
    Ok(())
}

/// Build a declarative Docker Compose deployment plan for an app, optionally registering a Caddy site.
/// Build a declarative Docker Compose deployment plan with optional env overrides and Caddy proxy registration.
pub fn build_compose_plan(
    app: &App,
    env_overrides: &[(String, String)],
    proxy_site: Option<&tuxup_core::ProxySiteConfig>,
) -> Result<Plan, CatalogError> {
    build_compose_plan_with_deployment_option(app, &[], env_overrides, proxy_site, None)
}

/// Build a declarative Docker Compose deployment plan, validating against currently installed apps.
pub fn build_compose_plan_with_installed(
    app: &App,
    installed: &[&App],
    env_overrides: &[(String, String)],
    proxy_site: Option<&tuxup_core::ProxySiteConfig>,
) -> Result<Plan, CatalogError> {
    build_compose_plan_with_deployment_option(app, installed, env_overrides, proxy_site, None)
}

pub fn build_compose_plan_with_deployment_option(
    app: &App,
    installed: &[&App],
    env_overrides: &[(String, String)],
    proxy_site: Option<&tuxup_core::ProxySiteConfig>,
    deployment_option: Option<&str>,
) -> Result<Plan, CatalogError> {
    validate_app_deployment(app, installed, env_overrides)?;
    for (k, v) in env_overrides {
        if v.contains(['\n', '\r', '\0']) {
            return Err(CatalogError::Validation(vec![format!(
                "invalid control character in env value for `{k}`"
            )]));
        }
    }
    let compose_dir = std::path::PathBuf::from(format!("/opt/tuxup/apps/{}", app.id));
    let compose_file = compose_dir.join("docker-compose.yml");
    let selected_option = deployment_option.unwrap_or("lightweight-caddy-nginx");
    if app.id == "wordpress"
        && !["lightweight-caddy-nginx", "openlitespeed-lscache"].contains(&selected_option)
    {
        return Err(CatalogError::Validation(vec![format!(
            "unsupported WordPress deployment option `{selected_option}`"
        )]));
    }
    if let Some(option) = deployment_option.filter(|_| app.id != "wordpress") {
        return Err(CatalogError::Validation(vec![format!(
            "deployment options are not supported for `{}`: `{option}`",
            app.id
        )]));
    }
    let mut compose = if app.id == "wordpress" && selected_option == "openlitespeed-lscache" {
        format!("services:\n  wordpress:\n    image: wordpress:php8.3-apache\n    container_name: wordpress\n    restart: unless-stopped\n    labels:\n      managed-by: tuxup\n      tuxup.app: wordpress\n    mem_limit: {}m\n    environment:\n      WORDPRESS_DB_HOST: mariadb\n      WORDPRESS_DB_NAME: wordpress\n      WORDPRESS_DB_USER: wordpress\n      WORDPRESS_DB_PASSWORD: ${{WORDPRESS_DB_PASSWORD:?set WORDPRESS_DB_PASSWORD}}\n      WORDPRESS_CONFIG_EXTRA: \"define('WP_CACHE', true);\"\n      LSCACHE_ENABLED: \"true\"\n    volumes:\n      - /var/lib/tuxup/wordpress/html:/var/www/html\n    depends_on:\n      - mariadb\n  mariadb:\n    image: mariadb:11\n    restart: unless-stopped\n    mem_limit: 512m\n    environment:\n      MARIADB_DATABASE: wordpress\n      MARIADB_USER: wordpress\n      MARIADB_PASSWORD: ${{WORDPRESS_DB_PASSWORD:?set WORDPRESS_DB_PASSWORD}}\n      MARIADB_ROOT_PASSWORD: ${{MYSQL_ROOT_PASSWORD:?set MYSQL_ROOT_PASSWORD}}\n    volumes:\n      - /var/lib/tuxup/wordpress/db:/var/lib/mysql\n  openlitespeed:\n    image: litespeedtech/openlitespeed:latest\n    container_name: wordpress-openlitespeed\n    restart: unless-stopped\n    mem_limit: 512m\n    ports:\n      - \"8080:80\"\n    environment:\n      WORDPRESS_UPSTREAM: wordpress:80\n      LSCache: enabled\n    volumes:\n      - /var/lib/tuxup/wordpress/html:/var/www/vhosts/localhost/html\n  lscache-setup:\n    image: wordpress:cli\n    mem_limit: 64m\n    depends_on:\n      - wordpress\n    volumes:\n      - /var/lib/tuxup/wordpress/html:/var/www/html\n    entrypoint: [\"sh\", \"-c\"]\n    command: [\"until wp core is-installed --path=/var/www/html --allow-root; do sleep 5; done; wp plugin install litespeed-cache --activate --path=/var/www/html --allow-root\"]\n", app.ram_mib)
    } else {
        format!("services:\n  {}:\n    image: {}\n    container_name: {}\n    restart: unless-stopped\n    labels:\n      managed-by: tuxup\n      tuxup.app: {}\n", app.id, app.image, app.id, app.id)
    };
    let custom_wordpress_stack =
        app.id == "wordpress" && selected_option == "openlitespeed-lscache";
    if !custom_wordpress_stack {
        compose.push_str(&format!("    mem_limit: {}m\n", app.ram_mib));
    }
    if !custom_wordpress_stack && !app.ports.is_empty() {
        compose.push_str("    ports:\n");
        for p in &app.ports {
            compose.push_str(&format!("      - \"{}\"\n", p));
        }
    }
    if !custom_wordpress_stack && !app.volumes.is_empty() {
        compose.push_str("    volumes:\n");
        for v in &app.volumes {
            compose.push_str(&format!("      - {v}\n"));
        }
    }
    if !env_overrides.is_empty() {
        if custom_wordpress_stack {
            let mut additions = String::new();
            for (k, v) in env_overrides {
                let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
                additions.push_str(&format!("      {k}: \"{escaped}\"\n"));
            }
            compose = compose.replace(
                "      LSCACHE_ENABLED: \"true\"\n",
                &format!("      LSCACHE_ENABLED: \"true\"\n{additions}"),
            );
        } else {
            compose.push_str("    environment:\n");
            for (k, v) in env_overrides {
                let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
                compose.push_str(&format!("      {k}: \"{escaped}\"\n"));
            }
        }
    }

    let compose_file_str = compose_file.display().to_string();
    let compose_bak_str = format!("{compose_file_str}.bak");
    let mut steps = vec![
        Step::new(
            format!("guard-{}", app.id),
            format!("Verify {} is not an unmanaged container", app.name),
            Action::CheckContainerOwnership {
                container: app.id.clone(),
                app_id: app.id.clone(),
                sudo: app.sudo,
                require_exists: false,
            },
            IdempotencyCheck::Always,
        ),
        Step::new(
            format!("compose-backup-{}", app.id),
            format!("Snapshot existing Compose file for {}", app.name),
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "set -eu; src=\"$1\"; bak=\"$2\"; if [ -f \"$src\" ]; then cp -p \"$src\" \"$bak\"; else rm -f \"$bak\"; fi".to_string(),
                    "_".to_string(),
                    compose_file_str.clone(),
                    compose_bak_str.clone(),
                ],
                sudo: app.sudo,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                "set -eu; src=\"$1\"; bak=\"$2\"; if [ -f \"$bak\" ]; then mv \"$bak\" \"$src\"; else rm -f \"$src\"; fi".to_string(),
                "_".to_string(),
                compose_file_str.clone(),
                compose_bak_str.clone(),
            ],
            sudo: app.sudo,
        }),
        Step::new(
            format!("compose-write-{}", app.id),
            format!("Write declarative Compose file for {}", app.name),
            Action::WriteFile {
                path: compose_file.clone(),
                contents: compose,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::RemoveFile {
            path: compose_file.clone(),
        })
        .with_sudo(app.sudo),
    ];
    if let Some(step) = volume_owner_step(app) {
        steps.push(step);
    }
    steps.push(
        Step::new(
            format!("compose-up-{}", app.id),
            format!("Start {} via Docker Compose", app.name),
            Action::Command {
                program: "docker".to_string(),
                args: vec![
                    "compose".to_string(),
                    "-f".to_string(),
                    compose_file_str.clone(),
                    "up".to_string(),
                    "-d".to_string(),
                ],
                sudo: app.sudo,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                "set -eu; f=\"$1\"; bak=\"$2\"; if [ -f \"$bak\" ]; then cp -p \"$bak\" \"$f\" && docker compose -f \"$f\" up -d; else docker compose -f \"$f\" down; fi".to_string(),
                "_".to_string(),
                compose_file_str,
                compose_bak_str.clone(),
            ],
            sudo: app.sudo,
        })
        .with_sudo(app.sudo),
    );

    if let Some(healthcheck) = &app.healthcheck {
        let probe = IdempotencyCheck::CommandSucceeds {
            program: "sh".to_string(),
            args: vec!["-c".to_string(), healthcheck.command.clone()],
        };
        steps.push(
            Step::new(
                format!("healthcheck-{}", app.id),
                format!("Verify {} healthcheck", app.name),
                Action::Command {
                    program: "sh".to_string(),
                    args: vec!["-c".to_string(), healthcheck.command.clone()],
                    sudo: app.sudo,
                },
                probe,
            )
            .with_read_only()
            .with_verify_retry(VerifyRetry::from_interval_seconds(
                healthcheck.interval_seconds,
            )),
        );
    }

    if let Some(site) = proxy_site {
        let mut proxy_plan = tuxup_core::build_proxy_site_plan(site)
            .map_err(|e| CatalogError::Validation(vec![e.to_string()]))?;
        steps.append(&mut proxy_plan.steps);
    }

    steps.push(
        Step::new(
            format!("compose-cleanup-backup-{}", app.id),
            format!(
                "Remove temporary Compose backup for {} after verification",
                app.name
            ),
            Action::RemoveFile {
                path: std::path::PathBuf::from(compose_bak_str),
            },
            IdempotencyCheck::Always,
        )
        .with_sudo(app.sudo)
        .with_post_verify_cleanup(),
    );

    Ok(Plan::new(app.id.clone(), app.name.clone(), steps))
}

#[cfg(test)]
mod m2_tests {
    use super::*;
    use crate::load_builtin;
    use tuxup_core::{
        apply, preview, ApplyStatus, ExecutionGate, MockExecutor, ProxySiteConfig, SupportedOs,
    };

    #[test]
    fn all_four_categories_and_builtin_apps_deploy_and_uninstall_via_mock_executor() {
        let catalog = load_builtin().unwrap();
        assert!(catalog.apps.len() >= 13);
        let gate = ExecutionGate::allow(SupportedOs::DebianBookworm);
        for app in &catalog.apps {
            let mut exec = MockExecutor::new();
            exec.mark_satisfied(format!("healthcheck-{}", app.id));
            let plan = build_compose_plan(app, &[], None).unwrap();
            let prev = preview(&plan, &mut exec).unwrap();
            assert!(!prev.steps.is_empty(), "empty preview for {}", app.id);
            let res = apply(&plan, &mut exec, &gate).unwrap();
            assert_eq!(
                res.status,
                ApplyStatus::Applied,
                "failed apply for {}",
                app.id
            );

            let uplan = build_uninstall_plan(app).unwrap();
            let ures = apply(&uplan, &mut exec, &gate).unwrap();
            assert_eq!(
                ures.status,
                ApplyStatus::Applied,
                "failed uninstall for {}",
                app.id
            );
        }
    }

    #[test]
    fn declared_volume_owner_prepares_filebrowser_dirs_before_compose_up() {
        let catalog = load_builtin().unwrap();
        let filebrowser = catalog.app("filebrowser").unwrap();
        let plan =
            build_compose_plan_with_deployment_option(filebrowser, &[], &[], None, None).unwrap();
        let prepare_index = plan
            .steps
            .iter()
            .position(|step| step.id == "prepare-filebrowser-data-dirs")
            .unwrap();
        let compose_up_index = plan
            .steps
            .iter()
            .position(|step| step.id == "compose-up-filebrowser")
            .unwrap();
        let compose_write_index = plan
            .steps
            .iter()
            .position(|step| step.id == "compose-write-filebrowser")
            .unwrap();
        assert!(compose_write_index < prepare_index);
        assert_eq!(prepare_index + 1, compose_up_index);

        let prepare = &plan.steps[prepare_index];
        assert!(prepare.sudo);
        match &prepare.action {
            Action::Command {
                program,
                args,
                sudo,
            } => {
                assert_eq!(program, "sh");
                assert!(*sudo);
                assert!(args[1].contains("install -d -m 0755"));
                assert!(args[1].contains("chown -R"));
                assert!(args.contains(&"1000:1000".to_string()));
                assert!(args.contains(&"/var/lib/tuxup/filebrowser/db".to_string()));
                assert!(args.contains(&"/var/lib/tuxup/filebrowser/files".to_string()));
            }
            action => panic!("unexpected prepare action: {action:?}"),
        }
        match &prepare.idempotency {
            IdempotencyCheck::CommandSucceeds { program, args } => {
                assert_eq!(program, "sh");
                assert!(args[1].contains("find"));
                assert!(args[1].contains("-uid"));
                assert!(args[1].contains("-gid"));
            }
            check => panic!("unexpected owner idempotency check: {check:?}"),
        }

        let homepage = catalog.app("homepage").unwrap();
        let control =
            build_compose_plan_with_deployment_option(homepage, &[], &[], None, None).unwrap();
        assert!(!control
            .steps
            .iter()
            .any(|step| step.id == "prepare-homepage-data-dirs"));
    }

    #[test]
    fn wordpress_deployment_options_generate_distinct_compose_stacks() {
        let app = load_builtin().unwrap();
        let wordpress = app.app("wordpress").unwrap();
        let default =
            build_compose_plan_with_deployment_option(wordpress, &[], &[], None, None).unwrap();
        let ols = build_compose_plan_with_deployment_option(
            wordpress,
            &[],
            &[("CUSTOM_SETTING".into(), "enabled".into())],
            None,
            Some("openlitespeed-lscache"),
        )
        .unwrap();
        let content = |plan: &Plan| {
            plan.steps
                .iter()
                .find_map(|step| match &step.action {
                    Action::WriteFile { contents, .. } => Some(contents.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert!(content(&default).contains("image: wordpress:latest"));
        assert!(!content(&default).contains("openlitespeed:"));
        assert!(content(&ols).contains("image: litespeedtech/openlitespeed:latest"));
        assert!(content(&ols).contains("LSCACHE_ENABLED: \"true\""));
        let ols_compose = content(&ols);
        let wordpress_service = ols_compose.split("  mariadb:").next().unwrap();
        assert!(wordpress_service.contains("CUSTOM_SETTING: \"enabled\""));
        assert!(
            content(&ols).contains("lscache-setup:\n    image: wordpress:cli\n    mem_limit: 64m")
        );
        assert!(content(&ols).contains("image: mariadb:11"));
        assert!(content(&ols).contains("${WORDPRESS_DB_PASSWORD:?set WORDPRESS_DB_PASSWORD}"));
        assert!(content(&ols).contains("${MYSQL_ROOT_PASSWORD:?set MYSQL_ROOT_PASSWORD}"));
        assert_ne!(content(&default), content(&ols));
        assert!(build_compose_plan_with_deployment_option(
            wordpress,
            &[],
            &[],
            None,
            Some("bogus")
        )
        .is_err());
    }

    #[test]
    fn port_conflict_and_proxy_registration_are_validated() {
        let catalog = load_builtin().unwrap();
        let wp = catalog.app("wordpress").unwrap();
        let mut conflicting = wp.clone();
        conflicting.id = "other-web".to_string();
        assert!(validate_app_deployment(wp, &[&conflicting], &[]).is_err());
        assert!(
            validate_app_deployment(wp, &[], &[("BAD KEY".to_string(), "1".to_string())]).is_err()
        );

        let site = ProxySiteConfig {
            domain: "notes.example.com".to_string(),
            email: "admin@example.invalid".to_string(),
            upstream: "localhost:8080".to_string(),
            guide_url: None,
        };
        let plan = build_compose_plan(
            wp,
            &[("WORDPRESS_DB_NAME".to_string(), "wp".to_string())],
            Some(&site),
        )
        .unwrap();
        let mut exec = MockExecutor::new();
        exec.mark_satisfied("healthcheck-wordpress");
        let gate = ExecutionGate::allow(SupportedOs::DebianBookworm);
        let res = apply(&plan, &mut exec, &gate).unwrap();
        assert_eq!(res.status, ApplyStatus::Applied);
    }
}
