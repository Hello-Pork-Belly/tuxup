use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

pub const STATE_VERSION: u32 = 1;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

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
        if state.version > STATE_VERSION {
            return Err(CoreError::State(format!(
                "unsupported state version {} in {} (max {})",
                state.version,
                path.display(),
                STATE_VERSION
            )));
        }
        for (key, app) in &state.apps {
            if key != &app.app_id {
                return Err(CoreError::State(format!(
                    "state entry key `{key}` does not match app_id `{}`",
                    app.app_id
                )));
            }
            if app.plan_id.trim().is_empty() {
                return Err(CoreError::State(format!(
                    "state entry `{key}` has an empty plan_id"
                )));
            }
        }
        Ok(state)
    }

    /// Atomically persist state using a same-directory temp file, `sync_all`
    /// and `rename`, so readers never observe a partially written file.
    pub fn save(&self, path: &Path) -> Result<(), CoreError> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)
            .map_err(|err| CoreError::State(format!("create {}: {err}", parent.display())))?;

        let raw = serde_json::to_string_pretty(self)
            .map_err(|err| CoreError::State(format!("serialize state: {err}")))?;
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("state.json");
        let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(
            ".{file_name}.tmp.{}.{}.{counter}",
            std::process::id(),
            now_nanos()
        ));

        let write_result = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(raw.as_bytes())?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(CoreError::State(format!(
                "write temp state {}: {err}",
                tmp_path.display()
            )));
        }

        if let Err(err) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(CoreError::State(format!(
                "replace state {}: {err}",
                path.display()
            )));
        }
        Ok(())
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

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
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

    #[test]
    fn save_is_atomic_and_leaves_no_temp_files() {
        let dir = std::env::temp_dir().join(format!(
            "tuxup-test-atomic-{}-{}",
            std::process::id(),
            now_nanos()
        ));
        let path = dir.join("state.json");
        let mut state = StateFile::new();
        state.record_app("tailscale", "plan-tailscale", vec!["s1".into()]);
        state.save(&path).unwrap();
        state.record_app("caddy", "plan-caddy", vec![]);
        state.save(&path).unwrap();

        let mut entries: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        assert_eq!(entries, vec!["state.json".to_string()]);

        let loaded = StateFile::load(&path).unwrap();
        assert!(loaded.is_installed("tailscale"));
        assert!(loaded.is_installed("caddy"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_rejects_future_version_and_mismatched_keys() {
        let dir = std::env::temp_dir().join(format!(
            "tuxup-test-invalid-{}-{}",
            std::process::id(),
            now_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");

        std::fs::write(&path, r#"{"version": 99, "apps": {}}"#).unwrap();
        assert!(StateFile::load(&path).is_err());

        std::fs::write(
            &path,
            r#"{"version": 1, "apps": {"caddy": {"app_id": "tailscale", "plan_id": "plan-tailscale", "steps": [], "installed_at_unix": 0}}}"#,
        )
        .unwrap();
        assert!(StateFile::load(&path).is_err());

        std::fs::write(&path, "{not json").unwrap();
        assert!(StateFile::load(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
