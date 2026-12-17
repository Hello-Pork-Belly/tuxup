use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

pub const STATE_VERSION: u32 = 1;

/// Persisted record of an installed application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledApp {
    pub app_id: String,
    pub plan_id: String,
    pub steps: Vec<String>,
    pub installed_at_unix: u64,
}

/// State file schema persisted under the user state directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateFile {
    pub version: u32,
    pub apps: BTreeMap<String, InstalledApp>,
}

impl Default for StateFile {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            apps: BTreeMap::new(),
        }
    }
}

impl StateFile {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolve the default state path:
    /// `$XDG_STATE_HOME/tuxup/state.json` or `$HOME/.local/state/tuxup/state.json`.
    pub fn default_path() -> PathBuf {
        if let Some(state_home) = std::env::var_os("XDG_STATE_HOME") {
            if !state_home.is_empty() {
                return PathBuf::from(state_home).join("tuxup").join("state.json");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("state")
                .join("tuxup")
                .join("state.json");
        }
        PathBuf::from("tuxup-state.json")
    }

    pub fn load(path: &Path) -> Result<Self, CoreError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)
            .map_err(|err| CoreError::State(format!("read {}: {err}", path.display())))?;
        if raw.trim().is_empty() {
            return Ok(Self::default());
        }
        let mut state: StateFile = serde_json::from_str(&raw)
            .map_err(|err| CoreError::State(format!("parse {}: {err}", path.display())))?;
        if state.version == 0 {
            state.version = STATE_VERSION;
        }
        Ok(state)
    }

    pub fn save(&self, path: &Path) -> Result<(), CoreError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    CoreError::State(format!("create {}: {err}", parent.display()))
                })?;
            }
        }
        let raw = serde_json::to_string_pretty(self)
            .map_err(|err| CoreError::State(format!("serialize state: {err}")))?;
        std::fs::write(path, raw)
            .map_err(|err| CoreError::State(format!("write {}: {err}", path.display())))
    }

    pub fn record_app(
        &mut self,
        app_id: impl Into<String>,
        plan_id: impl Into<String>,
        steps: Vec<String>,
    ) {
        let app_id = app_id.into();
        self.apps.insert(
            app_id.clone(),
            InstalledApp {
                app_id,
                plan_id: plan_id.into(),
                steps,
                installed_at_unix: now_unix(),
            },
        );
    }

    pub fn remove_app(&mut self, app_id: &str) -> Option<InstalledApp> {
        self.apps.remove(app_id)
    }

    pub fn is_installed(&self, app_id: &str) -> bool {
        self.apps.contains_key(app_id)
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let unique = format!("tuxup-test-{}-{}-{name}", std::process::id(), now_unix());
        std::env::temp_dir().join(unique).join("state.json")
    }

    #[test]
    fn missing_file_yields_default() {
        let path = temp_path("missing");
        let state = StateFile::load(&path).unwrap();
        assert!(state.apps.is_empty());
        assert_eq!(state.version, STATE_VERSION);
    }

    #[test]
    fn roundtrip_persistence() {
        let path = temp_path("roundtrip");
        let mut state = StateFile::new();
        state.record_app(
            "tailscale",
            "plan-tailscale",
            vec!["s1".into(), "s2".into()],
        );
        state.save(&path).unwrap();

        let loaded = StateFile::load(&path).unwrap();
        assert!(loaded.is_installed("tailscale"));
        let app = &loaded.apps["tailscale"];
        assert_eq!(app.plan_id, "plan-tailscale");
        assert_eq!(app.steps, vec!["s1".to_string(), "s2".to_string()]);

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn remove_app_drops_record() {
        let mut state = StateFile::new();
        state.record_app("caddy", "plan-caddy", vec![]);
        assert!(state.remove_app("caddy").is_some());
        assert!(!state.is_installed("caddy"));
    }

    #[test]
    fn default_path_is_absolute_or_relative_fallback() {
        let path = StateFile::default_path();
        assert!(path.ends_with("state.json"));
    }
}
