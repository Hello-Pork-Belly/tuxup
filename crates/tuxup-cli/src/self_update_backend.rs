use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static HASH_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
use tuxup_core::self_update::SelfUpdateBackend;

struct OwnedTempDir(std::path::PathBuf);
impl Drop for OwnedTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct CurlUpdateBackend;
impl SelfUpdateBackend for CurlUpdateBackend {
    fn fetch(&mut self, url: &str) -> Result<Vec<u8>, String> {
        let output = Command::new("curl")
            .args(["-fsSL", "--connect-timeout", "10", "--max-time", "120", url])
            .output()
            .map_err(|e| format!("curl is required for self-update: {e}"))?;
        if !output.status.success() {
            return Err(format!("download failed: {url}"));
        }
        Ok(output.stdout)
    }
    fn sha256(&mut self, bytes: &[u8]) -> Result<String, String> {
        let dir = loop {
            let nonce = HASH_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = std::env::temp_dir().join(format!(
                "tuxup-self-update-hash-{}-{nonce}",
                std::process::id()
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.to_string()),
            }
        };
        let _owned_dir = OwnedTempDir(dir.clone());
        let file = dir.join("asset");
        fs::write(&file, bytes).map_err(|e| e.to_string())?;
        let output = if let Ok(out) = Command::new("sha256sum").arg(&file).output() {
            out
        } else {
            Command::new("shasum")
                .args(["-a", "256"])
                .arg(&file)
                .output()
                .map_err(|e| format!("sha256sum or shasum is required: {e}"))?
        };
        if !output.status.success() {
            return Err("checksum utility failed".into());
        }
        String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .next()
            .map(str::to_owned)
            .ok_or_else(|| "checksum utility returned no digest".into())
    }
    fn replace(&mut self, destination: &Path, archive: &[u8]) -> Result<(), String> {
        let parent = destination.parent().ok_or("destination has no parent")?;
        let dir = parent.join(format!(".tuxup-update-{}", std::process::id()));
        fs::create_dir(&dir).map_err(|e| format!("cannot create staging directory: {e}"))?;
        let result = (|| {
            let archive_path = dir.join("release.tar.gz");
            fs::write(&archive_path, archive).map_err(|e| e.to_string())?;
            let listing = Command::new("tar")
                .args(["-tzf"])
                .arg(&archive_path)
                .output()
                .map_err(|e| e.to_string())?;
            if !listing.status.success() {
                return Err("invalid release archive".into());
            }
            let entries = String::from_utf8_lossy(&listing.stdout);
            if entries
                .lines()
                .any(|p| p.starts_with('/') || p.split('/').any(|c| c == ".."))
            {
                return Err("unsafe archive path; refusing extraction".into());
            }
            let verbose = Command::new("tar")
                .args(["-tvzf"])
                .arg(&archive_path)
                .output()
                .map_err(|e| e.to_string())?;
            if !verbose.status.success() {
                return Err("could not inspect archive entry types".into());
            }
            let binary = String::from_utf8_lossy(&verbose.stdout)
                .lines()
                .find(|line| {
                    line.starts_with('-')
                        && line
                            .split_whitespace()
                            .last()
                            .is_some_and(|name| name == "tuxup")
                })
                .and_then(|line| line.split_whitespace().last())
                .ok_or("release archive does not contain a regular tuxup file")?
                .to_owned();
            let extracted = dir.join("unpacked");
            fs::create_dir(&extracted).map_err(|e| e.to_string())?;
            let status = Command::new("tar")
                .args(["-xzf"])
                .arg(&archive_path)
                .arg("-C")
                .arg(&extracted)
                .status()
                .map_err(|e| e.to_string())?;
            if !status.success() {
                return Err("archive extraction failed".into());
            }
            let source = extracted.join(binary);
            let bytes = fs::read(source).map_err(|e| e.to_string())?;
            tuxup_core::self_update::atomic_replace(destination, &bytes)
        })();
        let _ = fs::remove_dir_all(dir);
        result
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCheck {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub asset_name: String,
}

pub fn check_latest<B: SelfUpdateBackend + ?Sized>(backend: &mut B) -> Result<UpdateCheck, String> {
    let output =
        backend.fetch("https://api.github.com/repos/Hello-Pork-Belly/tuxup/releases/latest")?;
    let release: serde_json::Value =
        serde_json::from_slice(&output).map_err(|err| err.to_string())?;
    let latest_version = release["tag_name"]
        .as_str()
        .ok_or("latest release has no tag_name")?
        .trim_start_matches('v')
        .to_owned();
    let current_version = env!("CARGO_PKG_VERSION").to_owned();
    let update_available =
        tuxup_core::self_update::compare_versions(&current_version, &latest_version)?
            == std::cmp::Ordering::Less;
    let asset_name = tuxup_core::self_update::asset_name(std::env::consts::ARCH)?.to_owned();
    Ok(UpdateCheck {
        current_version,
        latest_version,
        update_available,
        asset_name,
    })
}
