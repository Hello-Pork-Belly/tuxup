use std::fs;
use std::path::Path;
use std::process::Command;
use tuxup_core::self_update::SelfUpdateBackend;

pub struct CurlUpdateBackend;
impl SelfUpdateBackend for CurlUpdateBackend {
    fn fetch(&mut self, url: &str) -> Result<Vec<u8>, String> {
        let output = Command::new("curl")
            .args(["-fsSL", url])
            .output()
            .map_err(|e| format!("curl is required for self-update: {e}"))?;
        if !output.status.success() {
            return Err(format!("download failed: {url}"));
        }
        Ok(output.stdout)
    }
    fn sha256(&mut self, bytes: &[u8]) -> Result<String, String> {
        let dir =
            std::env::temp_dir().join(format!("tuxup-self-update-hash-{}", std::process::id()));
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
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
        let _ = fs::remove_dir_all(&dir);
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
            let binary = entries
                .lines()
                .find(|p| p.trim_end_matches('/') == "tuxup" || p.ends_with("/tuxup"))
                .ok_or("release archive does not contain tuxup")?;
            let source = extracted.join(binary);
            let bytes = fs::read(source).map_err(|e| e.to_string())?;
            tuxup_core::self_update::atomic_replace(destination, &bytes)
        })();
        let _ = fs::remove_dir_all(dir);
        result
    }
}
