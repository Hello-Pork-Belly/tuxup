use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::action::{Action, IdempotencyCheck, Step, VerifyRetry};
use crate::error::CoreError;
use crate::os::SupportedOs;
use crate::plan::Plan;

/// Configuration for Docker Engine + Compose plugin installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockerConfig {
    pub log_max_size: String,
    pub log_max_file: u8,
    pub proxy_network: String,
}

impl Default for DockerConfig {
    fn default() -> Self {
        Self {
            log_max_size: "10m".to_string(),
            log_max_file: 3,
            proxy_network: "tuxup-proxy".to_string(),
        }
    }
}

impl DockerConfig {
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.log_max_size.trim().is_empty() || self.log_max_file == 0 {
            return Err(CoreError::State(
                "invalid docker log rotation settings".to_string(),
            ));
        }
        if self.proxy_network.trim().is_empty()
            || !self
                .proxy_network
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(CoreError::State("invalid proxy_network name".to_string()));
        }
        Ok(())
    }
}

/// Build the idempotent Docker Engine installation and baseline configuration plan.
pub fn build_docker_install_plan(
    config: &DockerConfig,
    os: SupportedOs,
) -> Result<Plan, CoreError> {
    config.validate()?;
    let (distro, codename) = match os {
        SupportedOs::DebianBookworm => ("debian", "bookworm"),
        SupportedOs::UbuntuJammy => ("ubuntu", "jammy"),
        SupportedOs::UbuntuNoble => ("ubuntu", "noble"),
    };

    let daemon_json_path = PathBuf::from("/etc/docker/daemon.json");
    let daemon_json = format!(
        "{{\n  \"log-driver\": \"json-file\",\n  \"log-opts\": {{\n    \"max-size\": \"{}\",\n    \"max-file\": \"{}\"\n  }}\n}}\n",
        config.log_max_size, config.log_max_file
    );

    let repo_setup_cmd = format!(
        "apt-get update && apt-get install -y ca-certificates curl gnupg && install -m 0755 -d /etc/apt/keyrings && curl -fsSL https://download.docker.com/linux/{distro}/gpg -o /etc/apt/keyrings/docker.asc && chmod a+r /etc/apt/keyrings/docker.asc && echo \"deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/{distro} {codename} stable\" > /etc/apt/sources.list.d/docker.list && apt-get update && apt-get install -y docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin"
    );

    let steps = vec![
        Step::new(
            "docker-install-engine",
            format!(
                "Install Docker Engine and Compose plugin from official {distro} apt repository"
            ),
            Action::Command {
                program: "sh".to_string(),
                args: vec!["-c".to_string(), repo_setup_cmd],
                sudo: true,
            },
            IdempotencyCheck::CommandSucceeds {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "docker --version && docker compose version".to_string(),
                ],
            },
        )
        .with_rollback(Action::Command {
            program: "apt-get".to_string(),
            args: vec![
                "remove".to_string(),
                "-y".to_string(),
                "docker-ce".to_string(),
                "docker-compose-plugin".to_string(),
            ],
            sudo: true,
        }),
        Step::new(
            "docker-write-daemon-json",
            "Write Docker daemon log rotation defaults",
            Action::WriteFile {
                path: daemon_json_path.clone(),
                contents: daemon_json,
            },
            IdempotencyCheck::FileExists {
                path: daemon_json_path.clone(),
            },
        )
        .with_rollback(Action::RemoveFile {
            path: daemon_json_path,
        })
        .with_sudo(true),
        Step::new(
            "docker-enable-service",
            "Enable and start docker.service",
            Action::Command {
                program: "systemctl".to_string(),
                args: vec![
                    "enable".to_string(),
                    "--now".to_string(),
                    "docker".to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::CommandSucceeds {
                program: "systemctl".to_string(),
                args: vec![
                    "is-active".to_string(),
                    "--quiet".to_string(),
                    "docker".to_string(),
                ],
            },
        )
        .with_verify_retry(VerifyRetry::new(500, 3)),
        Step::new(
            "docker-create-proxy-network",
            format!(
                "Ensure shared Docker network `{}` exists",
                config.proxy_network
            ),
            Action::Command {
                program: "docker".to_string(),
                args: vec![
                    "network".to_string(),
                    "create".to_string(),
                    config.proxy_network.clone(),
                ],
                sudo: true,
            },
            IdempotencyCheck::CommandSucceeds {
                program: "docker".to_string(),
                args: vec![
                    "network".to_string(),
                    "inspect".to_string(),
                    config.proxy_network.clone(),
                ],
            },
        )
        .with_rollback(Action::Command {
            program: "docker".to_string(),
            args: vec![
                "network".to_string(),
                "rm".to_string(),
                config.proxy_network.clone(),
            ],
            sudo: true,
        }),
        Step::new(
            "docker-healthcheck",
            "Verify Docker Engine responsiveness",
            Action::Command {
                program: "docker".to_string(),
                args: vec!["info".to_string()],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_read_only(),
    ];

    Ok(Plan::new("docker-install", "Docker Engine", steps))
}

/// Build the clean Docker Engine uninstall plan with optional data purge.
pub fn build_docker_uninstall_plan(purge_data: bool) -> Plan {
    let mut steps = vec![
        Step::new(
            "docker-stop-service",
            "Stop and disable docker.service",
            Action::Command {
                program: "systemctl".to_string(),
                args: vec![
                    "disable".to_string(),
                    "--now".to_string(),
                    "docker".to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        ),
        Step::new(
            "docker-purge-packages",
            "Remove Docker Engine and Compose packages",
            Action::Command {
                program: "apt-get".to_string(),
                args: vec![
                    "purge".to_string(),
                    "-y".to_string(),
                    "docker-ce".to_string(),
                    "docker-ce-cli".to_string(),
                    "containerd.io".to_string(),
                    "docker-compose-plugin".to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        ),
    ];

    if purge_data {
        steps.push(
            Step::new(
                "docker-purge-data-dir",
                "Remove /var/lib/docker data directory",
                Action::RemoveDir {
                    path: PathBuf::from("/var/lib/docker"),
                },
                IdempotencyCheck::Always,
            )
            .with_sudo(true),
        );
    }

    Plan::new("docker-uninstall", "Docker Uninstall", steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::MockExecutor;
    use crate::os::ExecutionGate;
    use crate::transaction::{apply, preview, ApplyStatus};

    #[test]
    fn docker_install_shell_syntax_is_valid_for_debian_and_ubuntu() {
        for os in [
            SupportedOs::DebianBookworm,
            SupportedOs::UbuntuJammy,
            SupportedOs::UbuntuNoble,
        ] {
            let plan = build_docker_install_plan(&DockerConfig::default(), os).unwrap();
            let Action::Command { args, .. } = &plan.steps[0].action else {
                panic!("expected command action");
            };
            let out = std::process::Command::new("sh")
                .arg("-n")
                .arg("-c")
                .arg(&args[1])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "sh -n failed for {}: {}",
                os.id(),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    #[test]
    fn docker_install_is_idempotent_when_checks_succeed() {
        let cfg = DockerConfig::default();
        let plan = build_docker_install_plan(&cfg, SupportedOs::DebianBookworm).unwrap();
        let IdempotencyCheck::CommandSucceeds { program, args } = &plan.steps[0].idempotency else {
            panic!("expected Docker engine and Compose idempotency check");
        };
        assert_eq!(program, "sh");
        assert!(args[1].contains("docker --version && docker compose version"));
        let mut exec = MockExecutor::with_satisfied(["docker-write-daemon-json"]);
        let gate = ExecutionGate::allow(SupportedOs::DebianBookworm);
        let prev = preview(&plan, &mut exec).unwrap();
        assert!(!prev.steps.is_empty());
        let report = apply(&plan, &mut exec, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::Applied);
    }

    #[test]
    fn docker_uninstall_only_purges_data_when_requested() {
        let keep = build_docker_uninstall_plan(false);
        assert_eq!(keep.steps.len(), 2);
        let purge = build_docker_uninstall_plan(true);
        assert_eq!(purge.steps.len(), 3);
    }
}
