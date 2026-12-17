use tuxup_core::{Action, IdempotencyCheck, Plan, Step, VerifyRetry};

use crate::error::CatalogError;
use crate::schema::{App, Catalog, UninstallStep};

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
    build_compose_plan_with_installed(app, &[], env_overrides, proxy_site)
}

/// Build a declarative Docker Compose deployment plan, validating against currently installed apps.
pub fn build_compose_plan_with_installed(
    app: &App,
    installed: &[&App],
    env_overrides: &[(String, String)],
    proxy_site: Option<&tuxup_core::ProxySiteConfig>,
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
    let mut compose = format!(
        "services:\n  {}:\n    image: {}\n    container_name: {}\n    restart: unless-stopped\n    labels:\n      managed-by: tuxup\n      tuxup.app: {}\n",
        app.id, app.image, app.id, app.id
    );
    if !app.ports.is_empty() {
        compose.push_str("    ports:\n");
        for p in &app.ports {
            compose.push_str(&format!("      - \"{}\"\n", p));
        }
    }
    if !app.volumes.is_empty() {
        compose.push_str("    volumes:\n");
        for v in &app.volumes {
            compose.push_str(&format!("      - {v}\n"));
        }
    }
    if !env_overrides.is_empty() {
        compose.push_str("    environment:\n");
        for (k, v) in env_overrides {
            let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
            compose.push_str(&format!("      {k}: \"{escaped}\"\n"));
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
    ];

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
    fn all_five_categories_and_builtin_apps_deploy_and_uninstall_via_mock_executor() {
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
            email: "admin@example.com".to_string(),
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
