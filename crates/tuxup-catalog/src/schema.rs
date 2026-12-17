use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::CatalogError;

/// The 2 GiB VPS RAM baseline used for catalog validation.
pub const MIN_HOST_RAM_MIB: u32 = 2048;
/// Lower bound for a meaningful per-app recommendation.
pub const MIN_APP_RAM_MIB: u32 = 32;
/// Supported OS identifiers shared with the core OS gate.
pub const SUPPORTED_OS_IDS: [&str; 2] = ["debian-12", "ubuntu-24.04"];
/// System dependencies that may appear alongside catalog app ids.
pub const SYSTEM_DEPENDENCIES: [&str; 3] = ["docker", "systemd", "curl"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub version: u32,
    pub categories: Vec<Category>,
    pub apps: Vec<App>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub ram_mib: u32,
    #[serde(default)]
    pub ram_note: Option<String>,
    pub supported_os: Vec<String>,
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default)]
    pub volumes: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub healthcheck: Option<Healthcheck>,
    #[serde(default)]
    pub uninstall: Vec<String>,
    pub image: String,
    #[serde(default)]
    pub sudo: bool,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub hardware_transcoding: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Healthcheck {
    pub command: String,
    #[serde(default = "default_healthcheck_interval")]
    pub interval_seconds: u32,
}

fn default_healthcheck_interval() -> u32 {
    30
}

impl Catalog {
    pub fn app(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|app| app.id == id)
    }

    pub fn category(&self, id: &str) -> Option<&Category> {
        self.categories.iter().find(|category| category.id == id)
    }

    pub fn apps_in_category(&self, category_id: &str) -> Vec<&App> {
        self.apps
            .iter()
            .filter(|app| app.category == category_id)
            .collect()
    }

    /// Sum of recommended RAM for non-optional applications.
    pub fn total_recommended_ram_mib(&self) -> u32 {
        self.apps
            .iter()
            .filter(|app| !app.optional)
            .map(|app| app.ram_mib)
            .sum()
    }

    /// Validate structural integrity and 2 GiB-baseline constraints.
    pub fn validate(&self) -> Result<(), CatalogError> {
        let mut errors = Vec::new();

        if self.version == 0 {
            errors.push("catalog version must be >= 1".to_string());
        }
        if self.categories.is_empty() {
            errors.push("catalog must define at least one category".to_string());
        }
        if self.apps.is_empty() {
            errors.push("catalog must define at least one app".to_string());
        }

        let mut category_ids = BTreeSet::new();
        for category in &self.categories {
            if category.id.trim().is_empty() {
                errors.push("category id must not be empty".to_string());
            }
            if !category_ids.insert(category.id.clone()) {
                errors.push(format!("duplicate category id `{}`", category.id));
            }
            if category.name.trim().is_empty() {
                errors.push(format!("category `{}` must have a name", category.id));
            }
        }

        let mut app_ids = BTreeSet::new();
        for app in &self.apps {
            if app.id.trim().is_empty() {
                errors.push("app id must not be empty".to_string());
            }
            if !app_ids.insert(app.id.clone()) {
                errors.push(format!("duplicate app id `{}`", app.id));
            }
            if app.name.trim().is_empty() {
                errors.push(format!("app `{}` must have a name", app.id));
            }
            if app.description.trim().is_empty() {
                errors.push(format!("app `{}` must have a description", app.id));
            }
            if app.image.trim().is_empty() {
                errors.push(format!("app `{}` must declare an image", app.id));
            }
            if !category_ids.contains(&app.category) {
                errors.push(format!(
                    "app `{}` references unknown category `{}`",
                    app.id, app.category
                ));
            }
            if app.ram_mib < MIN_APP_RAM_MIB {
                errors.push(format!(
                    "app `{}` ram_mib {} is below the {} MiB minimum",
                    app.id, app.ram_mib, MIN_APP_RAM_MIB
                ));
            }
            if app.ram_mib > MIN_HOST_RAM_MIB {
                errors.push(format!(
                    "app `{}` ram_mib {} exceeds the {} MiB (2 GiB) baseline",
                    app.id, app.ram_mib, MIN_HOST_RAM_MIB
                ));
            }
            if app.supported_os.is_empty() {
                errors.push(format!("app `{}` must list supported OS ids", app.id));
            }
            for os in &app.supported_os {
                if !SUPPORTED_OS_IDS.contains(&os.as_str()) {
                    errors.push(format!(
                        "app `{}` references unsupported OS `{}`",
                        app.id, os
                    ));
                }
            }

            let mut seen_ports = BTreeSet::new();
            for port in &app.ports {
                if *port == 0 {
                    errors.push(format!("app `{}` declares invalid port 0", app.id));
                }
                if !seen_ports.insert(*port) {
                    errors.push(format!("app `{}` declares duplicate port {}", app.id, port));
                }
            }

            for volume in &app.volumes {
                if !volume.contains(':') || volume.trim().is_empty() {
                    errors.push(format!(
                        "app `{}` volume `{}` must use host:container form",
                        app.id, volume
                    ));
                }
            }

            if let Some(healthcheck) = &app.healthcheck {
                if healthcheck.command.trim().is_empty() {
                    errors.push(format!("app `{}` healthcheck command is empty", app.id));
                }
            }

            if !app.optional && app.uninstall.is_empty() {
                errors.push(format!(
                    "app `{}` must declare clean uninstall actions",
                    app.id
                ));
            }
            for command in &app.uninstall {
                if command.trim().is_empty() {
                    errors.push(format!("app `{}` has an empty uninstall action", app.id));
                }
            }
        }

        for app in &self.apps {
            for dependency in &app.dependencies {
                if dependency.trim().is_empty() {
                    errors.push(format!("app `{}` has an empty dependency", app.id));
                    continue;
                }
                let known = app_ids.contains(dependency)
                    || SYSTEM_DEPENDENCIES.contains(&dependency.as_str());
                if !known {
                    errors.push(format!(
                        "app `{}` references unknown dependency `{}`",
                        app.id, dependency
                    ));
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(CatalogError::Validation(errors))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_app(id: &str, category: &str) -> App {
        App {
            id: id.to_string(),
            name: id.to_string(),
            description: "test app".to_string(),
            category: category.to_string(),
            ram_mib: 128,
            ram_note: None,
            supported_os: vec!["debian-12".to_string()],
            ports: vec![8080],
            volumes: vec!["/tmp/a:/data".to_string()],
            dependencies: vec!["docker".to_string()],
            healthcheck: Some(Healthcheck {
                command: "true".to_string(),
                interval_seconds: 30,
            }),
            uninstall: vec!["docker rm -f app".to_string()],
            image: "example/app:latest".to_string(),
            sudo: false,
            optional: false,
            hardware_transcoding: false,
        }
    }

    fn base_catalog(apps: Vec<App>) -> Catalog {
        Catalog {
            version: 1,
            categories: vec![Category {
                id: "web".to_string(),
                name: "Web".to_string(),
            }],
            apps,
        }
    }

    #[test]
    fn accepts_valid_catalog() {
        let catalog = base_catalog(vec![base_app("demo", "web")]);
        assert!(catalog.validate().is_ok());
    }

    #[test]
    fn rejects_unknown_category() {
        let catalog = base_catalog(vec![base_app("demo", "missing")]);
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn rejects_ram_above_baseline() {
        let mut app = base_app("demo", "web");
        app.ram_mib = MIN_HOST_RAM_MIB + 1;
        let catalog = base_catalog(vec![app]);
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn rejects_unsupported_os() {
        let mut app = base_app("demo", "web");
        app.supported_os = vec!["arch-linux".to_string()];
        let catalog = base_catalog(vec![app]);
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn rejects_missing_uninstall() {
        let mut app = base_app("demo", "web");
        app.uninstall.clear();
        let catalog = base_catalog(vec![app]);
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn rejects_duplicate_ids() {
        let catalog = base_catalog(vec![base_app("demo", "web"), base_app("demo", "web")]);
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn rejects_unknown_dependency() {
        let mut app = base_app("demo", "web");
        app.dependencies = vec!["mystery".to_string()];
        let catalog = base_catalog(vec![app]);
        assert!(catalog.validate().is_err());
    }
}
