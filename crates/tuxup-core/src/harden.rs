use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::action::{Action, IdempotencyCheck, Step, VerifyRetry};
use crate::error::CoreError;
use crate::os::SupportedOs;
use crate::plan::Plan;

/// Declarative parameters for Debian 12 / Ubuntu 24.04 VPS hardening.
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
        if self.authorized_keys_path.as_os_str().is_empty() {
            return Err(CoreError::State(
                "authorized_keys_path must not be empty".to_string(),
            ));
        }
        Ok(())
    }
}

/// Build the anti-lockout, idempotent VPS hardening transaction plan.
pub fn build_harden_plan(config: &HardenConfig, os: SupportedOs) -> Result<Plan, CoreError> {
    config.validate()?;
    let _os_id = os.id();

    let auth_path = config.authorized_keys_path.display().to_string();
    let ssh_conf_path = PathBuf::from("/etc/ssh/sshd_config.d/99-tuxup-hardening.conf");
    let ssh_conf = format!(
        "Port {}\nPermitRootLogin prohibit-password\nPasswordAuthentication no\nPubkeyAuthentication yes\n",
        config.ssh_port
    );

    let mut steps = vec![
        Step::new(
            "harden-check-authorized-keys",
            "Verify non-empty authorized_keys before modifying sshd",
            Action::Command {
                program: "test".to_string(),
                args: vec!["-s".to_string(), auth_path],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_read_only(),
        Step::new(
            "harden-write-sshd-config",
            "Write hardened sshd drop-in configuration",
            Action::WriteFile {
                path: ssh_conf_path.clone(),
                contents: ssh_conf,
            },
            IdempotencyCheck::FileExists {
                path: ssh_conf_path.clone(),
            },
        )
        .with_rollback(Action::RemoveFile {
            path: ssh_conf_path,
        }),
        Step::new(
            "harden-sshd-preflight",
            "Validate sshd configuration with sshd -t before reload",
            Action::Command {
                program: "sshd".to_string(),
                args: vec!["-t".to_string()],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_read_only(),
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
                        "ufw default deny incoming && ufw allow {}/tcp && ufw allow 80/tcp && ufw allow 443/tcp && ufw --force enable",
                        config.ssh_port
                    ),
                ],
                sudo: true,
            },
            IdempotencyCheck::CommandOutputEquals {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "ufw status | head -n1".to_string(),
                ],
                expected: "Status: active".to_string(),
            },
        )
        .with_rollback(Action::Command {
            program: "ufw".to_string(),
            args: vec!["disable".to_string()],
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
                        "apt-get install -y fail2ban && systemctl enable --now fail2ban"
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
        steps.push(
            Step::new(
                "harden-unattended-upgrades",
                "Install and enable unattended-upgrades",
                Action::Command {
                    program: "sh".to_string(),
                    args: vec![
                        "-c".to_string(),
                        "apt-get install -y unattended-upgrades && dpkg-reconfigure -f noninteractive unattended-upgrades".to_string(),
                    ],
                    sudo: true,
                },
                IdempotencyCheck::FileExists {
                    path: PathBuf::from("/etc/apt/apt.conf.d/20auto-upgrades"),
                },
            ),
        );
    }

    steps.push(
        Step::new(
            "harden-reload-sshd",
            "Reload sshd after preflight passes",
            Action::Command {
                program: "systemctl".to_string(),
                args: vec!["reload".to_string(), "ssh".to_string()],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_verify_retry(VerifyRetry::new(500, 2)),
    );

    Ok(Plan::new("harden", "VPS Hardening", steps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::MockExecutor;
    use crate::os::ExecutionGate;
    use crate::transaction::{apply, preview, rollback, ApplyStatus};

    #[test]
    fn harden_rejects_zero_port() {
        let cfg = HardenConfig::new(0, "/root/.ssh/authorized_keys");
        assert!(build_harden_plan(&cfg, SupportedOs::DebianBookworm).is_err());
    }

    #[test]
    fn harden_plan_aborts_when_authorized_keys_missing() {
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
