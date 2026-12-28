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
        UninstallStep::DockerComposeDown { compose_file } => {
            command_action(app, "docker", ["compose", "-f", compose_file, "down"])
        }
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

/// Build a reversible systemd-resolved DNS stub drop-in plan after an explicit local-DNS opt-in.
/// The plan checks TCP/UDP port 53 before writing and snapshots any prior drop-in for rollback.
pub fn build_adguard_dnsstub_plan() -> Plan {
    let path = "/etc/systemd/resolved.conf.d/tuxup-dnsstub.conf";
    let backup = "/etc/systemd/resolved.conf.d/tuxup-dnsstub.conf.tuxup-backup";
    let resolver_backup = "/etc/resolv.conf.tuxup-backup";
    let check_and_write = "set -eu; path=$1; backup=$2; resolver_backup=$3; command -v ss >/dev/null 2>&1 || { echo 'ss is required for a safe port-53 check' >&2; exit 1; }; listeners=$(ss -H -lntup 'sport = :53'); if [ -e \"$backup\" ] || [ -e \"$resolver_backup\" ]; then echo 'a prior DNS rollback marker exists; resolve it before retrying' >&2; exit 1; fi; if [ -n \"$listeners\" ] && ! printf '%s\\n' \"$listeners\" | grep -Eq 'systemd-resolve|systemd-resolved'; then echo 'port 53 is occupied by another service; refusing to change host DNS' >&2; exit 1; fi; if [ -n \"$listeners\" ] && ! { readlink /etc/resolv.conf 2>/dev/null || true; } | grep -q 'stub-resolv.conf'; then echo '/etc/resolv.conf is not the systemd-resolved stub; refusing unsafe host DNS change' >&2; exit 1; fi; mkdir -p /etc/systemd/resolved.conf.d; if [ -e \"$path\" ] && [ ! -e \"$backup\" ]; then cp -p \"$path\" \"$backup\"; fi; if [ ! -e \"$path\" ]; then printf '[Resolve]\\nDNSStubListener=no\\n' > \"$path\"; fi; if [ -n \"$listeners\" ] && [ ! -e \"$resolver_backup\" ]; then cp -a /etc/resolv.conf \"$resolver_backup\"; ln -sfn /run/systemd/resolve/resolv.conf /etc/resolv.conf; fi; systemctl restart systemd-resolved";
    let rollback = "set -eu; path=$1; backup=$2; resolver_backup=$3; if [ -e \"$backup\" ]; then mv \"$backup\" \"$path\"; else rm -f \"$path\"; fi; if [ -e \"$resolver_backup\" ]; then rm -f /etc/resolv.conf; mv \"$resolver_backup\" /etc/resolv.conf; fi; systemctl restart systemd-resolved";
    Plan::new(
        "adguard-home-dns",
        "AdGuard Home local DNS",
        vec![Step::new(
            "adguard-dnsstub-opt-in",
            "Check port 53 and configure a reversible systemd-resolved drop-in",
            Action::Command {
                program: "sh".into(),
                args: vec![
                    "-c".into(),
                    check_and_write.into(),
                    "_".into(),
                    path.into(),
                    backup.into(),
                    resolver_backup.into(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "sh".into(),
            args: vec![
                "-c".into(),
                rollback.into(),
                "_".into(),
                path.into(),
                backup.into(),
                resolver_backup.into(),
            ],
            sudo: true,
        })],
    )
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
    build_compose_plan_with_wordpress_config(
        app,
        installed,
        env_overrides,
        proxy_site,
        deployment_option,
        &tuxup_core::WordPressConfig::default(),
    )
}

pub fn build_compose_plan_with_media_proxy(
    app: &App,
    installed: &[&App],
    env_overrides: &[(String, String)],
    proxy: &tuxup_core::ProxyEngineConfig,
) -> Result<Plan, CatalogError> {
    if app.id != "jellyfin" {
        return Err(CatalogError::Validation(vec![
            "media proxy integration is only available for Jellyfin".into(),
        ]));
    }
    build_compose_plan_with_proxy_profile(
        app,
        installed,
        env_overrides,
        proxy,
        tuxup_core::ProxyProfile::MediaStreaming,
        "localhost:8096",
    )
}

pub fn build_compose_plan_with_proxy_profile(
    app: &App,
    installed: &[&App],
    env_overrides: &[(String, String)],
    proxy: &tuxup_core::ProxyEngineConfig,
    profile: tuxup_core::ProxyProfile,
    upstream: &str,
) -> Result<Plan, CatalogError> {
    let mut plan =
        build_compose_plan_with_deployment_option(app, installed, env_overrides, None, None)?;
    let mut app_proxy = proxy.clone();
    app_proxy.profile = profile;
    app_proxy.upstream = Some(upstream.to_string());
    let mut proxy_plan = tuxup_core::build_proxy_engine_plan_with_installed(&app_proxy, None)
        .map_err(|error| CatalogError::Validation(vec![error.to_string()]))?;
    plan.steps.append(&mut proxy_plan.steps);
    Ok(plan)
}

pub fn build_compose_plan_with_wordpress_config(
    app: &App,
    installed: &[&App],
    env_overrides: &[(String, String)],
    proxy_site: Option<&tuxup_core::ProxySiteConfig>,
    deployment_option: Option<&str>,
    wordpress_config: &tuxup_core::WordPressConfig,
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
    if app.id == "wordpress" && selected_option != "lightweight-caddy-nginx" {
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
    let custom_wordpress_stack = app.id == "wordpress";
    let custom_jellyfin_stack = app.id == "jellyfin";
    let custom_umami_stack = app.id == "umami";
    let custom_immich_stack = app.id == "immich";
    let custom_adguard_stack = app.id == "adguard-home";
    let mut compose = if custom_immich_stack {
        "services:\n  immich-server:\n    image: ghcr.io/immich-app/immich-server:release\n    container_name: immich-server\n    restart: unless-stopped\n    mem_limit: 2048m\n    depends_on:\n      - redis\n      - database\n    ports:\n      - \"127.0.0.1:2283:2283\"\n    environment:\n      DB_HOSTNAME: database\n      DB_USERNAME: ${DB_USERNAME:-postgres}\n      DB_PASSWORD: ${DB_PASSWORD:?Set DB_PASSWORD in the environment file}\n      DB_DATABASE_NAME: ${DB_DATABASE_NAME:-immich}\n      REDIS_HOSTNAME: redis\n    volumes:\n      - /var/lib/tuxup/immich/upload:/usr/src/app/upload\n    labels:\n      managed-by: tuxup\n      tuxup.app: immich\n  redis:\n    image: redis:7-alpine\n    container_name: immich-redis\n    restart: unless-stopped\n    mem_limit: 256m\n    labels:\n      managed-by: tuxup\n      tuxup.app: immich\n  immich-machine-learning:\n    image: ghcr.io/immich-app/immich-machine-learning:release\n    container_name: immich-machine-learning\n    restart: unless-stopped\n    mem_limit: 1024m\n    profiles: [machine-learning]\n    labels:\n      managed-by: tuxup\n      tuxup.app: immich\n  database:\n    image: tensorchord/pgvecto-rs:pg14-v0.2.0\n    container_name: immich-database\n    restart: unless-stopped\n    mem_limit: 1024m\n    environment:\n      POSTGRES_USER: ${DB_USERNAME:-postgres}\n      POSTGRES_PASSWORD: ${DB_PASSWORD:?Set DB_PASSWORD in the environment file}\n      POSTGRES_DB: ${DB_DATABASE_NAME:-immich}\n    volumes:\n      - /var/lib/tuxup/immich/postgres:/var/lib/postgresql/data\n    labels:\n      managed-by: tuxup\n      tuxup.app: immich\n".to_string()
    } else if custom_adguard_stack {
        "services:\n  adguard-home:\n    image: adguard/adguardhome:latest\n    container_name: adguard-home\n    restart: unless-stopped\n    mem_limit: 128m\n    memswap_limit: 128m\n    ports:\n      - \"127.0.0.1:3003:3000\"\n      - \"127.0.0.1:3004:80\"\n    volumes:\n      - /var/lib/tuxup/adguard-home/work:/opt/adguardhome/work\n      - /var/lib/tuxup/adguard-home/conf:/opt/adguardhome/conf\n    labels:\n      managed-by: tuxup\n      tuxup.app: adguard-home\n".to_string()
    } else if custom_umami_stack {
        "services:\n  umami:\n    image: ghcr.io/umami-software/umami:postgresql-latest\n    container_name: umami\n    restart: unless-stopped\n    mem_limit: 256m\n    depends_on:\n      db:\n        condition: service_healthy\n    environment:\n      DATABASE_URL: postgresql://umami:${DB_PASSWORD}@db:5432/umami\n      APP_SECRET: ${APP_SECRET}\n    ports:\n      - \"127.0.0.1:3002:3000\"\n    labels:\n      managed-by: tuxup\n      tuxup.app: umami\n  db:\n    image: postgres:16-alpine\n    container_name: umami-db\n    restart: unless-stopped\n    mem_limit: 256m\n    environment:\n      POSTGRES_DB: umami\n      POSTGRES_USER: umami\n      POSTGRES_PASSWORD: ${DB_PASSWORD}\n      POSTGRES_INITDB_ARGS: --data-checksums\n    command: postgres -c shared_buffers=64MB -c max_connections=20 -c work_mem=4MB -c maintenance_work_mem=32MB\n    healthcheck:\n      test: [\"CMD-SHELL\", \"pg_isready -U umami -d umami\"]\n      interval: 10s\n      timeout: 5s\n      retries: 5\n    volumes:\n      - /var/lib/tuxup/umami/postgres:/var/lib/postgresql/data\n    labels:\n      managed-by: tuxup\n      tuxup.app: umami\n".to_string()
    } else if custom_wordpress_stack {
        tuxup_core::render_compose_services(wordpress_config)
    } else if custom_jellyfin_stack {
        tuxup_core::render_jellyfin_compose_service()
    } else {
        format!("services:\n  {}:\n    image: {}\n    container_name: {}\n    restart: unless-stopped\n    labels:\n      managed-by: tuxup\n      tuxup.app: {}\n", app.id, app.image, app.id, app.id)
    };
    if !custom_wordpress_stack
        && !custom_jellyfin_stack
        && !custom_umami_stack
        && !custom_immich_stack
        && !custom_adguard_stack
    {
        let container_ram_mib = if app.id == "halo" { 1536 } else { app.ram_mib };
        compose.push_str(&format!("    mem_limit: {container_ram_mib}m\n"));
        if matches!(
            app.id.as_str(),
            "vaultwarden" | "uptime-kuma" | "ghost" | "n8n" | "halo"
        ) {
            compose.push_str(&format!("    memswap_limit: {container_ram_mib}m\n"));
        }
    }
    if !custom_wordpress_stack
        && !custom_jellyfin_stack
        && !custom_umami_stack
        && !custom_immich_stack
        && !custom_adguard_stack
        && !app.ports.is_empty()
    {
        compose.push_str("    ports:\n");
        for p in &app.ports {
            compose.push_str(&format!("      - \"{}\"\n", p));
        }
    }
    if !custom_wordpress_stack
        && !custom_jellyfin_stack
        && !custom_umami_stack
        && !custom_immich_stack
        && !custom_adguard_stack
        && !app.volumes.is_empty()
    {
        compose.push_str("    volumes:\n");
        for v in &app.volumes {
            compose.push_str(&format!("      - {v}\n"));
        }
    }
    if app.id == "n8n" {
        compose.push_str("    environment:\n      N8N_SECURE_COOKIE: \"true\"\n      WEBHOOK_URL: ${WEBHOOK_URL:-https://localhost/}\n      GENERIC_TIMEZONE: ${GENERIC_TIMEZONE:-Etc/UTC}\n");
    }
    if app.id == "halo" {
        compose.push_str("    environment:\n      JVM_OPTS: \"-Xms256m -Xmx1024m\"\n");
    }
    if app.id == "vaultwarden" {
        compose.push_str(
            "    environment:\n      SIGNUPS_ALLOWED: 'false'\n      WEBSOCKET_ENABLED: 'true'\n",
        );
    }
    if app.id == "ghost" {
        compose.push_str("    environment:\n      url: ${GHOST_URL:-http://localhost:2368}\n      database__client: sqlite3\n      mail__transport: ${GHOST_MAIL_TRANSPORT:-SMTP}\n      mail__options__host: ${GHOST_MAIL_HOST:-}\n      mail__options__port: ${GHOST_MAIL_PORT:-587}\n      mail__options__auth__user: ${GHOST_MAIL_USER:-}\n      mail__options__auth__pass: ${GHOST_MAIL_PASSWORD:-}\n      mail__from: ${GHOST_MAIL_FROM:-}\n");
        if let Some((_, url)) = env_overrides.iter().find(|(key, _)| key == "url") {
            let escaped = url.replace('\\', "\\\\").replace('"', "\\\"");
            compose = compose.replace(
                "url: ${GHOST_URL:-http://localhost:2368}",
                &format!("url: \"{escaped}\""),
            );
        }
    }
    if custom_immich_stack {
        if let Some((_, enabled)) = env_overrides
            .iter()
            .find(|(key, _)| key == "enable_machine_learning")
        {
            if enabled == "true" {
                compose = compose.replace("    profiles: [machine-learning]\n", "");
            }
        }
    }
    if !env_overrides.is_empty()
        && !custom_umami_stack
        && !custom_immich_stack
        && !custom_adguard_stack
    {
        if custom_wordpress_stack {
            let mut additions = String::new();
            for (k, v) in env_overrides {
                let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
                additions.push_str(&format!("      {k}: \"{escaped}\"\n"));
            }
            compose = compose.replace("    volumes:\n", &format!("{additions}    volumes:\n"));
        } else {
            if !compose.contains("    environment:\n") {
                compose.push_str("    environment:\n");
            }
            for (k, v) in env_overrides {
                if (app.id == "ghost" && k == "url") || (app.id == "n8n" && k == "WEBHOOK_URL") {
                    let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
                    let key = if app.id == "ghost" {
                        "url: ${GHOST_URL:-http://localhost:2368}"
                    } else {
                        "WEBHOOK_URL: ${WEBHOOK_URL:-https://localhost/}"
                    };
                    compose = compose.replace(key, &format!("{k}: \"{escaped}\""));
                    continue;
                }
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
    if app.id == "jellyfin" {
        let preset = tuxup_core::build_jellyfin_preset_plan();
        steps.extend(preset.steps);
    }
    if app.id == "wordpress" {
        let root = "/var/lib/tuxup/wordpress/html";
        let mut setup = vec![Step::new(
            "wordpress-preset-directory",
            "Create WordPress preset directories",
            Action::Command {
                program: "install".into(),
                args: vec![
                    "-d".into(),
                    "-m".into(),
                    "0755".into(),
                    root.into(),
                    format!("{root}/{0}", tuxup_core::MU_PLUGIN_DIR),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_sudo(true)];
        setup.push(
            Step::new(
                "wordpress-write-config-additions",
                "Write secure WordPress configuration additions",
                Action::WriteFile {
                    path: std::path::PathBuf::from(format!("{root}/wp-config-tuxup.php")),
                    contents: tuxup_core::render_wp_config_defines(wordpress_config),
                },
                IdempotencyCheck::Always,
            )
            .with_rollback(Action::RemoveFile {
                path: std::path::PathBuf::from(format!("{root}/wp-config-tuxup.php")),
            })
            .with_sudo(true),
        );
        for (name, contents) in tuxup_core::mu_plugin_templates() {
            setup.push(
                Step::new(
                    format!("wordpress-write-mu-{}", name.trim_end_matches(".php")),
                    format!("Write WordPress MU module {name}"),
                    Action::WriteFile {
                        path: std::path::PathBuf::from(format!(
                            "{root}/{}/{name}",
                            tuxup_core::MU_PLUGIN_DIR
                        )),
                        contents: contents.to_string(),
                    },
                    IdempotencyCheck::Always,
                )
                .with_rollback(Action::RemoveFile {
                    path: std::path::PathBuf::from(format!(
                        "{root}/{}/{name}",
                        tuxup_core::MU_PLUGIN_DIR
                    )),
                })
                .with_sudo(true),
            );
        }
        setup.push(Step::new(
            "wordpress-generate-db-secrets",
            "Create private database credentials without prompting during install",
            Action::Command {
                program: "sh".into(),
                args: vec![
                    "-c".into(),
                    r#"set -eu; dir="$1"; env_file="$dir/.env"; if [ ! -f "$env_file" ]; then umask 077; printf 'WORDPRESS_DB_PASSWORD=%s\nMYSQL_ROOT_PASSWORD=%s\n' "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" > "$env_file"; fi"#.into(),
                    "_".into(),
                    compose_dir.display().to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        ).with_sudo(true));
        let insert_at = steps.len();
        steps.splice(insert_at..insert_at, setup);
    }
    if let Some(step) = volume_owner_step(app) {
        steps.push(step);
    }
    if custom_umami_stack {
        steps.push(Step::new(
            "umami-private-env",
            "Create private Umami secrets when no environment file exists",
            Action::Command {
                program: "sh".into(),
                args: vec![
                    "-c".into(),
                    r#"set -eu; dir="$1"; env_file="$dir/.env"; if [ ! -e "$env_file" ]; then install -d -m 0750 "$dir"; umask 077; printf 'APP_SECRET=%s\nDB_PASSWORD=%s\n' "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" > "$env_file"; fi; chmod 0600 "$env_file""#.into(),
                    "_".into(),
                    compose_dir.display().to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        ).with_sudo(true));
    }
    if app.id == "ghost" {
        steps.push(Step::new(
            "ghost-mail-env",
            "Create a private optional transactional mail environment file",
            Action::Command {
                program: "sh".into(),
                args: vec![
                    "-c".into(),
                    r#"set -eu; dir="$1"; env_file="$dir/.env"; if [ ! -e "$env_file" ]; then install -d -m 0750 "$dir"; umask 077; printf '%s\n' 'GHOST_MAIL_TRANSPORT=SMTP' 'GHOST_MAIL_HOST=' 'GHOST_MAIL_PORT=587' 'GHOST_MAIL_USER=' 'GHOST_MAIL_PASSWORD=' 'GHOST_MAIL_FROM=' > "$env_file"; fi; chmod 0600 "$env_file""#.into(),
                    "_".into(),
                    compose_dir.display().to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        ).with_sudo(true));
    }
    if app.id == "vaultwarden" {
        steps.push(Step::new(
            "vaultwarden-backup-units",
            "Install a flock-guarded seven-day local data backup timer",
            Action::Command {
                program: "sh".into(),
                args: vec![
                    "-c".into(),
                    r#"set -eu; install -d -m 0700 /var/backups/tuxup; if [ ! -e /etc/default/tuxup-vaultwarden-backup ]; then printf '%s\n' 'DATA_DIR=/var/lib/tuxup/vaultwarden' 'BACKUP_DIR=/var/backups/tuxup' 'RETENTION_DAYS=7' > /etc/default/tuxup-vaultwarden-backup; chmod 0600 /etc/default/tuxup-vaultwarden-backup; fi; if [ ! -e /usr/local/sbin/tuxup-vaultwarden-backup ]; then printf '%s\n' '#!/bin/sh' 'set -eu' '. /etc/default/tuxup-vaultwarden-backup' 'exec 9>/run/lock/tuxup-vaultwarden-backup.lock' 'flock -n 9 || exit 0' 'stamp=$(date -u +%Y%m%dT%H%M%SZ)' 'archive="$BACKUP_DIR/vaultwarden-$stamp.tar.gz"' 'umask 077' 'stage=$(mktemp -d "$BACKUP_DIR/.vaultwarden-stage.XXXXXX")' 'was_running=$(docker inspect -f "{{.State.Running}}" vaultwarden)' 'restart_container() { if [ "$was_running" = true ]; then docker start vaultwarden >/dev/null; fi; }' 'cleanup() { rm -rf "$stage"; restart_container; }' 'trap cleanup EXIT HUP INT TERM' 'if [ "$was_running" = true ]; then docker stop vaultwarden >/dev/null; fi' 'cp -a "$DATA_DIR/." "$stage/"' 'tar -czf "$archive" -C "$stage" .' 'chmod 0600 "$archive"' 'find "$BACKUP_DIR" -type f -name "vaultwarden-*.tar.gz" -mtime +"$RETENTION_DAYS" -delete' > /usr/local/sbin/tuxup-vaultwarden-backup; chmod 0750 /usr/local/sbin/tuxup-vaultwarden-backup; fi; if [ ! -e /etc/systemd/system/tuxup-vaultwarden-backup.service ]; then printf '%s\n' '[Unit]' 'Description=Back up local Vaultwarden data' '[Service]' 'Type=oneshot' 'ExecStart=/usr/local/sbin/tuxup-vaultwarden-backup' > /etc/systemd/system/tuxup-vaultwarden-backup.service; fi; if [ ! -e /etc/systemd/system/tuxup-vaultwarden-backup.timer ]; then printf '%s\n' '[Unit]' 'Description=Daily Vaultwarden backup' '[Timer]' 'OnCalendar=daily' 'Persistent=true' '[Install]' 'WantedBy=timers.target' > /etc/systemd/system/tuxup-vaultwarden-backup.timer; fi; systemctl daemon-reload; systemctl enable --now tuxup-vaultwarden-backup.timer"#.into(),
                    "_".into(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        ).with_sudo(true));
    }
    if custom_immich_stack {
        steps.push(Step::new(
            "immich-private-env",
            "Create private database credentials only when the environment file is absent",
            Action::Command {
                program: "sh".into(),
                args: vec!["-c".into(), r#"set -eu; dir="$1"; env_file="$dir/.env"; marker="$dir/.tuxup-created-env"; if [ ! -e "$env_file" ]; then install -d -m 0750 "$dir"; umask 077; printf 'DB_USERNAME=postgres\nDB_PASSWORD=%s\nDB_DATABASE_NAME=immich\n' "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')" > "$env_file"; touch "$marker"; chmod 0600 "$env_file" "$marker"; fi"#.into(), "_".into(), compose_dir.display().to_string()],
                sudo: true,
            },
            IdempotencyCheck::Always,
        ).with_rollback(Action::Command {
            program: "sh".into(),
            args: vec!["-c".into(), "set -eu; env_file=\"$1/.env\"; marker=\"$1/.tuxup-created-env\"; if [ -e \"$marker\" ]; then rm -f \"$env_file\" \"$marker\"; fi".into(), "_".into(), compose_dir.display().to_string()],
            sudo: true,
        }).with_sudo(true));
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
    if app.id == "wordpress" {
        let unit_dir = std::path::PathBuf::from("/etc/systemd/system");
        for (id, name, contents) in [
            (
                "wordpress-cron-service",
                "tuxup-wp-cron.service",
                tuxup_core::render_systemd_service("/opt/tuxup/apps/wordpress"),
            ),
            (
                "wordpress-cron-timer",
                "tuxup-wp-cron.timer",
                tuxup_core::render_systemd_timer(),
            ),
        ] {
            steps.push(
                Step::new(
                    id,
                    format!("Install {name}"),
                    Action::WriteFile {
                        path: unit_dir.join(name),
                        contents,
                    },
                    IdempotencyCheck::Always,
                )
                .with_rollback(Action::RemoveFile {
                    path: unit_dir.join(name),
                })
                .with_sudo(true),
            );
        }
        steps.push(
            Step::new(
                "wordpress-enable-cron-timer",
                "Reload systemd units",
                Action::Command {
                    program: "systemctl".into(),
                    args: vec!["daemon-reload".into()],
                    sudo: true,
                },
                IdempotencyCheck::Always,
            )
            .with_sudo(true),
        );
        steps.push(
            Step::new(
                "wordpress-start-cron-timer",
                "Start the WordPress systemd cron timer",
                Action::Command {
                    program: "systemctl".into(),
                    args: vec![
                        "enable".into(),
                        "--now".into(),
                        "tuxup-wp-cron.timer".into(),
                    ],
                    sudo: true,
                },
                IdempotencyCheck::Always,
            )
            .with_sudo(true),
        );
        steps.push(
            Step::new(
                "wordpress-config-mode",
                "Restrict wp-config.php permissions",
                Action::Command {
                    program: "chmod".into(),
                    args: vec![
                        tuxup_core::WP_CONFIG_MODE.into(),
                        "/var/lib/tuxup/wordpress/html/wp-config.php".into(),
                    ],
                    sudo: true,
                },
                IdempotencyCheck::Always,
            )
            .with_sudo(true),
        );
        let mut backup = tuxup_core::wordpress_backup_config(
            "/var/lib/tuxup".into(),
            "/var/lib/tuxup/wordpress".into(),
            "/var/backups/tuxup-wordpress.tar.gz".into(),
        );
        backup.retention_days = wordpress_config.backup_retention_days;
        steps.extend(
            tuxup_core::build_backup_plan(&backup)
                .map_err(|e| CatalogError::Validation(vec![e.to_string()]))?
                .steps,
        );
    }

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
    if app.id == "wordpress" {
        if let Some(domain) = wordpress_config.domain.as_deref() {
            let profile_plan =
                tuxup_core::build_proxy_engine_plan(&tuxup_core::ProxyEngineConfig {
                    engine: tuxup_core::ProxyEngine::Nginx,
                    ssl: tuxup_core::SslMode::HttpOnly,
                    domain: Some(domain.to_string()),
                    upstream: Some("localhost:8080".into()),
                    profile: tuxup_core::ProxyProfile::WordPressHardened,
                    ..Default::default()
                })
                .map_err(|e| CatalogError::Validation(vec![e.to_string()]))?;
            steps.extend(profile_plan.steps);
        }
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
    fn guarded_presets_emit_safe_compose_and_preservation_markers() {
        let catalog = load_builtin().unwrap();
        let compose = |id: &str| {
            let app = catalog.app(id).unwrap();
            let plan = build_compose_plan(app, &[], None).unwrap();
            plan.steps
                .iter()
                .find_map(|step| match &step.action {
                    Action::WriteFile { contents, .. } if contents.starts_with("services:") => {
                        Some(contents)
                    }
                    _ => None,
                })
                .unwrap()
                .clone()
        };
        let adguard = compose("adguard-home");
        assert!(adguard.contains("127.0.0.1:3003:3000"));
        assert!(adguard.contains("127.0.0.1:3004:80"));
        assert!(adguard.contains("mem_limit: 128m"));
        assert!(!adguard.contains("53:53"));
        assert!(!adguard.contains("53/udp"));
        let n8n = compose("n8n");
        assert!(n8n.contains("mem_limit: 1024m"));
        assert!(n8n.contains("memswap_limit: 1024m"));
        assert!(n8n.contains("127.0.0.1:5678:5678"));
        assert!(n8n.contains("N8N_SECURE_COOKIE: ") && n8n.contains("true"));
        assert!(n8n.contains("WEBHOOK_URL:"));
        assert!(n8n.contains("GENERIC_TIMEZONE:"));
        let halo = compose("halo");
        assert!(halo.contains("mem_limit: 1536m"));
        assert!(halo.contains("memswap_limit: 1536m"));
        assert!(halo.contains("JVM_OPTS:") && halo.contains("-Xms256m -Xmx1024m"));
        assert!(halo.contains("127.0.0.1:8091:8090"));
        let immich_plan = build_compose_plan(catalog.app("immich").unwrap(), &[], None).unwrap();
        let env_action = immich_plan
            .steps
            .iter()
            .find(|step| step.id == "immich-private-env")
            .unwrap();
        let Action::Command { args, .. } = &env_action.action else {
            panic!("expected command")
        };
        assert!(args[1].contains("[ ! -e"));
        assert!(args[1].contains(".tuxup-created-env"));
        assert!(env_action.rollback.is_some());
    }

    #[test]
    fn immich_machine_learning_is_opt_in_and_all_services_are_bounded() {
        let app = load_builtin().unwrap().app("immich").unwrap().clone();
        let disabled = build_compose_plan(&app, &[], None).unwrap();
        let enabled = build_compose_plan_with_wordpress_config(
            &app,
            &[],
            &[("enable_machine_learning".into(), "true".into())],
            None,
            None,
            &tuxup_core::WordPressConfig::default(),
        )
        .unwrap();
        let disabled_text = disabled
            .steps
            .iter()
            .find_map(|step| match &step.action {
                Action::WriteFile { contents, .. } if contents.contains("services:") => {
                    Some(contents)
                }
                _ => None,
            })
            .unwrap();
        let enabled_text = enabled
            .steps
            .iter()
            .find_map(|step| match &step.action {
                Action::WriteFile { contents, .. } if contents.contains("services:") => {
                    Some(contents)
                }
                _ => None,
            })
            .unwrap();
        assert!(disabled_text.contains("mem_limit: 2048m"));
        assert!(disabled_text.contains("mem_limit: 256m"));
        assert!(disabled_text.contains("mem_limit: 1024m"));
        assert!(disabled_text.contains("profiles: [machine-learning]"));
        assert!(!disabled_text.contains("IMMICH_MACHINE_LEARNING_ENABLED"));
        assert!(!enabled_text.contains("profiles: [machine-learning]"));
        assert!(enabled_text.contains("image: ghcr.io/immich-app/immich-machine-learning:release"));
    }

    #[test]
    fn adguard_dnsstub_opt_in_plan_checks_port_and_has_rollback() {
        let plan = build_adguard_dnsstub_plan();
        let step = &plan.steps[0];
        let Action::Command { args, .. } = &step.action else {
            panic!("expected shell command")
        };
        let command = &args[1];
        assert!(command.contains("ss -H -lntup 'sport = :53'"));
        assert!(command.contains("command -v ss"));
        assert!(command.contains("readlink /etc/resolv.conf 2>/dev/null || true"));
        assert!(command.contains(
            "/etc/resolv.conf is not the systemd-resolved stub; refusing unsafe host DNS change"
        ));
        assert!(command.contains("port 53 is occupied by another service; refusing"));
        assert!(command.contains("if [ ! -e"));
        assert!(command.contains("DNSStubListener=no"));
        let rollback = step.rollback.as_ref().expect("rollback marker").to_string();
        assert!(rollback.contains("tuxup-backup"));
        assert!(rollback.contains("systemctl restart systemd-resolved"));
        assert_eq!(plan.app_id, "adguard-home-dns");
    }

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
    fn lightweight_presets_emit_loopback_compose_and_private_runtime_setup() {
        let catalog = load_builtin().unwrap();
        for (id, memory, port) in [
            ("vaultwarden", "256m", "127.0.0.1:8222:80"),
            ("uptime-kuma", "256m", "127.0.0.1:3001:3001"),
            ("ghost", "512m", "127.0.0.1:2368:2368"),
        ] {
            let plan = build_compose_plan(catalog.app(id).unwrap(), &[], None).unwrap();
            let compose = plan
                .steps
                .iter()
                .find_map(|step| match &step.action {
                    Action::WriteFile { path, contents }
                        if path.ends_with("docker-compose.yml") =>
                    {
                        Some(contents)
                    }
                    _ => None,
                })
                .unwrap();
            assert!(compose.contains(&format!("mem_limit: {memory}")));
            assert!(compose.contains(port));
            assert!(compose.contains(&format!("memswap_limit: {memory}")));
            if id == "ghost" {
                assert!(compose.contains("database__client: sqlite3"));
                assert!(compose.contains("GHOST_MAIL_PASSWORD"));
            }
        }
        let vaultwarden =
            build_compose_plan(catalog.app("vaultwarden").unwrap(), &[], None).unwrap();
        let compose = vaultwarden
            .steps
            .iter()
            .find_map(|step| match &step.action {
                Action::WriteFile { contents, .. } if contents.contains("SIGNUPS_ALLOWED") => {
                    Some(contents)
                }
                _ => None,
            })
            .unwrap();
        assert!(compose.contains("SIGNUPS_ALLOWED: 'false'"));
        assert!(compose.contains("WEBSOCKET_ENABLED: 'true'"));
        let backup = vaultwarden
            .steps
            .iter()
            .find(|step| step.id == "vaultwarden-backup-units")
            .unwrap();
        let backup_script = match &backup.action {
            Action::Command { args, .. } => args.join(" "),
            _ => panic!("unexpected backup action"),
        };
        assert!(backup_script.contains("flock -n 9"));
        assert!(backup_script.contains("RETENTION_DAYS=7"));
        assert!(backup_script.contains("mktemp -d"));
        assert!(backup_script.contains("docker stop vaultwarden"));
        assert!(backup_script.contains("docker start vaultwarden"));
        assert!(backup_script.contains("cp -a"));
        assert!(backup_script.contains("$stage/"));
        assert!(backup_script.contains("chmod 0600"));

        let ghost = build_compose_plan(catalog.app("ghost").unwrap(), &[], None).unwrap();
        assert!(ghost.steps.iter().any(|step| step.id == "ghost-mail-env"));

        let umami = build_compose_plan(catalog.app("umami").unwrap(), &[], None).unwrap();
        let compose = umami
            .steps
            .iter()
            .find_map(|step| match &step.action {
                Action::WriteFile { contents, .. } if contents.contains("APP_SECRET") => {
                    Some(contents)
                }
                _ => None,
            })
            .unwrap();
        assert!(compose.contains("ghcr.io/umami-software/umami:postgresql-latest"));
        assert!(compose.contains("postgres:16-alpine"));
        assert!(compose.contains("127.0.0.1:3002:3000"));
        assert!(compose.contains("mem_limit: 256m"));
        assert!(umami
            .steps
            .iter()
            .any(|step| step.id == "umami-private-env"));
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
    fn wordpress_install_plan_contains_zero_bloat_preset_artifacts() {
        let catalog = load_builtin().unwrap();
        let wordpress = catalog.app("wordpress").unwrap();
        let default = build_compose_plan_with_wordpress_config(
            wordpress,
            &[],
            &[],
            None,
            None,
            &tuxup_core::WordPressConfig::default(),
        )
        .unwrap();
        let find_file = |plan: &Plan, suffix: &str| {
            plan.steps
                .iter()
                .find_map(|step| match &step.action {
                    Action::WriteFile { path, contents }
                        if path.to_string_lossy().ends_with(suffix) =>
                    {
                        Some(contents.clone())
                    }
                    _ => None,
                })
                .unwrap_or_default()
        };
        let compose = find_file(&default, "docker-compose.yml");
        assert!(compose.contains("image: mariadb:11") && compose.contains("image: redis:7-alpine"));
        for limit in [
            "mem_limit: 512m",
            "mem_limit: 256m",
            "mem_limit: 128m",
            "innodb-buffer-pool-size=128M",
        ] {
            assert!(compose.contains(limit));
        }
        let wp_config = find_file(&default, "wp-config-tuxup.php");
        assert!(wp_config.contains("DISALLOW_FILE_EDIT") && wp_config.contains("DISABLE_WP_CRON"));
        assert!(default
            .steps
            .iter()
            .any(|step| step.id == "wordpress-config-mode"));
        for name in [
            "loader.php",
            "cache-purge.php",
            "comment-guard.php",
            "mailer.php",
        ] {
            assert!(default
                .steps
                .iter()
                .any(|step| step.id
                    == format!("wordpress-write-mu-{}", name.trim_end_matches(".php"))));
        }
        assert!(default
            .steps
            .iter()
            .any(|step| step.id == "wordpress-cron-timer"));
        assert!(default
            .steps
            .iter()
            .any(|step| step.id == "backup-prune-expired"));
        let multisite = build_compose_plan_with_wordpress_config(
            wordpress,
            &[],
            &[],
            None,
            None,
            &tuxup_core::WordPressConfig {
                multisite: true,
                domain: Some("site.example".into()),
                backup_retention_days: 14,
            },
        )
        .unwrap();
        assert!(find_file(&multisite, "wp-config-tuxup.php").contains("DOMAIN_CURRENT_SITE"));
        assert!(multisite.steps.iter().any(|step| match &step.action {
            Action::WriteFile { path, contents } =>
                path.to_string_lossy().contains("site.example.conf")
                    && contents.contains("location = /xmlrpc.php"),
            _ => false,
        }));
        assert!(multisite.steps.iter().any(|step| matches!(&step.action, Action::Command { program, args, .. } if program == "find" && args.iter().any(|arg| arg == "+14"))));
        assert_ne!(
            find_file(&default, "wp-config-tuxup.php"),
            find_file(&multisite, "wp-config-tuxup.php")
        );
        assert!(build_compose_plan_with_deployment_option(
            wordpress,
            &[],
            &[],
            None,
            Some("openlitespeed-lscache")
        )
        .is_err());
    }

    #[test]
    fn jellyfin_media_profile_links_all_tls_choices_and_cloudflare_real_ip() {
        let catalog = load_builtin().unwrap();
        let jellyfin = catalog.app("jellyfin").unwrap();
        let mut modes = vec![
            tuxup_core::SslMode::LetsEncrypt,
            tuxup_core::SslMode::HttpOnly,
        ];
        let temp = std::env::temp_dir().join(format!("jellyfin-proxy-{}", std::process::id()));
        std::fs::create_dir_all(&temp).unwrap();
        let cert = temp.join("cert.pem");
        let key = temp.join("key.pem");
        std::fs::write(
            &cert,
            "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        std::fs::write(
            &key,
            "-----BEGIN PRIVATE KEY-----\nYWJj\n-----END PRIVATE KEY-----\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let cf = build_compose_plan_with_media_proxy(
            jellyfin,
            &[],
            &[],
            &tuxup_core::ProxyEngineConfig {
                ssl: tuxup_core::SslMode::CloudflareOriginCert,
                certificate_path: Some(cert.clone()),
                private_key_path: Some(key.clone()),
                domain: Some("media.example".into()),
                engine: tuxup_core::ProxyEngine::Nginx,
                ..Default::default()
            },
        )
        .unwrap();
        modes.push(tuxup_core::SslMode::CloudflareOriginCert);
        assert_eq!(modes.len(), 3);
        let nginx = cf
            .steps
            .iter()
            .find_map(|step| match &step.action {
                Action::WriteFile { path, contents } if path.to_string_lossy().contains("site") => {
                    Some(contents)
                }
                _ => None,
            })
            .unwrap();
        assert!(nginx.contains("proxy_buffering off") && nginx.contains("CF-Connecting-IP"));
        assert!(nginx.contains("localhost:8096"));
        for ssl in [
            tuxup_core::SslMode::LetsEncrypt,
            tuxup_core::SslMode::HttpOnly,
        ] {
            let plan = build_compose_plan_with_media_proxy(
                jellyfin,
                &[],
                &[],
                &tuxup_core::ProxyEngineConfig {
                    ssl,
                    domain: Some("media.example".into()),
                    engine: tuxup_core::ProxyEngine::Nginx,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(plan.steps.iter().any(|step| step.id.contains("proxy")));
        }
        let _ = std::fs::remove_dir_all(temp);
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
