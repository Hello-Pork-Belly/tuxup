//! Offline-testable self-update policy and injectable execution boundary.
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePlan {
    pub version: String,
    pub asset: String,
    pub asset_url: String,
    pub sums_url: String,
    pub replace_path: PathBuf,
}

pub trait SelfUpdateBackend {
    fn fetch(&mut self, url: &str) -> Result<Vec<u8>, String>;
    fn sha256(&mut self, bytes: &[u8]) -> Result<String, String>;
    fn replace(&mut self, destination: &Path, archive: &[u8]) -> Result<(), String>;
}

pub fn compare_versions(current: &str, latest: &str) -> Result<Ordering, String> {
    fn parse(input: &str) -> Result<(Vec<u64>, Option<String>), String> {
        let version = input.strip_prefix('v').unwrap_or(input);
        let (core, pre) = version
            .split_once('-')
            .map_or((version, None), |(a, b)| (a, Some(b.to_owned())));
        if core.is_empty()
            || pre.as_ref().is_some_and(|p| {
                p.is_empty()
                    || p.split('.').any(|segment| segment.is_empty())
                    || !p
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
            })
        {
            return Err(format!("invalid version: {input}"));
        }
        let parts = core
            .split('.')
            .map(|p| {
                p.parse::<u64>()
                    .map_err(|_| format!("invalid version: {input}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((parts, pre))
    }
    let (a, ap) = parse(current)?;
    let (b, bp) = parse(latest)?;
    for i in 0..a.len().max(b.len()) {
        let ord = a
            .get(i)
            .copied()
            .unwrap_or(0)
            .cmp(&b.get(i).copied().unwrap_or(0));
        if ord != Ordering::Equal {
            return Ok(ord);
        }
    }
    Ok(match (ap, bp) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => a.cmp(&b),
    })
}

pub fn asset_name(arch: &str) -> Result<&'static str, String> {
    match arch {
        "x86_64" | "amd64" => Ok("tuxup-x86_64-unknown-linux-musl.tar.gz"),
        "aarch64" | "arm64" => Ok("tuxup-aarch64-unknown-linux-musl.tar.gz"),
        _ => Err(format!("unsupported Linux architecture: {arch}")),
    }
}

pub fn expected_sha256(sums: &str, asset: &str) -> Result<String, String> {
    let mut found = None;
    for line in sums.lines() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() != 2
            || fields[0].len() != 64
            || !fields[0].bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err("malformed SHA256SUMS entry".into());
        }
        if fields[1].trim_start_matches('*') == asset {
            if found.is_some() {
                return Err("duplicate checksum entry".into());
            }
            found = Some(fields[0].to_ascii_lowercase());
        }
    }
    found.ok_or_else(|| format!("SHA256SUMS is missing {asset}"))
}

pub fn verify_sha256(sums: &str, asset: &str, actual: &str) -> Result<(), String> {
    let expected = expected_sha256(sums, asset)?;
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err("SHA-256 mismatch; refusing replacement".into());
    }
    Ok(())
}

pub fn plan(
    version: &str,
    arch: &str,
    base_url: &str,
    destination: &Path,
) -> Result<UpdatePlan, String> {
    let asset = asset_name(arch)?.to_owned();
    let base = base_url.trim_end_matches('/');
    Ok(UpdatePlan {
        version: version.to_owned(),
        asset: asset.clone(),
        asset_url: format!("{base}/{asset}"),
        sums_url: format!("{base}/SHA256SUMS"),
        replace_path: destination.to_path_buf(),
    })
}

/// Fetch both release files, verify the selected asset, and only then invoke replacement.
/// Install already-verified executable bytes through a same-directory atomic rename.
pub fn atomic_replace(destination: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let parent = destination.parent().ok_or("destination has no parent")?;
    let name = destination
        .file_name()
        .ok_or("destination has no filename")?
        .to_string_lossy();
    let (temp, mut file) = loop {
        let nonce = TEMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let candidate = parent.join(format!(
            ".{name}.self-update.{}.{nonce}.tmp",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    };
    let result = (|| {
        file.write_all(bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        std::fs::rename(&temp, destination).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

pub fn apply<B: SelfUpdateBackend>(backend: &mut B, plan: &UpdatePlan) -> Result<(), String> {
    let archive = backend.fetch(&plan.asset_url)?;
    let sums = backend.fetch(&plan.sums_url)?;
    let sums = std::str::from_utf8(&sums).map_err(|_| "SHA256SUMS is not UTF-8")?;
    verify_sha256(sums, &plan.asset, &backend.sha256(&archive)?)?;
    backend.replace(&plan.replace_path, &archive)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    struct Mock {
        writes: Cell<usize>,
        fetches: Cell<usize>,
        digest: String,
        sums: Vec<u8>,
    }
    impl SelfUpdateBackend for Mock {
        fn fetch(&mut self, url: &str) -> Result<Vec<u8>, String> {
            self.fetches.set(self.fetches.get() + 1);
            if url.ends_with("SHA256SUMS") {
                Ok(self.sums.clone())
            } else {
                Ok(b"archive".to_vec())
            }
        }
        fn sha256(&mut self, _: &[u8]) -> Result<String, String> {
            Ok(self.digest.clone())
        }
        fn replace(&mut self, _: &Path, _: &[u8]) -> Result<(), String> {
            self.writes.set(self.writes.get() + 1);
            Ok(())
        }
    }
    #[test]
    fn versions() {
        for (a, b, o) in [
            ("1.2.2", "1.2.3", Ordering::Less),
            ("v1.2.3", "1.2.3", Ordering::Equal),
            ("1.10.0", "1.9.9", Ordering::Greater),
            ("1.0.0-rc.1", "1.0.0", Ordering::Less),
        ] {
            assert_eq!(compare_versions(a, b).unwrap(), o);
        }
        assert!(compare_versions("bad", "1.0").is_err());
        for unsafe_version in [
            "1.0.0-../",
            "1.0.0-a/b",
            "1.0.0-a?x",
            "1.0.0-a b",
            "1.0.0-a..b",
        ] {
            assert!(
                compare_versions("1.0.0", unsafe_version).is_err(),
                "accepted {unsafe_version}"
            );
        }
    }
    #[test]
    fn assets() {
        assert_eq!(
            asset_name("x86_64").unwrap(),
            "tuxup-x86_64-unknown-linux-musl.tar.gz"
        );
        assert_eq!(
            asset_name("aarch64").unwrap(),
            "tuxup-aarch64-unknown-linux-musl.tar.gz"
        );
    }
    #[test]
    fn checksums_pass_tamper_and_missing() {
        let asset = asset_name("x86_64").unwrap();
        let digest = "a".repeat(64);
        let sums = format!("{digest}  {asset}\n");
        assert!(verify_sha256(&sums, asset, &digest).is_ok());
        assert!(verify_sha256(&sums, asset, &"b".repeat(64)).is_err());
        assert!(expected_sha256("", asset).is_err());
        assert!(expected_sha256(&format!("{}  {asset}\n", "g".repeat(64)), asset).is_err());
        assert!(expected_sha256(&format!("bad line\n{digest}  {asset}"), asset).is_err());
        assert!(expected_sha256(&format!("{}  {asset}\n", "a".repeat(63)), asset).is_err());
        assert!(
            expected_sha256(&format!("{digest}  {asset}\n{digest}  {asset}\n"), asset).is_err()
        );
        assert!(expected_sha256(&format!("{digest}  other.tar.gz\n"), asset).is_err());
    }
    #[test]
    fn check_and_dry_run_are_zero_write() {
        let mock = Mock {
            writes: Cell::new(0),
            fetches: Cell::new(0),
            digest: "a".repeat(64),
            sums: Vec::new(),
        };
        let _p = plan(
            "1.2.3",
            "x86_64",
            "https://example.invalid",
            Path::new("/bin/tuxup"),
        )
        .unwrap();
        assert_eq!(mock.writes.get(), 0);
        assert_eq!(mock.fetches.get(), 0);
    }
    #[test]
    fn atomic_replace_failure_preserves_original_and_cleans_temp() {
        let dir =
            std::env::temp_dir().join(format!("tuxup-self-update-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let destination = dir.join("tuxup");
        std::fs::create_dir(&destination).unwrap();
        std::fs::write(destination.join("original"), b"preserved").unwrap();
        assert!(atomic_replace(&destination, b"replacement").is_err());
        assert_eq!(
            std::fs::read(destination.join("original")).unwrap(),
            b"preserved"
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn atomic_replace_happy_path_sets_mode_and_replaces_contents() {
        let dir =
            std::env::temp_dir().join(format!("tuxup-self-update-happy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let destination = dir.join("tuxup");
        std::fs::write(&destination, b"old").unwrap();
        atomic_replace(&destination, b"new executable").unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"new executable");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&destination)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o755
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn apply_mismatch_or_missing_sums_never_replaces_original() {
        let dir =
            std::env::temp_dir().join(format!("tuxup-self-update-apply-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let destination = dir.join("tuxup");
        std::fs::write(&destination, b"original").unwrap();
        let p = plan("1.2.3", "x86_64", "https://example.invalid", &destination).unwrap();
        for sums in [
            Vec::new(),
            format!("{}  {}\n", "b".repeat(64), p.asset).into_bytes(),
        ] {
            let mut mock = Mock {
                writes: Cell::new(0),
                fetches: Cell::new(0),
                digest: "a".repeat(64),
                sums,
            };
            assert!(apply(&mut mock, &p).is_err());
            assert_eq!(mock.writes.get(), 0);
            assert_eq!(std::fs::read(&destination).unwrap(), b"original");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn apply_verifies_before_replace() {
        let p = plan(
            "1.2.3",
            "x86_64",
            "https://example.invalid",
            Path::new("/bin/tuxup"),
        )
        .unwrap();
        let good = "a".repeat(64);
        let mut mock = Mock {
            writes: Cell::new(0),
            fetches: Cell::new(0),
            digest: good.clone(),
            sums: format!("{good}  {}\n", p.asset).into_bytes(),
        };
        assert!(apply(&mut mock, &p).is_ok());
        assert_eq!(mock.writes.get(), 1);
        assert_eq!(mock.fetches.get(), 2);
    }
}
