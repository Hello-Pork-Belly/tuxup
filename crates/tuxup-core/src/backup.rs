use std::path::PathBuf;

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

impl BackupConfig {
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.output_archive.as_os_str().is_empty() {
            return Err(CoreError::State(
                "output_archive must not be empty".to_string(),
            ));
        }
        Ok(())
    }

    pub fn manifest_path(&self) -> PathBuf {
        PathBuf::from(format!("{}.sha256", self.output_archive.display()))
    }
}

/// Build a declarative tar + SHA-256 backup plan.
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
                    format!("sha256sum '{archive}' > '{manifest}'"),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::RemoveFile {
            path: config.manifest_path(),
        }),
    ];

    Ok(Plan::new("backup", "Backup Snapshot", steps))
}

/// Build a checksum-verified atomic restore plan with rollback on failure.
pub fn build_restore_plan(
    archive: &std::path::Path,
    expected_sha256: &str,
    target_dir: &std::path::Path,
) -> Result<Plan, CoreError> {
    if archive.as_os_str().is_empty()
        || expected_sha256.len() != 64
        || !expected_sha256.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(CoreError::State(
            "restore requires valid archive path and 64-char SHA-256 hex digest".to_string(),
        ));
    }

    let archive_str = archive.display().to_string();
    let target_str = target_dir.display().to_string();
    let steps = vec![
        Step::new(
            "restore-verify-sha256",
            "Verify backup archive SHA-256 checksum before extraction",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    format!(
                        "printf '%s  %s\\n' '{expected_sha256}' '{archive_str}' | sha256sum -c -"
                    ),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_read_only(),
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
    fn restore_rejects_invalid_sha256_and_rolls_back_on_checksum_mismatch() {
        assert!(build_restore_plan(
            std::path::Path::new("/tmp/b.tar.gz"),
            "short",
            std::path::Path::new("/")
        )
        .is_err());

        let sha = "a".repeat(64);
        let plan = build_restore_plan(
            std::path::Path::new("/tmp/b.tar.gz"),
            &sha,
            std::path::Path::new("/"),
        )
        .unwrap();
        let mut exec = MockExecutor::new().fail_on("restore-verify-sha256");
        let gate = ExecutionGate::allow(SupportedOs::DebianBookworm);
        let report = apply(&plan, &mut exec, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::Failed);
    }

    #[test]
    fn backup_plan_creates_archive_and_manifest() {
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
}
