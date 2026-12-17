use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::action::{Action, IdempotencyCheck, Step};
use crate::error::CoreError;
use crate::plan::Plan;

/// Declarative snapshot backup configuration (state, proxy, and app data).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupConfig {
    pub state_dir: PathBuf,
    pub proxy_dir: PathBuf,
    pub apps_dir: PathBuf,
    pub output_archive: PathBuf,
}

fn validate_safe_path(path: &Path, label: &str) -> Result<(), CoreError> {
    let s = path
        .to_str()
        .ok_or_else(|| CoreError::State(format!("{label} must be valid UTF-8")))?;
    if s.trim().is_empty() || s.contains('\n') || s.contains('\r') || s.contains('\0') {
        return Err(CoreError::State(format!(
            "{label} must not be empty or contain control characters"
        )));
    }
    Ok(())
}

impl BackupConfig {
    pub fn validate(&self) -> Result<(), CoreError> {
        validate_safe_path(&self.state_dir, "state_dir")?;
        validate_safe_path(&self.proxy_dir, "proxy_dir")?;
        validate_safe_path(&self.apps_dir, "apps_dir")?;
        validate_safe_path(&self.output_archive, "output_archive")?;
        Ok(())
    }

    pub fn manifest_path(&self) -> PathBuf {
        PathBuf::from(format!("{}.sha256", self.output_archive.display()))
    }
}

/// Build a declarative tar + SHA-256 backup plan using structured command arguments.
pub fn build_backup_plan(config: &BackupConfig) -> Result<Plan, CoreError> {
    config.validate()?;
    let archive = config.output_archive.display().to_string();
    let manifest = config.manifest_path().display().to_string();

    let steps = vec![
        Step::new(
            "backup-create-archive",
            format!("Create tar.gz snapshot at {archive}"),
            Action::Command {
                program: "tar".to_string(),
                args: vec![
                    "-czf".to_string(),
                    archive.clone(),
                    config.state_dir.display().to_string(),
                    config.proxy_dir.display().to_string(),
                    config.apps_dir.display().to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::RemoveFile {
            path: config.output_archive.clone(),
        }),
        Step::new(
            "backup-write-sha256",
            "Generate SHA-256 checksum manifest",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "sha256sum \"$1\" > \"$2\"".to_string(),
                    "_".to_string(),
                    archive,
                    manifest.clone(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::RemoveFile {
            path: PathBuf::from(manifest),
        })
        .with_sudo(true),
    ];

    Ok(Plan::new("backup", "Backup Snapshot", steps))
}

/// Build a checksum-verified staged restore plan with bounded pre-restore backup and rollback.
pub fn build_restore_plan(
    archive: &Path,
    expected_sha256: &str,
    target_dir: &Path,
) -> Result<Plan, CoreError> {
    validate_safe_path(archive, "archive")?;
    validate_safe_path(target_dir, "target_dir")?;
    if expected_sha256.len() != 64 || !expected_sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(CoreError::State(
            "restore requires valid archive path and 64-char SHA-256 hex digest".to_string(),
        ));
    }

    let archive_str = archive.display().to_string();
    let target_str = target_dir.display().to_string();
    static RESTORE_SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = RESTORE_SEQ.fetch_add(1, Ordering::Relaxed);
    let ts_nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base_temp = std::env::temp_dir()
        .canonicalize()
        .map_err(|err| CoreError::State(format!("failed to resolve temporary directory: {err}")))?;
    let canon_target = match target_dir.canonicalize() {
        Ok(p) => p,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => target_dir.to_path_buf(),
        Err(err) => {
            return Err(CoreError::State(format!(
                "failed to resolve restore target {}: {err}",
                target_dir.display()
            )));
        }
    };
    let pre_restore_dir = base_temp.join(format!(
        "tuxup-pre-restore-{}-{ts_nanos}-{seq}",
        std::process::id()
    ));
    for managed in ["var/lib/tuxup", "etc/caddy", "opt/tuxup"] {
        let managed_path = canon_target.join(managed);
        let resolved_managed = match managed_path.canonicalize() {
            Ok(p) => p,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => managed_path,
            Err(err) => {
                return Err(CoreError::State(format!(
                    "failed to resolve managed directory {}: {err}",
                    managed_path.display()
                )));
            }
        };
        if pre_restore_dir.starts_with(&resolved_managed)
            || base_temp.starts_with(&resolved_managed)
        {
            return Err(CoreError::State(format!(
                "recovery directory {} must reside outside managed target {}",
                pre_restore_dir.display(),
                resolved_managed.display()
            )));
        }
    }
    let pre_restore_dir_str = pre_restore_dir.display().to_string();
    let pre_restore_archive = pre_restore_dir
        .join("snapshot.tar.gz")
        .display()
        .to_string();
    let empty_marker = pre_restore_dir.join("empty").display().to_string();

    let steps = vec![
        Step::new(
            "restore-verify-sha256",
            "Verify backup archive against expected SHA-256 digest before extraction",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "printf '%s  %s\\n' \"$1\" \"$2\" | sha256sum -c -".to_string(),
                    "_".to_string(),
                    expected_sha256.to_ascii_lowercase(),
                    archive_str.clone(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_read_only(),
        Step::new(
            "restore-stage-previous",
            "Stage managed snapshot directories in exclusive isolated recovery directory",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "set -eu; tgt=\"$1\"; rdir=\"$2\"; stg=\"$3\"; emp=\"$4\"; umask 077; mkdir \"$rdir\"; chmod 0700 \"$rdir\"; rreal=\"$(cd -P \"$rdir\" && pwd -P)\"; for d in var/lib/tuxup etc/caddy opt/tuxup; do if [ -d \"$tgt/$d\" ]; then dreal=\"$(cd -P \"$tgt/$d\" && pwd -P)\"; case \"$rreal\" in \"$dreal\"|\"$dreal\"/*) echo 'recovery dir inside managed target' >&2; exit 1;; esac; fi; done; dirs=\"\"; for d in var/lib/tuxup etc/caddy opt/tuxup; do [ -e \"$tgt/$d\" ] && dirs=\"$dirs $d\"; done; if [ -n \"$dirs\" ]; then tar -czf \"$stg\" -C \"$tgt\" $dirs; else : > \"$emp\"; fi".to_string(),
                    "_".to_string(),
                    target_str.clone(),
                    pre_restore_dir_str.clone(),
                    pre_restore_archive.clone(),
                    empty_marker.clone(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                "set -eu; tgt=\"$1\"; rdir=\"$2\"; stg=\"$3\"; emp=\"$4\"; if [ -f \"$stg\" ]; then rm -rf \"$tgt/var/lib/tuxup\" \"$tgt/etc/caddy\" \"$tgt/opt/tuxup\"; tar -xzf \"$stg\" -C \"$tgt\"; elif [ -f \"$emp\" ]; then rm -rf \"$tgt/var/lib/tuxup\" \"$tgt/etc/caddy\" \"$tgt/opt/tuxup\"; else echo 'missing restore recovery snapshot' >&2; exit 1; fi; rm -rf \"$rdir\"".to_string(),
                "_".to_string(),
                target_str.clone(),
                pre_restore_dir_str.clone(),
                pre_restore_archive,
                empty_marker,
            ],
            sudo: true,
        }),
        Step::new(
            "restore-extract-archive",
            format!("Extract verified backup into {target_str}"),
            Action::Command {
                program: "tar".to_string(),
                args: vec![
                    "-xzf".to_string(),
                    archive_str,
                    "-C".to_string(),
                    target_str,
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        ),
        Step::new(
            "restore-cleanup-staging",
            "Remove isolated pre-restore recovery directory after verification",
            Action::RemoveDir {
                path: PathBuf::from(pre_restore_dir_str),
            },
            IdempotencyCheck::Always,
        )
        .with_sudo(true)
        .with_post_verify_cleanup(),
    ];

    Ok(Plan::new("restore", "Restore Snapshot", steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::MockExecutor;
    use crate::os::{ExecutionGate, SupportedOs};
    use crate::transaction::{apply, ApplyStatus};

    #[test]
    fn restore_rejects_invalid_sha256_and_rolls_back_on_extraction_failure() {
        assert!(build_restore_plan(
            Path::new("/tmp/b.tar.gz"),
            "short",
            Path::new("/var/lib/tuxup")
        )
        .is_err());

        let sha = "a".repeat(64);
        let plan = build_restore_plan(
            Path::new("/tmp/b.tar.gz"),
            &sha,
            Path::new("/var/lib/tuxup"),
        )
        .unwrap();

        // Checksum mismatch fails closed before any mutation
        let mut exec_fail = MockExecutor::new().fail_on("restore-verify-sha256");
        let gate = ExecutionGate::allow(SupportedOs::DebianBookworm);
        let r1 = apply(&plan, &mut exec_fail, &gate).unwrap();
        assert_eq!(r1.status, ApplyStatus::Failed);

        // Extraction failure triggers rollback via pre-restore snapshot
        let mut exec_rb = MockExecutor::new().fail_on("restore-extract-archive");
        let r2 = apply(&plan, &mut exec_rb, &gate).unwrap();
        assert_eq!(r2.status, ApplyStatus::RolledBack);
        assert!(exec_rb
            .rolled_back
            .contains(&"restore-stage-previous".to_string()));
    }

    #[test]
    fn backup_plan_creates_archive_and_manifest_with_structured_args() {
        let cfg = BackupConfig {
            state_dir: PathBuf::from("/var/lib/tuxup"),
            proxy_dir: PathBuf::from("/etc/caddy"),
            apps_dir: PathBuf::from("/opt/tuxup"),
            output_archive: PathBuf::from("/tmp/tuxup-backup.tar.gz"),
        };
        let plan = build_backup_plan(&cfg).unwrap();
        let mut exec = MockExecutor::new();
        let gate = ExecutionGate::allow(SupportedOs::DebianBookworm);
        let report = apply(&plan, &mut exec, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::Applied);
    }

    #[test]
    fn restore_staging_and_rollback_preserves_existing_and_removes_new_files() {
        let base = std::env::temp_dir().join(format!("tuxup-restore-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let tgt = base.join("root");
        let managed = tgt.join("var/lib/tuxup");
        std::fs::create_dir_all(&managed).unwrap();
        std::fs::write(managed.join("old.txt"), b"original-state").unwrap();
        let archive = base.join("snap.tar.gz");
        let sha = "b".repeat(64);
        let plan = build_restore_plan(&archive, &sha, &tgt).unwrap();

        let stage_step = plan
            .steps
            .iter()
            .find(|s| s.id == "restore-stage-previous")
            .unwrap();
        let Action::Command { program, args, .. } = &stage_step.action else {
            panic!("expected command action");
        };
        let st = std::process::Command::new(program)
            .args(args)
            .status()
            .unwrap();
        assert!(st.success());

        // Simulate partial extraction introducing a new file and overwriting old.txt
        std::fs::write(managed.join("old.txt"), b"corrupted").unwrap();
        std::fs::write(managed.join("new.txt"), b"partial-new").unwrap();

        let Some(Action::Command {
            program: rb_prog,
            args: rb_args,
            ..
        }) = &stage_step.rollback
        else {
            panic!("expected command rollback");
        };
        let rb_st = std::process::Command::new(rb_prog)
            .args(rb_args)
            .status()
            .unwrap();
        assert!(rb_st.success());

        assert_eq!(
            std::fs::read(managed.join("old.txt")).unwrap(),
            b"original-state"
        );
        assert!(!managed.join("new.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn restore_stage_rejects_preexisting_recovery_dir_collision() {
        let base =
            std::env::temp_dir().join(format!("tuxup-restore-collide-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let archive = base.join("snap.tar.gz");
        let sha = "c".repeat(64);
        let plan = build_restore_plan(&archive, &sha, &base).unwrap();
        let stage_step = plan
            .steps
            .iter()
            .find(|s| s.id == "restore-stage-previous")
            .unwrap();
        let Action::Command { program, args, .. } = &stage_step.action else {
            panic!("expected command action");
        };
        let rdir = Path::new(&args[4]);
        std::fs::create_dir_all(rdir).unwrap();
        let st = std::process::Command::new(program)
            .args(args)
            .status()
            .unwrap();
        assert!(
            !st.success(),
            "must fail closed on pre-existing recovery dir"
        );
        let _ = std::fs::remove_dir_all(rdir);
        let _ = std::fs::remove_dir_all(&base);
    }
}
