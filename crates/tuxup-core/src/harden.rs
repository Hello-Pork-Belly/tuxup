use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::action::{Action, IdempotencyCheck, Step};
use crate::error::CoreError;
use crate::os::SupportedOs;
use crate::plan::Plan;

/// Declarative parameters for Debian 12 and Ubuntu 22.04/24.04 VPS hardening.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardenConfig {
    pub ssh_port: u16,
    pub authorized_keys_path: PathBuf,
    pub enable_fail2ban: bool,
    pub enable_unattended_upgrades: bool,
}

impl HardenConfig {
    pub fn new(ssh_port: u16, authorized_keys_path: impl Into<PathBuf>) -> Self {
        Self {
            ssh_port,
            authorized_keys_path: authorized_keys_path.into(),
            enable_fail2ban: true,
            enable_unattended_upgrades: true,
        }
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        if self.ssh_port == 0 {
            return Err(CoreError::State(
                "ssh_port must be in 1..=65535".to_string(),
            ));
        }
        let s = self.authorized_keys_path.to_str().ok_or_else(|| {
            CoreError::State("authorized_keys_path must be valid UTF-8".to_string())
        })?;
        if s.trim().is_empty() || s.contains('\n') || s.contains('\r') || s.contains('\0') {
            return Err(CoreError::State(
                "authorized_keys_path must not be empty or contain control characters".to_string(),
            ));
        }
        Ok(())
    }
}

/// Build the anti-lockout, idempotent VPS hardening transaction plan.
///
/// Order: verify valid public keys -> write sshd drop-in -> `sshd -t` ->
/// reload `ssh` or restart socket-activated `ssh.socket` + verify active ->
/// configure UFW (always ensuring SSH port rule) -> fail2ban & unattended-upgrades.
pub fn build_harden_plan(config: &HardenConfig, os: SupportedOs) -> Result<Plan, CoreError> {
    config.validate()?;
    let _os_id = os.id();

    let auth_path = config.authorized_keys_path.display().to_string();
    let ssh_conf_path = PathBuf::from("/etc/ssh/sshd_config.d/99-tuxup-hardening.conf");
    let ssh_conf_str = ssh_conf_path.display().to_string();
    let ssh_conf_bak = format!("{ssh_conf_str}.bak");
    let ufw_bak = "/etc/ufw.tuxup.bak.tar.gz".to_string();
    let ssh_conf = format!(
        "Port {}\nPermitRootLogin prohibit-password\nPasswordAuthentication no\nPubkeyAuthentication yes\n",
        config.ssh_port
    );

    let mut steps = vec![
        Step::new(
            "harden-check-authorized-keys",
            "Verify valid SSH public key exists in authorized_keys before modifying sshd",
            Action::Command {
                program: "grep".to_string(),
                args: vec![
                    "-qE".to_string(),
                    "^(ssh-(ed25519|rsa|dss)|ecdsa-sha2-nistp(256|384|521)|sk-(ssh-ed25519|ecdsa-sha2-nistp256)@openssh\\.com) [A-Za-z0-9+/=]{16,}( .*)?$".to_string(),
                    auth_path,
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_read_only(),
        Step::new(
            "harden-backup-ssh-dropin",
            "Snapshot existing sshd hardening drop-in before modifying",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "set -eu; src=\"$1\"; bak=\"$2\"; if [ -f \"$src\" ]; then cp -p \"$src\" \"$bak\"; else rm -f \"$bak\"; fi".to_string(),
                    "_".to_string(),
                    ssh_conf_str.clone(),
                    ssh_conf_bak.clone(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                "set -eu; src=\"$1\"; bak=\"$2\"; if [ -f \"$bak\" ]; then mv \"$bak\" \"$src\"; else rm -f \"$src\"; fi; if systemctl is-active --quiet ssh; then systemctl reload ssh; elif systemctl is-active --quiet sshd; then systemctl reload sshd; elif systemctl is-active --quiet ssh.socket; then systemctl restart ssh.socket; else exit 1; fi".to_string(),
                "_".to_string(),
                ssh_conf_str,
                ssh_conf_bak.clone(),
            ],
            sudo: true,
        }),
        Step::new(
            "harden-write-sshd-config",
            "Write hardened sshd drop-in configuration",
            Action::WriteFile {
                path: ssh_conf_path.clone(),
                contents: ssh_conf,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::RemoveFile {
            path: ssh_conf_path,
        })
        .with_sudo(true),
        Step::new(
            "harden-sshd-preflight",
            "Validate sshd configuration with sshd -t before reload",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "install -d -m 0755 -o root -g root /run/sshd && $(command -v sshd || echo /usr/sbin/sshd) -t".to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_read_only(),
        Step::new(
            "harden-reload-sshd",
            "Reload ssh or restart its socket before enabling firewall",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "if systemctl is-active --quiet ssh; then systemctl reload ssh; elif systemctl is-active --quiet sshd; then systemctl reload sshd; elif systemctl is-active --quiet ssh.socket; then systemctl restart ssh.socket; else exit 1; fi".to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        ),
        Step::new(
            "harden-verify-sshd-active",
            format!("Confirm sshd is active and listening on port {}", config.ssh_port),
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "set +e; port=$1; i=1; while [ \"$i\" -le 5 ]; do if systemctl is-active --quiet ssh; then unit_ok=1; elif systemctl is-active --quiet sshd; then unit_ok=1; elif systemctl is-active --quiet ssh.socket; then unit_ok=1; else unit_ok=0; fi; if ss -Htln \"sport = :$port\" 2>/dev/null | grep -q .; then listen_ok=1; else listen_ok=0; fi; if [ \"$unit_ok\" -eq 1 ] && [ \"$listen_ok\" -eq 1 ]; then exit 0; fi; if [ \"$i\" -lt 5 ]; then sleep 1; fi; i=$((i + 1)); done; ssh_state=$(systemctl is-active ssh 2>/dev/null); ssh_state=${ssh_state:-inactive}; sshd_state=$(systemctl is-active sshd 2>/dev/null); sshd_state=${sshd_state:-inactive}; socket_state=$(systemctl is-active ssh.socket 2>/dev/null); socket_state=${socket_state:-inactive}; case \"$ssh_state\" in active|inactive|failed|activating|deactivating|unknown) ;; *) ssh_state=unknown;; esac; case \"$sshd_state\" in active|inactive|failed|activating|deactivating|unknown) ;; *) sshd_state=unknown;; esac; case \"$socket_state\" in active|inactive|failed|activating|deactivating|unknown) ;; *) socket_state=unknown;; esac; if ss -Htln \"sport = :$port\" 2>/dev/null | grep -q .; then listen_ok=1; else listen_ok=0; fi; printf 'ssh=%s sshd=%s ssh.socket=%s listening=%s port=%s\\n' \"$ssh_state\" \"$sshd_state\" \"$socket_state\" \"$listen_ok\" \"$port\" >&2; exit 1".to_string(),
                    "_".to_string(),
                    config.ssh_port.to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_read_only(),
        Step::new(
            "harden-install-ufw",
            "Install UFW when it is not already available",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "DEBIAN_FRONTEND=noninteractive apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y ufw".to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::CommandSucceeds {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "command -v ufw >/dev/null 2>&1".to_string(),
                ],
            },
        ),
        Step::new(
            "harden-backup-ufw",
            "Snapshot /etc/ufw and /etc/default/ufw before applying firewall baseline",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "set -eu; bak=\"$1\"; items=\"\"; for p in etc/ufw etc/default/ufw; do [ -e \"/$p\" ] && items=\"$items $p\"; done; if [ -n \"$items\" ]; then tar -czf \"$bak\" -C / $items; else rm -f \"$bak\"; fi".to_string(),
                    "_".to_string(),
                    ufw_bak.clone(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                "set -eu; bak=\"$1\"; if [ ! -f \"$bak\" ]; then exit 0; fi; tar -xzf \"$bak\" -C /; ufw_out=\"$(ufw status)\"; if printf '%s\\n' \"$ufw_out\" | grep -q '^Status: active'; then ufw reload; fi; rm -f \"$bak\"".to_string(),
                "_".to_string(),
                ufw_bak.clone(),
            ],
            sudo: true,
        }),
        Step::new(
            "harden-ufw-baseline",
            format!(
                "Configure UFW default deny incoming and allow SSH {} + 80/443",
                config.ssh_port
            ),
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    format!(
                        "ufw default deny incoming && ufw allow {}/tcp && ufw allow 80/tcp && ufw allow 443/tcp",
                        config.ssh_port
                    ),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "true".to_string(),
            args: vec![],
            sudo: false,
        }),
        Step::new(
            "harden-ufw-enable",
            "Enable UFW firewall if currently inactive",
            Action::Command {
                program: "ufw".to_string(),
                args: vec!["--force".to_string(), "enable".to_string()],
                sudo: true,
            },
            IdempotencyCheck::CommandSucceeds {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "ufw status | grep -q '^Status: active'".to_string(),
                ],
            },
        )
        .with_rollback(Action::Command {
            program: "ufw".to_string(),
            args: vec!["--force".to_string(), "disable".to_string()],
            sudo: true,
        }),
    ];

    if config.enable_fail2ban {
        steps.push(
            Step::new(
                "harden-fail2ban",
                "Install and enable fail2ban",
                Action::Command {
                    program: "sh".to_string(),
                    args: vec![
                        "-c".to_string(),
                        "DEBIAN_FRONTEND=noninteractive apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y fail2ban && systemctl enable --now fail2ban"
                            .to_string(),
                    ],
                    sudo: true,
                },
                IdempotencyCheck::CommandSucceeds {
                    program: "systemctl".to_string(),
                    args: vec![
                        "is-active".to_string(),
                        "--quiet".to_string(),
                        "fail2ban".to_string(),
                    ],
                },
            )
            .with_rollback(Action::Command {
                program: "systemctl".to_string(),
                args: vec![
                    "disable".to_string(),
                    "--now".to_string(),
                    "fail2ban".to_string(),
                ],
                sudo: true,
            }),
        );
    }

    if config.enable_unattended_upgrades {
        steps.push(Step::new(
            "harden-unattended-upgrades",
            "Install and enable unattended-upgrades",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "DEBIAN_FRONTEND=noninteractive apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y unattended-upgrades && DEBIAN_FRONTEND=noninteractive dpkg-reconfigure -f noninteractive unattended-upgrades".to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::FileExists {
                path: PathBuf::from("/etc/apt/apt.conf.d/20auto-upgrades"),
            },
        ));
    }

    steps.push(
        Step::new(
            "harden-cleanup-ssh-dropin-backup",
            "Remove temporary sshd drop-in backup after verification",
            Action::RemoveFile {
                path: PathBuf::from(ssh_conf_bak),
            },
            IdempotencyCheck::Always,
        )
        .with_sudo(true)
        .with_post_verify_cleanup(),
    );
    steps.push(
        Step::new(
            "harden-cleanup-ufw-backup",
            "Remove temporary UFW backup after verification",
            Action::RemoveFile {
                path: PathBuf::from(ufw_bak),
            },
            IdempotencyCheck::Always,
        )
        .with_sudo(true)
        .with_post_verify_cleanup(),
    );

    Ok(Plan::new("harden", "VPS Hardening", steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::MockExecutor;
    use crate::os::ExecutionGate;
    use crate::transaction::{apply, preview, rollback, ApplyStatus};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Output};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static MOCK_ID: AtomicUsize = AtomicUsize::new(0);

    struct MockBins(PathBuf);

    impl MockBins {
        fn new() -> Self {
            let id = MOCK_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("tuxup-harden-shell-{}-{id}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            write_mock(
                &dir.join("systemctl"),
                r#"#!/bin/sh
printf '%s\n' "$*" >> "$MOCK_LOG"
if [ "$1" = is-active ]; then unit=$3; [ "$2" = --quiet ] || unit=$2; case " $MOCK_ACTIVE " in *" $unit "*) [ "$2" = --quiet ] || echo active; exit 0;; esac; [ "$2" = --quiet ] || echo inactive; exit 3; fi
exit 0
"#,
            );
            write_mock(
                &dir.join("ss"),
                r#"#!/bin/sh
n=0
[ ! -f "$MOCK_COUNT" ] || n=$(cat "$MOCK_COUNT")
n=$((n + 1))
printf '%s\n' "$n" > "$MOCK_COUNT"
if [ "$n" -ge "$MOCK_LISTEN_AFTER" ]; then echo LISTEN; fi
exit 0
"#,
            );
            write_mock(
                &dir.join("sleep"),
                r##"#!/bin/sh
exit 0
"##,
            );
            Self(dir)
        }

        fn run(&self, script: &str, active: &str, listen_after: u32) -> Output {
            let log = self.0.join("systemctl.log");
            let count = self.0.join("ss.count");
            let _ = fs::remove_file(&log);
            let _ = fs::remove_file(&count);
            Command::new("sh")
                .args(["-c", script, "_", "2222"])
                .env("PATH", format!("{}:/usr/bin:/bin", self.0.display()))
                .env("MOCK_ACTIVE", active)
                .env("MOCK_LOG", log)
                .env("MOCK_COUNT", count)
                .env("MOCK_LISTEN_AFTER", listen_after.to_string())
                .output()
                .unwrap()
        }

        fn log(&self) -> String {
            fs::read_to_string(self.0.join("systemctl.log")).unwrap_or_default()
        }
    }

    impl Drop for MockBins {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_mock(path: &std::path::Path, content: &str) {
        fs::write(path, content).unwrap();
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).unwrap();
    }

    fn action_text(action: &Action) -> (&str, &str) {
        match action {
            Action::Command { program, args, .. } => {
                let text = args
                    .iter()
                    .position(|arg| arg == "-c")
                    .and_then(|index| args.get(index + 1))
                    .map(String::as_str)
                    .or_else(|| args.first().map(String::as_str))
                    .unwrap_or("");
                (program, text)
            }
            other => panic!("expected command action, got {other:?}"),
        }
    }

    fn command_text(step: &Step) -> (&str, &str) {
        action_text(&step.action)
    }

    #[test]
    fn sshd_preflight_and_verification_are_socket_compatible() {
        let plan = build_harden_plan(
            &HardenConfig::new(2222, "/root/.ssh/authorized_keys"),
            SupportedOs::DebianBookworm,
        )
        .unwrap();
        let preflight = plan
            .steps
            .iter()
            .find(|step| step.id == "harden-sshd-preflight")
            .unwrap();
        let (_, preflight_text) = command_text(preflight);
        assert!(preflight_text.contains("install -d -m 0755 -o root -g root /run/sshd"));
        assert!(preflight_text.contains("$(command -v sshd || echo /usr/sbin/sshd) -t"));

        let verify = plan
            .steps
            .iter()
            .find(|step| step.id == "harden-verify-sshd-active")
            .unwrap();
        let (_, verify_text) = command_text(verify);
        assert!(verify_text.contains("ss -Htln"));
        assert!(verify_text.contains("grep -q ."));
        assert!(verify_text.contains("ssh.socket"));
        assert!(!verify_text.contains("-Htanl"));
        assert!(!verify_text.contains("grep -q LISTEN"));
    }

    #[test]
    fn sshd_reload_supports_service_and_socket_for_forward_and_rollback() {
        let plan = build_harden_plan(
            &HardenConfig::new(2222, "/root/.ssh/authorized_keys"),
            SupportedOs::UbuntuNoble,
        )
        .unwrap();
        let reload = plan
            .steps
            .iter()
            .find(|step| step.id == "harden-reload-sshd")
            .unwrap();
        let (_, forward) = command_text(reload);
        assert!(forward.contains("systemctl reload ssh"));
        assert!(forward.contains("systemctl restart ssh.socket"));
        let rollback_step = plan
            .steps
            .iter()
            .find(|step| step.id == "harden-backup-ssh-dropin")
            .unwrap();
        let (_, rollback) = action_text(rollback_step.rollback.as_ref().unwrap());
        assert!(rollback.contains("systemctl reload ssh"));
        assert!(rollback.contains("systemctl restart ssh.socket"));
    }

    #[test]
    fn ufw_install_precedes_backup_and_apt_steps_are_noninteractive() {
        let plan = build_harden_plan(
            &HardenConfig::new(2222, "/root/.ssh/authorized_keys"),
            SupportedOs::DebianBookworm,
        )
        .unwrap();
        let install_index = plan
            .steps
            .iter()
            .position(|step| step.id == "harden-install-ufw")
            .unwrap();
        let backup_index = plan
            .steps
            .iter()
            .position(|step| step.id == "harden-backup-ufw")
            .unwrap();
        assert!(install_index < backup_index);

        let install = &plan.steps[install_index];
        let (_, install_text) = command_text(install);
        assert!(install_text.contains("DEBIAN_FRONTEND=noninteractive apt-get update -qq"));
        assert!(install_text.contains("DEBIAN_FRONTEND=noninteractive apt-get install -y ufw"));
        assert!(matches!(
            &install.idempotency,
            IdempotencyCheck::CommandSucceeds { program, args }
                if program == "sh" && args.iter().any(|arg| arg == "command -v ufw >/dev/null 2>&1")
        ));

        let backup = &plan.steps[backup_index];
        let rollback = backup.rollback.as_ref().unwrap();
        let (_, rollback_text) = action_text(rollback);
        assert!(rollback_text.contains("if [ ! -f \"$bak\" ]; then exit 0; fi"));
        for id in ["harden-fail2ban", "harden-unattended-upgrades"] {
            let step = plan.steps.iter().find(|step| step.id == id).unwrap();
            let (_, text) = command_text(step);
            assert!(text.contains("DEBIAN_FRONTEND=noninteractive"), "{id}");
            assert!(text.contains("apt-get update -qq"), "{id}");
        }
    }

    #[test]
    fn harden_verify_retry_and_ssh_unit_precedence_structure() {
        let plan = build_harden_plan(
            &HardenConfig::new(2222, "/tmp/authorized_keys"),
            SupportedOs::DebianBookworm,
        )
        .unwrap();
        let reload = plan
            .steps
            .iter()
            .find(|step| step.id == "harden-reload-sshd")
            .unwrap();
        let verify = plan
            .steps
            .iter()
            .find(|step| step.id == "harden-verify-sshd-active")
            .unwrap();
        assert!(reload.retry.is_none());
        assert!(verify.retry.is_none());
        assert_eq!(verify.idempotency, IdempotencyCheck::Always);
        assert!(verify.read_only);
        let (_, reload_text) = command_text(reload);
        let (_, verify_text) = command_text(verify);
        for text in [reload_text, verify_text] {
            assert!(text.find("ssh;").unwrap() < text.find("sshd;").unwrap());
            assert!(text.find("sshd;").unwrap() < text.find("ssh.socket;").unwrap());
        }
        let backup = plan
            .steps
            .iter()
            .find(|step| step.id == "harden-backup-ssh-dropin")
            .unwrap();
        let (_, rollback_text) = action_text(backup.rollback.as_ref().unwrap());
        assert!(rollback_text.find("ssh;").unwrap() < rollback_text.find("sshd;").unwrap());
        assert!(rollback_text.find("sshd;").unwrap() < rollback_text.find("ssh.socket;").unwrap());
        assert!(verify_text.contains("-le 5"));
        assert!(verify_text.contains("sleep 1"));
        assert!(verify_text.contains("ss -Htln"));
        assert!(verify_text.contains("listening=%s port=%s"));
        assert!(verify_text.contains(">&2"));
        let verify_i = plan
            .steps
            .iter()
            .position(|step| step.id == "harden-verify-sshd-active")
            .unwrap();
        let ufw_i = plan
            .steps
            .iter()
            .position(|step| step.id == "harden-install-ufw")
            .unwrap();
        assert!(verify_i < ufw_i);
    }

    #[test]
    fn harden_verify_shell_unit_cases_and_bounded_retry() {
        let plan = build_harden_plan(
            &HardenConfig::new(2222, "/tmp/authorized_keys"),
            SupportedOs::DebianBookworm,
        )
        .unwrap();
        let verify = plan
            .steps
            .iter()
            .find(|step| step.id == "harden-verify-sshd-active")
            .unwrap();
        let (_, script) = command_text(verify);
        for unit in ["ssh", "sshd", "ssh.socket"] {
            assert!(
                MockBins::new().run(script, unit, 1).status.success(),
                "{unit}"
            );
        }
        let transient = MockBins::new();
        assert!(transient.run(script, "ssh", 2).status.success());
        assert_eq!(
            fs::read_to_string(transient.0.join("ss.count"))
                .unwrap()
                .trim(),
            "2"
        );
        let inactive = MockBins::new();
        let output = inactive.run(script, "", 99);
        assert!(!output.status.success());
        let diagnostic = String::from_utf8(output.stderr).unwrap();
        assert!(diagnostic
            .contains("ssh=inactive sshd=inactive ssh.socket=inactive listening=0 port=2222"));
        let no_listener = MockBins::new();
        let output = no_listener.run(script, "ssh.socket", 99);
        assert!(!output.status.success());
        assert!(String::from_utf8(output.stderr)
            .unwrap()
            .contains("ssh.socket=active listening=0 port=2222"));
    }

    #[test]
    fn harden_reload_shell_selects_active_service_and_fails_closed() {
        let plan = build_harden_plan(
            &HardenConfig::new(2222, "/tmp/authorized_keys"),
            SupportedOs::DebianBookworm,
        )
        .unwrap();
        let reload = plan
            .steps
            .iter()
            .find(|step| step.id == "harden-reload-sshd")
            .unwrap();
        let (_, script) = command_text(reload);
        let ssh = MockBins::new();
        assert!(ssh.run(script, "ssh ssh.socket", 1).status.success());
        assert_eq!(ssh.log(), "is-active --quiet ssh\nreload ssh\n");
        let socket = MockBins::new();
        assert!(socket.run(script, "ssh.socket", 1).status.success());
        assert!(socket.log().ends_with("restart ssh.socket\n"));
        let inactive = MockBins::new();
        assert!(!inactive.run(script, "", 1).status.success());
    }

    #[test]
    fn harden_rejects_zero_port() {
        let cfg = HardenConfig::new(0, "/root/.ssh/authorized_keys");
        assert!(build_harden_plan(&cfg, SupportedOs::DebianBookworm).is_err());
    }

    #[test]
    fn harden_plan_aborts_when_authorized_keys_missing_or_sshd_invalid() {
        let cfg = HardenConfig::new(2222, "/root/.ssh/authorized_keys");
        let plan = build_harden_plan(&cfg, SupportedOs::UbuntuNoble).unwrap();
        let mut exec = MockExecutor::new().fail_on("harden-check-authorized-keys");
        let gate = ExecutionGate::allow(SupportedOs::UbuntuNoble);
        let report = apply(&plan, &mut exec, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::Failed);

        let mut exec2 = MockExecutor::new().fail_on("harden-sshd-preflight");
        let report2 = apply(&plan, &mut exec2, &gate).unwrap();
        assert_eq!(report2.status, ApplyStatus::RolledBack);
    }

    #[test]
    fn harden_plan_supports_ubuntu_jammy() {
        let cfg = HardenConfig::new(2222, "/root/.ssh/authorized_keys");
        let plan = build_harden_plan(&cfg, SupportedOs::UbuntuJammy).unwrap();
        let gate = ExecutionGate::allow(SupportedOs::UbuntuJammy);
        let mut exec = MockExecutor::new();
        assert_eq!(
            apply(&plan, &mut exec, &gate).unwrap().status,
            ApplyStatus::Applied
        );
    }

    #[test]
    fn harden_plan_applies_and_previews_cleanly() {
        let cfg = HardenConfig::new(2222, "/root/.ssh/authorized_keys");
        let plan = build_harden_plan(&cfg, SupportedOs::DebianBookworm).unwrap();
        let mut exec = MockExecutor::new();
        let gate = ExecutionGate::allow(SupportedOs::DebianBookworm);
        let prev = preview(&plan, &mut exec).unwrap();
        assert!(!prev.already_satisfied);
        let report = apply(&plan, &mut exec, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::Applied);
        let rb = rollback(&plan, &mut exec, &gate).unwrap();
        assert!(!rb.rolled_back.is_empty());
    }
}
