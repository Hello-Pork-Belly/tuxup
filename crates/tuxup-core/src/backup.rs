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
    #[serde(default = "default_retention_days")]
    pub retention_days: u32,
    #[serde(default)]
    pub rolling_archive: bool,
}

fn default_retention_days() -> u32 {
    7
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
        if !(1..=365).contains(&self.retention_days) {
            return Err(CoreError::State(
                "backup retention must be between 1 and 365 days".into(),
            ));
        }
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
    let archive_name = config
        .output_archive
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let prune_pattern = if config.rolling_archive {
        format!(
            "{}-*.tar.gz*",
            archive_name
                .strip_suffix(".tar.gz")
                .unwrap_or(&archive_name)
        )
    } else {
        format!("{}*", archive_name)
    };

    let create = if config.rolling_archive {
        Action::Command {
            program: "sh".into(),
            args: vec![
                "-c".into(),
                r#"set -eu; base="$1"; archive="${base%.tar.gz}-$(date -u +%Y%m%dT%H%M%SZ).tar.gz"; tar -czf "$archive" "$2" "$3" "$4"; printf '%s\\n' "$archive" > "$base.latest""#.into(),
                "_".into(),
                archive.clone(),
                config.state_dir.display().to_string(),
                config.proxy_dir.display().to_string(),
                config.apps_dir.display().to_string(),
            ],
            sudo: true,
        }
    } else {
        Action::Command {
            program: "tar".into(),
            args: vec![
                "-czf".into(),
                archive.clone(),
                config.state_dir.display().to_string(),
                config.proxy_dir.display().to_string(),
                config.apps_dir.display().to_string(),
            ],
            sudo: true,
        }
    };
    let create_rollback = if config.rolling_archive {
        Action::Command {
            program: "sh".into(),
            args: vec!["-c".into(), "set -eu; base=\"$1\"; if [ -f \"$base.latest\" ]; then archive=\"$(cat \"$base.latest\")\"; rm -f -- \"$archive\" \"$archive.sha256\" \"$base.latest\"; fi".into(), "_".into(), archive.clone()],
            sudo: true,
        }
    } else {
        Action::RemoveFile {
            path: config.output_archive.clone(),
        }
    };
    let checksum = if config.rolling_archive {
        r#"set -eu; base="$1"; archive="$(cat "$base.latest")"; sha256sum "$archive" > "$archive.sha256""#.to_string()
    } else {
        "sha256sum \"$1\" > \"$2\"".to_string()
    };
    let checksum_args = if config.rolling_archive {
        vec!["-c".into(), checksum, "_".into(), archive.clone()]
    } else {
        vec![
            "-c".into(),
            checksum,
            "_".into(),
            archive.clone(),
            manifest.clone(),
        ]
    };
    let steps = vec![
        Step::new(
            "backup-create-archive",
            format!(
                "Create {} tar.gz snapshot at {archive}",
                if config.rolling_archive {
                    "rolling"
                } else {
                    ""
                }
            ),
            create,
            IdempotencyCheck::Always,
        )
        .with_rollback(create_rollback),
        Step::new(
            "backup-write-sha256",
            "Generate SHA-256 checksum manifest",
            Action::Command {
                program: "sh".into(),
                args: checksum_args,
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::RemoveFile {
            path: PathBuf::from(manifest),
        })
        .with_sudo(true),
        Step::new(
            "backup-prune-expired",
            format!(
                "Prune rolling backups older than {} days",
                config.retention_days
            ),
            Action::Command {
                program: "find".to_string(),
                args: vec![
                    config
                        .output_archive
                        .parent()
                        .unwrap_or(Path::new("."))
                        .display()
                        .to_string(),
                    "-maxdepth".to_string(),
                    "1".to_string(),
                    "-type".to_string(),
                    "f".to_string(),
                    "-name".to_string(),
                    prune_pattern,
                    "-mtime".to_string(),
                    format!("+{}", config.retention_days),
                    "-delete".to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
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

    let stopped_containers = pre_restore_dir
        .join("stopped-containers")
        .display()
        .to_string();
    let stop_script = r#"set -eu
 tgt="$1"; rdir="$2"; stopped="$3"; created=0
 on_exit() {
   rc=$?; trap - EXIT
   if [ "$rc" -ne 0 ] && [ "$created" -eq 1 ]; then
     if [ -f "$stopped" ] && command -v docker >/dev/null 2>&1; then
       while IFS= read -r id; do [ -n "$id" ] && docker start "$id" >/dev/null 2>&1 || :; done < "$stopped"
     fi
     rm -rf "$rdir"
   fi
   exit "$rc"
 }
 trap on_exit EXIT
 umask 077
 mkdir "$rdir" || exit 1
 created=1
 chmod 0700 "$rdir"
 treal=$(cd -P "$tgt" && pwd -P)
 tprefix="$treal"; [ "$treal" = / ] && tprefix=""
 rreal=$(cd -P "$rdir" && pwd -P)
 for d in var/lib/tuxup etc/caddy opt/tuxup; do
   managed="$treal/$d"
   if [ -d "$managed" ]; then
     dreal=$(cd -P "$managed" && pwd -P)
     case "$rreal" in "$dreal"|"$dreal"/*) echo 'recovery dir inside managed target' >&2; exit 1;; esac
   fi
 done
 : > "$stopped"
 if ! command -v docker >/dev/null 2>&1; then trap - EXIT; exit 0; fi
 if command -v systemctl >/dev/null 2>&1 && ! systemctl is-active --quiet docker; then trap - EXIT; exit 0; fi
 ids=$(docker ps --no-trunc -q --filter label=managed-by=tuxup) || exit 1
 while IFS= read -r id; do
   [ -n "$id" ] || continue
   case "$id" in *[!0-9a-f]*) echo 'invalid container id' >&2; exit 1;; esac
   [ "${#id}" -eq 64 ] || { echo 'invalid container id' >&2; exit 1; }
   mounts=$(docker inspect --format '{{range .Mounts}}{{println .Source}}{{end}}' "$id") || exit 1
   matched=0
   while IFS= read -r source; do
     [ -n "$source" ] || continue
     if [ -d "$(dirname "$source")" ]; then
       source_parent=$(cd -P "$(dirname "$source")" && pwd -P) || exit 1
       source_real="$source_parent/$(basename "$source")"
     else source_real="$source"; fi
     for d in var/lib/tuxup etc/caddy opt/tuxup; do
       managed="$tprefix/$d"
       case "$source_real" in "$managed"|"$managed"/*) matched=1;; esac
     done
   done <<EOF_MOUNTS
$mounts
EOF_MOUNTS
   if [ "$matched" -eq 1 ]; then
     printf '%s\n' "$id" >> "$stopped"
     docker stop -t 30 "$id" >/dev/null || exit 1
   fi
 done <<EOF_IDS
$ids
EOF_IDS
 trap - EXIT
 exit 0"#;
    let rollback_stop_script = r#"set -eu
 rdir="$1"; stopped="$2"
 [ -f "$stopped" ] || { echo 'missing stopped-containers state' >&2; exit 1; }
 if [ ! -s "$stopped" ]; then rm -f "$stopped"; rmdir "$rdir" 2>/dev/null || :; exit 0; fi
 command -v docker >/dev/null 2>&1 || exit 1
 rc=0
 while IFS= read -r id; do
   [ -n "$id" ] || continue
   case "$id" in *[!0-9a-f]*) rc=1; continue;; esac
   [ "${#id}" -eq 64 ] || { rc=1; continue; }
   docker start "$id" >/dev/null || rc=1
 done < "$stopped"
 if [ "$rc" -eq 0 ]; then rm -f "$stopped"; rmdir "$rdir" 2>/dev/null || :; fi
 exit "$rc""#;
    let start_script = r#"set -eu
 stopped="$1"; [ -f "$stopped" ] || { echo 'missing stopped-containers state' >&2; exit 1; }
 [ -s "$stopped" ] || exit 0
 command -v docker >/dev/null 2>&1 || exit 1
 started=""
 on_exit() {
   rc=$?; trap - EXIT
   if [ "$rc" -ne 0 ]; then
     for id in $started; do docker stop -t 30 "$id" >/dev/null 2>&1 || :; done
   fi
   exit "$rc"
 }
 trap on_exit EXIT
 while IFS= read -r id; do
   [ -n "$id" ] || continue
   case "$id" in *[!0-9a-f]*) exit 1;; esac
   [ "${#id}" -eq 64 ] || exit 1
   docker start "$id" >/dev/null || exit 1
   started="${started}${started:+
}$id"
 done < "$stopped"
 trap - EXIT
 exit 0"#;
    let stage_script = r#"set -eu
 tgt="$1"; rdir="$2"; stg="$3"; emp="$4"
 [ -d "$rdir" ] || { echo 'missing restore recovery directory' >&2; exit 1; }
 [ ! -e "$stg" ] && [ ! -e "$emp" ] || { echo 'restore staging path already exists' >&2; exit 1; }
 dirs=""
 for d in var/lib/tuxup etc/caddy opt/tuxup; do [ -e "$tgt/$d" ] && dirs="$dirs $d"; done
 if [ -n "$dirs" ]; then tar -czf "$stg" -C "$tgt" $dirs; else : > "$emp"; fi"#;
    let stage_rollback = r#"set -eu
 tgt="$1"; rdir="$2"; stg="$3"; emp="$4"
 if [ -f "$stg" ]; then
   rm -rf "$tgt/var/lib/tuxup" "$tgt/etc/caddy" "$tgt/opt/tuxup"
   tar -xzf "$stg" -C "$tgt"
 elif [ -f "$emp" ]; then
   rm -rf "$tgt/var/lib/tuxup" "$tgt/etc/caddy" "$tgt/opt/tuxup"
 else echo 'missing restore recovery snapshot' >&2; exit 1; fi
 rm -f "$stg" "$emp""#;

    let steps = vec![
        Step::new(
            "restore-verify-sha256",
            "Verify backup archive against expected SHA-256 digest before extraction",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "printf '%s  %s\n' \"$1\" \"$2\" | sha256sum -c -".to_string(),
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
            "restore-stop-containers",
            "Stop managed containers that mount restore target data",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    stop_script.to_string(),
                    "_".to_string(),
                    target_str.clone(),
                    pre_restore_dir_str.clone(),
                    stopped_containers.clone(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                rollback_stop_script.to_string(),
                "_".to_string(),
                pre_restore_dir_str.clone(),
                stopped_containers.clone(),
            ],
            sudo: true,
        }),
        Step::new(
            "restore-stage-previous",
            "Stage managed snapshot directories in exclusive isolated recovery directory",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    stage_script.to_string(),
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
                stage_rollback.to_string(),
                "_".to_string(),
                target_str.clone(),
                pre_restore_dir_str.clone(),
                pre_restore_archive.clone(),
                empty_marker.clone(),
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
            "restore-start-containers",
            "Restart containers stopped for restore",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    start_script.to_string(),
                    "_".to_string(),
                    stopped_containers,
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

    fn restore_step<'a>(plan: &'a Plan, id: &str) -> &'a Step {
        plan.steps.iter().find(|step| step.id == id).unwrap()
    }

    fn run_shell_step(step: &Step, path: Option<&Path>) -> std::process::ExitStatus {
        let Action::Command { program, args, .. } = &step.action else {
            panic!("expected command action")
        };
        let mut command = std::process::Command::new(program);
        command.args(args);
        if let Some(path) = path {
            command.env("PATH", format!("{}:/bin:/usr/bin", path.display()));
        }
        command.status().unwrap()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tuxup-restore-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[cfg(unix)]
    fn executable(path: &Path, contents: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, contents).unwrap();
        let mut perms = std::fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).unwrap();
    }

    #[cfg(unix)]
    fn fake_tools(dir: &Path) -> PathBuf {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        executable(
            &bin.join("docker"),
            r##"#!/bin/sh
log="${FAKE_LOG:?}"
id1=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
id2=fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210
id3=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
case "$1" in
  ps) printf 'ps:%s\n' "$*" >> "$log"; if [ "${BAD_ID:-0}" = 1 ]; then printf 'bad-id\n'; else case "$*" in *label=managed-by=tuxup*) printf '%s\n' "$id1" "$id2";; *) printf '%s\n' "$id1" "$id2" "$id3";; esac; fi;;
  inspect)
    id="$4"; printf 'inspect:%s\n' "$id" >> "$log"
    if [ "$id" = "$id1" ]; then printf '%s/var/lib/tuxup/db\n' "$TEST_TARGET"
    elif [ "${MATCH_ALL:-0}" = 1 ]; then printf '%s/opt/tuxup/data\n' "$TEST_TARGET"
    else printf '/outside/data\n'; fi;;
  stop) id="$4"; printf 'stop:%s\n' "$id" >> "$log"; [ "${FAIL_STOP_ID:-}" != "$id" ];;
  start) id="$2"; printf 'start:%s\n' "$id" >> "$log"; [ "${FAIL_START_ID:-}" != "$id" ];;
  *) exit 2;;
esac
"##,
        );
        executable(
            &bin.join("systemctl"),
            "#!/bin/sh\n[ \"${SYSTEM_ACTIVE:-1}\" = 1 ]\n",
        );
        bin
    }

    #[cfg(unix)]
    fn shell_env(
        step: &Step,
        path: &Path,
        target: &Path,
        log: &Path,
        extras: &[(&str, &str)],
    ) -> std::process::ExitStatus {
        let Action::Command { program, args, .. } = &step.action else {
            panic!("expected command")
        };
        let mut cmd = std::process::Command::new(program);
        cmd.args(args)
            .env("PATH", format!("{}:/bin:/usr/bin", path.display()))
            .env("TEST_TARGET", target)
            .env("FAKE_LOG", log);
        for (key, value) in extras {
            cmd.env(key, value);
        }
        cmd.status().unwrap()
    }

    #[cfg(unix)]
    fn run_restore_action(
        action: &Action,
        path: &Path,
        target: &Path,
        log: &Path,
        extras: &[(&str, &str)],
    ) -> std::process::ExitStatus {
        let Action::Command { program, args, .. } = action else {
            panic!("expected command")
        };
        let mut cmd = std::process::Command::new(program);
        cmd.args(args)
            .env("PATH", format!("{}:/bin:/usr/bin", path.display()))
            .env("TEST_TARGET", target)
            .env("FAKE_LOG", log);
        for (key, value) in extras {
            cmd.env(key, value);
        }
        cmd.status().unwrap()
    }

    #[cfg(unix)]
    fn restore_test_plan(base: &Path) -> (Plan, PathBuf) {
        let target = base.join("target");
        std::fs::create_dir_all(target.join("var/lib/tuxup")).unwrap();
        std::fs::create_dir_all(target.join("opt/tuxup")).unwrap();
        let plan = build_restore_plan(base.join("archive.tgz").as_path(), &"d".repeat(64), &target)
            .unwrap();
        (plan, target)
    }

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
        assert_eq!(
            exec_rb.rolled_back,
            vec!["restore-stage-previous", "restore-stop-containers"]
        );
    }

    #[test]
    fn restore_plan_order_and_failure_compensation_matrix() {
        let plan = build_restore_plan(
            Path::new("/tmp/archive.tgz"),
            &"a".repeat(64),
            Path::new("/"),
        )
        .unwrap();
        let ids = plan
            .steps
            .iter()
            .map(|step| step.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            vec![
                "restore-verify-sha256",
                "restore-stop-containers",
                "restore-stage-previous",
                "restore-extract-archive",
                "restore-start-containers",
                "restore-cleanup-staging",
            ]
        );
        assert!(restore_step(&plan, "restore-stop-containers")
            .rollback
            .is_some());
        assert!(restore_step(&plan, "restore-start-containers")
            .rollback
            .is_none());

        let gate = ExecutionGate::allow(SupportedOs::DebianBookworm);
        let mut stage_fail = MockExecutor::new().fail_on("restore-stage-previous");
        let report = apply(&plan, &mut stage_fail, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert_eq!(stage_fail.rolled_back, vec!["restore-stop-containers"]);

        let mut extract_fail = MockExecutor::new().fail_on("restore-extract-archive");
        let report = apply(&plan, &mut extract_fail, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert_eq!(
            extract_fail.rolled_back,
            vec!["restore-stage-previous", "restore-stop-containers"]
        );

        let mut start_fail = MockExecutor::new()
            .fail_on("restore-start-containers")
            .fail_rollback_on("restore-stage-previous");
        let report = apply(&plan, &mut start_fail, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::PartiallyRolledBack);
        assert_eq!(start_fail.rolled_back, vec!["restore-stop-containers"]);
        let rollback_calls = start_fail
            .calls
            .iter()
            .filter(|call| call.starts_with("rollback:"))
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            rollback_calls,
            vec![
                "rollback:restore-stage-previous",
                "rollback:restore-stop-containers"
            ]
        );

        let mut happy = MockExecutor::new();
        let report = apply(&plan, &mut happy, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::Applied);
        let runs = happy
            .calls
            .iter()
            .filter(|call| call.starts_with("run:"))
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            runs,
            ids.iter().map(|id| format!("run:{id}")).collect::<Vec<_>>()
        );
    }

    #[test]
    fn rolling_backup_uses_timestamped_archives_and_retention_prune() {
        let cfg = BackupConfig {
            state_dir: PathBuf::from("/state"),
            proxy_dir: PathBuf::from("/proxy"),
            apps_dir: PathBuf::from("/apps"),
            output_archive: PathBuf::from("/backups/site.tar.gz"),
            retention_days: 7,
            rolling_archive: true,
        };
        let plan = build_backup_plan(&cfg).unwrap();
        let create = &plan.steps[0];
        assert!(
            matches!(&create.action, Action::Command { args, .. } if args[1].contains("date -u") && args[1].contains(".latest"))
        );
        let prune = &plan.steps[2];
        assert!(
            matches!(&prune.action, Action::Command { args, .. } if args.contains(&"site-*.tar.gz*".to_string()) && args.contains(&"+7".to_string()))
        );
        assert!(create.rollback.is_some());
    }

    #[test]
    fn backup_plan_creates_archive_and_manifest_with_structured_args() {
        let cfg = BackupConfig {
            state_dir: PathBuf::from("/var/lib/tuxup"),
            proxy_dir: PathBuf::from("/etc/caddy"),
            apps_dir: PathBuf::from("/opt/tuxup"),
            output_archive: PathBuf::from("/tmp/tuxup-backup.tar.gz"),
            retention_days: 7,
            rolling_archive: false,
        };
        let plan = build_backup_plan(&cfg).unwrap();
        assert_eq!(cfg.retention_days, 7);
        let prune = plan
            .steps
            .iter()
            .find(|step| step.id == "backup-prune-expired")
            .unwrap();
        assert!(prune.description.contains("7 days"));
        assert!(
            matches!(&prune.action, Action::Command { program, args, .. } if program == "find" && args.iter().any(|arg| arg == "+7"))
        );
        let mut exec = MockExecutor::new();
        let gate = ExecutionGate::allow(SupportedOs::DebianBookworm);
        let report = apply(&plan, &mut exec, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::Applied);
    }

    #[cfg(unix)]
    #[test]
    fn restore_stop_selects_only_managed_in_target_mounts_and_rollback_restarts() {
        const ID1: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let base = temp_dir("select");
        let (plan, target) = restore_test_plan(&base);
        let bin = fake_tools(&base);
        let log = base.join("calls.log");
        let stop = restore_step(&plan, "restore-stop-containers");
        assert!(shell_env(stop, &bin, &target, &log, &[]).success());
        let stopped_path = match &stop.action {
            Action::Command { args, .. } => PathBuf::from(&args[5]),
            _ => unreachable!(),
        };
        assert_eq!(
            std::fs::read_to_string(&stopped_path).unwrap(),
            format!("{ID1}\n")
        );
        let logged = std::fs::read_to_string(&log).unwrap();
        assert!(logged.contains("--filter label=managed-by=tuxup"));
        assert!(logged.contains(&format!("stop:{ID1}")));
        assert!(!logged.contains("stop:fedcba"));
        assert!(!logged.contains("inspect:aaaaaaaa"));
        assert!(restore_step(&plan, "restore-stop-containers")
            .rollback
            .is_some());
        let rollback = stop.rollback.as_ref().unwrap();
        assert!(run_restore_action(rollback, &bin, &target, &log, &[]).success());
        assert!(!stopped_path.parent().unwrap().exists());
        assert!(std::fs::read_to_string(log)
            .unwrap()
            .contains(&format!("start:{ID1}")));
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn restore_stop_failure_restarts_recorded_ids_and_removes_recovery_dir() {
        const ID1: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        const ID2: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let base = temp_dir("stop-fail");
        let (plan, target) = restore_test_plan(&base);
        let bin = fake_tools(&base);
        let log = base.join("calls.log");
        let stop = restore_step(&plan, "restore-stop-containers");
        assert!(!shell_env(
            stop,
            &bin,
            &target,
            &log,
            &[("MATCH_ALL", "1"), ("FAIL_STOP_ID", ID2)]
        )
        .success());
        let logged = std::fs::read_to_string(&log).unwrap();
        assert!(logged.contains(&format!("start:{ID1}")));
        assert!(logged.contains(&format!("start:{ID2}")));
        if let Action::Command { args, .. } = &stop.action {
            assert!(!Path::new(&args[4]).exists());
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn restore_stop_rollback_attempts_all_ids_and_preserves_state_on_failure() {
        const ID1: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        const ID2: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let base = temp_dir("rollback-fail");
        let (plan, target) = restore_test_plan(&base);
        let bin = fake_tools(&base);
        let log = base.join("calls.log");
        let stop = restore_step(&plan, "restore-stop-containers");
        assert!(shell_env(stop, &bin, &target, &log, &[("MATCH_ALL", "1")]).success());
        let rollback = stop.rollback.as_ref().unwrap();
        assert!(
            !run_restore_action(rollback, &bin, &target, &log, &[("FAIL_START_ID", ID2)]).success()
        );
        let logged = std::fs::read_to_string(&log).unwrap();
        assert!(logged.contains(&format!("start:{ID1}")));
        assert!(logged.contains(&format!("start:{ID2}")));
        if let Action::Command { args, .. } = &stop.action {
            assert!(Path::new(&args[4]).is_dir());
            assert!(Path::new(&args[5]).is_file());
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn restore_start_failure_restops_containers_already_started() {
        const ID1: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        const ID2: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let base = temp_dir("start-fail");
        let (plan, target) = restore_test_plan(&base);
        let bin = fake_tools(&base);
        let log = base.join("calls.log");
        let start = restore_step(&plan, "restore-start-containers");
        if let Action::Command { args, .. } = &start.action {
            let stopped = Path::new(&args[3]);
            std::fs::create_dir_all(stopped.parent().unwrap()).unwrap();
            std::fs::write(stopped, format!("{ID1}\n{ID2}\n")).unwrap();
        }
        assert!(!shell_env(start, &bin, &target, &log, &[("FAIL_START_ID", ID2)]).success());
        let logged = std::fs::read_to_string(&log).unwrap();
        assert!(logged.contains(&format!("start:{ID1}")));
        assert!(logged.contains(&format!("stop:{ID1}")));
        assert!(!logged.contains(&format!("stop:{ID2}")));
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn restore_stop_rejects_malformed_discovered_container_id() {
        let base = temp_dir("bad-id");
        let (plan, target) = restore_test_plan(&base);
        let bin = fake_tools(&base);
        let log = base.join("calls.log");
        let stop = restore_step(&plan, "restore-stop-containers");
        assert!(!shell_env(stop, &bin, &target, &log, &[("BAD_ID", "1")]).success());
        if let Action::Command { args, .. } = &stop.action {
            assert!(
                !Path::new(&args[4]).exists(),
                "failed discovery cleans recovery state"
            );
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn restore_stop_is_empty_when_docker_missing_or_daemon_inactive() {
        let base = temp_dir("empty");
        let (plan, target) = restore_test_plan(&base);
        let empty_bin = base.join("empty-bin");
        std::fs::create_dir_all(&empty_bin).unwrap();
        let log = base.join("calls.log");
        let stop = restore_step(&plan, "restore-stop-containers");
        assert!(shell_env(stop, &empty_bin, &target, &log, &[]).success());
        let stopped = match &stop.action {
            Action::Command { args, .. } => PathBuf::from(&args[5]),
            _ => unreachable!(),
        };
        assert!(stopped.is_file());
        assert_eq!(std::fs::metadata(&stopped).unwrap().len(), 0);
        let rollback = stop.rollback.as_ref().unwrap();
        let snapshot = stopped.parent().unwrap().join("snapshot.tar.gz");
        std::fs::write(&snapshot, b"preserve on compensation failure").unwrap();
        assert!(run_restore_action(rollback, &empty_bin, &target, &log, &[]).success());
        assert!(
            snapshot.is_file(),
            "container rollback must not discard a snapshot left by failed data rollback"
        );
        assert!(!stopped.exists());
        std::fs::remove_file(snapshot).unwrap();
        std::fs::remove_dir(stopped.parent().unwrap()).unwrap();

        let bin = fake_tools(&base);
        assert!(shell_env(stop, &bin, &target, &log, &[("SYSTEM_ACTIVE", "0")]).success());
        assert_eq!(std::fs::metadata(&stopped).unwrap().len(), 0);
        assert!(!std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("ps:"));
        assert!(run_restore_action(rollback, &bin, &target, &log, &[]).success());
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn restore_stage_preconditions_and_tar_exit_two_fail_closed() {
        let base = temp_dir("stage-guards");
        let (plan, target) = restore_test_plan(&base);
        let stage = restore_step(&plan, "restore-stage-previous");
        assert!(
            !run_shell_step(stage, None).success(),
            "missing recovery dir must fail"
        );
        let bin = base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let stop = restore_step(&plan, "restore-stop-containers");
        assert!(shell_env(stop, &bin, &target, &base.join("log"), &[]).success());
        let Action::Command { args, .. } = &stage.action else {
            unreachable!()
        };
        let stg = PathBuf::from(&args[5]);
        let emp = PathBuf::from(&args[6]);
        std::fs::write(&stg, b"collision").unwrap();
        assert!(!run_shell_step(stage, None).success());
        std::fs::remove_file(&stg).unwrap();
        std::fs::write(&emp, b"collision").unwrap();
        assert!(!run_shell_step(stage, None).success());
        std::fs::remove_file(&emp).unwrap();
        executable(&bin.join("tar"), "#!/bin/sh\nexit 2\n");
        assert!(
            !run_shell_step(stage, Some(&bin)).success(),
            "tar exit 2 is not tolerated"
        );
        let _ = std::fs::remove_dir_all(base);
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

        let stop_step = restore_step(&plan, "restore-stop-containers");
        assert!(run_shell_step(stop_step, None).success());
        let stage_step = restore_step(&plan, "restore-stage-previous");
        let st = run_shell_step(stage_step, None);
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
        let stop_rollback = restore_step(&plan, "restore-stop-containers")
            .rollback
            .as_ref()
            .unwrap();
        let cleanup_step = Step::new(
            "stop-rollback-test",
            "cleanup",
            stop_rollback.clone(),
            IdempotencyCheck::Always,
        );
        assert!(run_shell_step(&cleanup_step, None).success());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn restore_stop_rejects_preexisting_recovery_dir_collision() {
        let base =
            std::env::temp_dir().join(format!("tuxup-restore-collide-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let archive = base.join("snap.tar.gz");
        let sha = "c".repeat(64);
        let plan = build_restore_plan(&archive, &sha, &base).unwrap();
        let stop_step = restore_step(&plan, "restore-stop-containers");
        let Action::Command { program, args, .. } = &stop_step.action else {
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
