#![forbid(unsafe_code)]
//! Declarative TOML catalog schema, validation and built-in application catalog.

pub mod error;
pub mod plans;
pub mod schema;
pub mod source;

pub use error::CatalogError;
pub use plans::{
    build_adguard_dnsstub_plan, build_compose_plan, build_compose_plan_with_deployment_option,
    build_compose_plan_with_installed, build_compose_plan_with_media_proxy,
    build_compose_plan_with_proxy_profile, build_compose_plan_with_wordpress_config, build_plan,
    build_uninstall_plan, plan_for, uninstall_plan_for, validate_app_deployment,
};
pub use schema::{
    App, Catalog, Category, Healthcheck, InstallMode, PortMapping, PortProtocol, UninstallEntry,
    UninstallStep, MIN_HOST_RAM_MIB, SUPPORTED_OS_IDS, SYSTEM_DEPENDENCIES,
};
pub use source::{load_file, CatalogSource};

/// Raw TOML for the built-in catalog, embedded at compile time.
pub const BUILTIN_CATALOG_TOML: &str = include_str!("../catalog/builtin.toml");

/// Parse and validate the built-in catalog.
pub fn load_builtin() -> Result<Catalog, CatalogError> {
    Catalog::from_toml_str(BUILTIN_CATALOG_TOML)
}

/// Convenience accessor for the already-validated built-in catalog.
///
/// Panics only if the embedded catalog regresses, which is covered by tests.
pub fn builtin() -> Catalog {
    load_builtin().expect("built-in catalog must parse and validate")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuxup_core::{Action, IdempotencyCheck, StepReversibility};

    const REQUIRED_APPS: [(&str, &str); 23] = [
        ("tailscale", "networking"),
        ("wg-easy", "networking"),
        ("cloudflared", "networking"),
        ("wordpress", "web"),
        ("vaultwarden", "self-hosting"),
        ("uptime-kuma", "ops"),
        ("beszel", "ops"),
        ("dozzle", "ops"),
        ("n8n", "self-hosting"),
        ("homepage", "ops"),
        ("headscale", "networking"),
        ("frp", "networking"),
        ("halo", "web"),
        ("ghost", "web"),
        ("static-site", "web"),
        ("plex", "self-hosting"),
        ("emby", "self-hosting"),
        ("audiobookshelf", "self-hosting"),
        ("dockge", "ops"),
        ("navidrome", "self-hosting"),
        ("filebrowser", "self-hosting"),
        ("adguard-home", "networking"),
        ("immich", "self-hosting"),
    ];

    #[test]
    fn builtin_parses_and_validates() {
        let catalog = load_builtin().unwrap();
        catalog.validate().unwrap();
        assert_eq!(catalog.version, 1);
        let wordpress = catalog.app("wordpress").unwrap();
        assert!(wordpress
            .features
            .iter()
            .any(|feature| feature.contains("zero-bloat")));
        assert!(wordpress
            .features
            .iter()
            .any(|feature| feature.contains("multisite opt-in")));
        assert!(wordpress
            .features
            .iter()
            .any(|feature| feature.contains("MU modules")));
    }

    #[test]
    fn builtin_has_four_categories() {
        let catalog = builtin();
        let ids: Vec<&str> = catalog.categories.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["self-hosting", "networking", "web", "ops"]);
        for category in &catalog.categories {
            assert!(
                !catalog.apps_in_category(&category.id).is_empty(),
                "category {} must not be empty",
                category.id
            );
        }
    }

    #[test]
    fn builtins_are_docker_only_until_safe_host_lifecycle_is_declared() {
        let catalog = builtin();
        assert_eq!(catalog.apps.len(), 25);
        for app in &catalog.apps {
            assert_eq!(app.install_modes, vec![InstallMode::Docker], "{}", app.id);
            assert_eq!(app.default_mode, InstallMode::Docker, "{}", app.id);
        }
        for id in [
            "tailscale",
            "cloudflared",
            "frp",
            "wordpress",
            "vaultwarden",
            "dockge",
        ] {
            assert!(!catalog
                .app(id)
                .unwrap()
                .install_modes
                .contains(&InstallMode::Host));
        }
    }

    #[test]
    fn builtin_contains_all_required_apps_in_categories() {
        let catalog = builtin();
        for (id, category) in REQUIRED_APPS {
            let app = catalog
                .app(id)
                .unwrap_or_else(|| panic!("missing required app {id}"));
            assert_eq!(app.category, category, "wrong category for {id}");
            if matches!(id, "halo" | "immich") {
                assert!(
                    app.optional,
                    "{id} must prompt before exceeding baseline RAM"
                );
            } else {
                assert!(!app.optional, "{id} must be a core entry");
            }
            assert!(
                !app.uninstall.is_empty(),
                "{id} must declare uninstall actions"
            );
            assert!(app.ram_mib > 0);
            assert!(app.optional || app.ram_mib <= MIN_HOST_RAM_MIB);
        }
    }

    #[test]
    fn every_builtin_app_declares_all_supported_os_releases() {
        let catalog = builtin();
        assert_eq!(catalog.apps.len(), 25);
        for app in &catalog.apps {
            for os in ["debian-12", "ubuntu-22.04", "ubuntu-24.04"] {
                assert!(
                    app.supported_os.iter().any(|supported| supported == os),
                    "{} missing {os}",
                    app.id
                );
            }
        }
    }

    #[test]
    fn builtin_has_immich() {
        let catalog = builtin();
        let app = catalog.app("immich").expect("immich entry");
        assert!(app.optional);
        assert_eq!(app.ram_mib, 4096);
        assert_eq!(app.min_disk_mib, 16384);
    }

    #[test]
    fn jellyfin_is_optional_without_hardware_transcoding() {
        let catalog = builtin();
        let jellyfin = catalog.app("jellyfin").expect("jellyfin entry");
        assert_eq!(jellyfin.category, "self-hosting");
        assert!(jellyfin.optional);
        assert!(!jellyfin.hardware_transcoding);
        assert_eq!(jellyfin.ram_mib, 512);
        assert!(jellyfin.ram_note.as_deref().is_some_and(|note| {
            note.contains("150–300 MiB")
                && note.contains("transcoding")
                && note.contains("subtitle")
        }));
        let plan =
            build_compose_plan_with_deployment_option(jellyfin, &[], &[], None, None).unwrap();
        assert!(plan.steps.iter().any(|step| match &step.action {
            tuxup_core::Action::WriteFile { path, contents } => {
                path.to_string_lossy().ends_with("docker-compose.yml")
                    && contents.contains("MALLOC_TRIM_THRESHOLD_")
                    && contents.contains("mem_limit: 512m")
            }
            _ => false,
        }));
        assert!(plan
            .steps
            .iter()
            .any(|step| step.id == "jellyfin-known-proxies-config"));
    }

    #[test]
    fn every_builtin_app_builds_install_and_uninstall_plans() {
        let catalog = builtin();
        for app in &catalog.apps {
            let plan = build_plan(app);
            assert!(!plan.steps.is_empty(), "{} install plan empty", app.id);
            assert_eq!(plan.app_id, app.id);
            let uninstall = build_uninstall_plan(app).unwrap();
            assert!(
                !uninstall.steps.is_empty(),
                "{} uninstall plan empty",
                app.id
            );
            assert_eq!(
                plans::plan_for(&catalog, &app.id).unwrap().id,
                format!("plan-{}", app.id)
            );
        }
    }

    #[test]
    fn direct_play_media_apps_recommend_direct_play_and_bound_memory() {
        let catalog = builtin();
        for id in ["jellyfin", "plex", "emby"] {
            let app = catalog.app(id).unwrap();
            assert!(app
                .ram_note
                .as_deref()
                .unwrap_or_default()
                .contains("Direct Play"));
            let install = build_plan(app)
                .steps
                .into_iter()
                .find(|step| step.id == format!("install-{id}"))
                .unwrap();
            assert!(install
                .action
                .to_string()
                .contains(&format!("--memory {}m", app.ram_mib)));
        }
    }

    #[test]
    fn n8n_declares_ram_note() {
        let catalog = builtin();
        let n8n = catalog.app("n8n").unwrap();
        assert!(n8n.ram_note.is_some());
    }

    #[test]
    fn unknown_app_plan_fails() {
        let catalog = builtin();
        assert!(matches!(
            plans::plan_for(&catalog, "does-not-exist"),
            Err(CatalogError::UnknownApp(_))
        ));
    }

    #[test]
    fn install_plans_label_containers_and_check_running_state() {
        let catalog = builtin();
        for app in &catalog.apps {
            let plan = build_plan(app);
            let install = plan
                .steps
                .iter()
                .find(|step| step.id == format!("install-{}", app.id))
                .unwrap();
            match &install.action {
                Action::Command {
                    program,
                    args,
                    sudo,
                } => {
                    assert_eq!(program, "docker");
                    assert_eq!(*sudo, app.sudo);
                    let joined = args.join(" ");
                    assert!(joined.contains("--label managed-by=tuxup"));
                    assert!(joined.contains(&format!("tuxup.app={}", app.id)));
                    assert!(joined.contains(&format!("--memory {}m", app.ram_mib)));
                }
                other => panic!("unexpected install action: {other:?}"),
            }
            match &install.idempotency {
                IdempotencyCheck::CommandOutputEquals {
                    program,
                    args,
                    expected,
                } => {
                    assert_eq!(program, "docker");
                    assert_eq!(expected, &format!("true|tuxup|{}", app.id));
                    assert!(args.iter().any(|arg| arg.contains("{{.State.Running}}")
                        && arg.contains("managed-by")
                        && arg.contains("tuxup.app")));
                    assert!(args.iter().any(|arg| arg == &app.id));
                }
                other => panic!("unexpected install idempotency: {other:?}"),
            }
        }
    }

    #[test]
    fn healthchecks_are_distinct_and_not_mere_container_existence() {
        use std::collections::BTreeSet;

        let catalog = builtin();
        let mut seen = BTreeSet::new();
        for app in &catalog.apps {
            let healthcheck = app.healthcheck.as_ref().expect("healthcheck present");
            assert_ne!(healthcheck.command, format!("docker inspect {}", app.id));
            assert!(!healthcheck.command.starts_with("docker inspect "));
            assert!(
                seen.insert(healthcheck.command.clone()),
                "duplicate healthcheck command: {}",
                healthcheck.command
            );
            let plan = build_plan(app);
            let step = plan
                .steps
                .iter()
                .find(|step| step.id == format!("healthcheck-{}", app.id))
                .unwrap();
            match &step.action {
                Action::Command { program, args, .. } => {
                    assert_eq!(program, "sh");
                    assert_eq!(args, &vec!["-c".to_string(), healthcheck.command.clone()]);
                }
                other => panic!("unexpected healthcheck action: {other:?}"),
            }
            assert!(step.read_only);
            assert_eq!(step.reversibility(), StepReversibility::ReadOnly);
            let retry = step.retry.expect("healthcheck retry policy");
            assert_eq!(
                retry.interval_ms,
                u64::from(healthcheck.interval_seconds) * 1000
            );
            assert_eq!(retry.attempts(), 5);
        }
    }
    #[test]
    fn plans_guard_container_ownership_before_mutations() {
        let catalog = builtin();
        for app in &catalog.apps {
            let plan = build_plan(app);
            assert_eq!(plan.steps[0].id, format!("guard-{}", app.id));
            assert_eq!(plan.steps[0].reversibility(), StepReversibility::ReadOnly);
            match &plan.steps[0].action {
                Action::CheckContainerOwnership {
                    container,
                    app_id,
                    require_exists,
                    ..
                } => {
                    assert_eq!(container, &app.id);
                    assert_eq!(app_id, &app.id);
                    assert!(!require_exists);
                }
                other => panic!("unexpected install guard: {other:?}"),
            }

            let uninstall = build_uninstall_plan(app).unwrap();
            assert_eq!(uninstall.steps[0].id, format!("guard-uninstall-{}", app.id));
            match &uninstall.steps[0].action {
                Action::CheckContainerOwnership {
                    container,
                    app_id,
                    require_exists,
                    ..
                } => {
                    assert_eq!(container, &app.id);
                    assert_eq!(app_id, &app.id);
                    assert!(require_exists);
                }
                other => panic!("unexpected uninstall guard: {other:?}"),
            }
            for step in &uninstall.steps[1..] {
                assert_eq!(step.reversibility(), StepReversibility::Irreversible);
            }
        }
    }

    #[test]
    fn builtin_port_mappings_use_explicit_container_ports() {
        let catalog = builtin();
        let expected = [
            (
                "wordpress",
                PortMapping::new_with_host_ip(8080, 80, "127.0.0.1"),
                "127.0.0.1:8080:80",
            ),
            (
                "vaultwarden",
                PortMapping::new_with_host_ip(8222, 80, "127.0.0.1"),
                "127.0.0.1:8222:80",
            ),
            ("dozzle", PortMapping::new(9999, 8080), "9999:8080"),
            ("filebrowser", PortMapping::new(8081, 80), "8081:80"),
            (
                "tailscale",
                PortMapping::new_with_protocol(41641, 41641, PortProtocol::Udp),
                "41641:41641/udp",
            ),
            (
                "wg-easy",
                PortMapping::new_with_protocol(51820, 51820, PortProtocol::Udp),
                "51820:51820/udp",
            ),
            ("wg-easy", PortMapping::new(51821, 51821), "51821:51821"),
        ];
        for (app_id, mapping, rendered) in expected {
            let app = catalog.app(app_id).unwrap();
            assert!(
                app.ports.contains(&mapping),
                "{app_id} should map {rendered}"
            );
            let plan = build_plan(app);
            let install = plan
                .steps
                .iter()
                .find(|step| step.id == format!("install-{app_id}"))
                .unwrap();
            match &install.action {
                Action::Command { args, .. } => {
                    assert!(
                        args.windows(2).any(|pair| pair == ["-p", rendered]),
                        "{app_id} install args missing -p {rendered}: {args:?}"
                    );
                }
                other => panic!("unexpected install action: {other:?}"),
            }
        }
    }

    #[test]
    fn managed_container_removals_never_use_mutable_names() {
        let catalog = builtin();
        for app in &catalog.apps {
            let plan = build_plan(app);
            let install = plan
                .steps
                .iter()
                .find(|step| step.id == format!("install-{}", app.id))
                .unwrap();
            assert_eq!(
                install.rollback,
                Some(Action::RemoveManagedContainer {
                    name: app.id.clone(),
                    app_id: app.id.clone(),
                })
            );

            let uninstall = build_uninstall_plan(app).unwrap();
            let mut saw_managed_remove = false;
            for step in &uninstall.steps[1..] {
                if let Action::Command { program, args, .. } = &step.action {
                    assert!(
                        !(program == "docker"
                            && args.first().map(String::as_str) == Some("rm")
                            && args.contains(&app.id)),
                        "uninstall still removes container by name: {step:?}"
                    );
                }
                if matches!(
                    &step.action,
                    Action::RemoveManagedContainer { name, app_id }
                        if name == &app.id && app_id == &app.id
                ) || (matches!(app.id.as_str(), "umami" | "immich")
                    && matches!(&step.action, Action::Command { program, args, .. }
                        if program == "docker" && args.first().map(String::as_str) == Some("compose") && args.get(3).map(String::as_str) == Some("down")))
                {
                    assert_eq!(step.sudo, app.sudo);
                    saw_managed_remove = true;
                }
            }
            assert!(
                saw_managed_remove,
                "{} uninstall should remove container via verified id",
                app.id
            );
        }
    }

    #[test]
    fn uninstall_plan_rejects_nonconforming_docker_rm_commands() {
        let mut app = builtin().app("wordpress").unwrap().clone();
        app.uninstall = vec![UninstallStep::DockerRmForce {
            target: "other".to_string(),
        }];
        assert!(matches!(
            build_uninstall_plan(&app),
            Err(CatalogError::Validation(_))
        ));
    }

    #[test]
    fn empty_uninstall_actions_are_rejected() {
        let mut app = builtin().app("wordpress").unwrap().clone();
        app.uninstall.clear();
        assert!(matches!(
            build_uninstall_plan(&app),
            Err(CatalogError::EmptyUninstallPlan(_))
        ));
    }

    #[test]
    fn cloudflared_healthcheck_checks_running_state() {
        let catalog = builtin();
        let healthcheck = catalog
            .app("cloudflared")
            .unwrap()
            .healthcheck
            .as_ref()
            .unwrap();
        assert_eq!(
            healthcheck.command,
            "test \"$(docker inspect -f '{{.State.Running}}' cloudflared)\" = \"true\""
        );
    }
}
