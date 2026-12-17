#![forbid(unsafe_code)]
//! Declarative TOML catalog schema, validation and built-in application catalog.

pub mod error;
pub mod plans;
pub mod schema;
pub mod source;

pub use error::CatalogError;
pub use plans::{build_plan, build_uninstall_plan, plan_for, uninstall_plan_for};
pub use schema::{
    App, Catalog, Category, Healthcheck, MIN_HOST_RAM_MIB, SUPPORTED_OS_IDS, SYSTEM_DEPENDENCIES,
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

    const REQUIRED_APPS: [(&str, &str); 13] = [
        ("tailscale", "networking-access"),
        ("wg-easy", "networking-access"),
        ("cloudflared", "networking-access"),
        ("wordpress", "web-sites"),
        ("caddy", "web-sites"),
        ("vaultwarden", "web-sites"),
        ("uptime-kuma", "ops-automation"),
        ("beszel", "ops-automation"),
        ("dozzle", "ops-automation"),
        ("n8n", "ops-automation"),
        ("homepage", "ops-automation"),
        ("navidrome", "media-cloud"),
        ("filebrowser", "media-cloud"),
    ];

    #[test]
    fn builtin_parses_and_validates() {
        let catalog = load_builtin().unwrap();
        catalog.validate().unwrap();
        assert_eq!(catalog.version, 1);
    }

    #[test]
    fn builtin_has_four_categories() {
        let catalog = builtin();
        let ids: Vec<&str> = catalog.categories.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "networking-access",
                "web-sites",
                "ops-automation",
                "media-cloud"
            ]
        );
        for category in &catalog.categories {
            assert!(
                !catalog.apps_in_category(&category.id).is_empty(),
                "category {} must not be empty",
                category.id
            );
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
            assert!(!app.optional, "{id} must be a core entry");
            assert!(
                !app.uninstall.is_empty(),
                "{id} must declare uninstall actions"
            );
            assert!(app.ram_mib > 0 && app.ram_mib <= MIN_HOST_RAM_MIB);
        }
    }

    #[test]
    fn builtin_has_no_immich() {
        assert!(builtin().app("immich").is_none());
    }

    #[test]
    fn jellyfin_is_optional_without_hardware_transcoding() {
        let catalog = builtin();
        let jellyfin = catalog.app("jellyfin").expect("jellyfin entry");
        assert_eq!(jellyfin.category, "media-cloud");
        assert!(jellyfin.optional);
        assert!(!jellyfin.hardware_transcoding);
    }

    #[test]
    fn every_builtin_app_builds_install_and_uninstall_plans() {
        let catalog = builtin();
        for app in &catalog.apps {
            let plan = build_plan(app);
            assert!(!plan.steps.is_empty(), "{} install plan empty", app.id);
            assert_eq!(plan.app_id, app.id);
            let uninstall = build_uninstall_plan(app);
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
}
