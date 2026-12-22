use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::action::{Action, IdempotencyCheck, Step, VerifyRetry};
use crate::error::CoreError;
use crate::plan::Plan;

/// Declarative Caddy reverse proxy site with automatic Let's Encrypt HTTPS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxySiteConfig {
    pub domain: String,
    pub email: String,
    pub upstream: String,
    #[serde(default)]
    pub guide_url: Option<String>,
}

fn has_unsafe_caddy_chars(s: &str) -> bool {
    s.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '{' | '}' | '"' | '\'' | ';' | '$' | '\\' | '`' | ' ' | '\t'
            )
    })
}

impl ProxySiteConfig {
    pub fn validate(&self) -> Result<(), CoreError> {
        let d = self.domain.trim();
        if d.is_empty()
            || !d.contains('.')
            || d.contains("..")
            || !d
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        {
            return Err(CoreError::State(format!("invalid domain: {d}")));
        }
        let e = self.email.trim();
        if e.is_empty() || !e.contains('@') || has_unsafe_caddy_chars(e) {
            return Err(CoreError::State(format!("invalid email: {e}")));
        }
        if let Some(url) = &self.guide_url {
            if !crate::is_valid_https_url(url) {
                return Err(CoreError::State(
                    "guide_url must be a valid https:// URL".to_string(),
                ));
            }
        }
        let u = self.upstream.trim();
        if u.is_empty() || has_unsafe_caddy_chars(u) {
            return Err(CoreError::State(format!("invalid upstream: {u}")));
        }
        Ok(())
    }

    pub fn site_path(&self) -> PathBuf {
        PathBuf::from(format!("/etc/caddy/sites/{}.caddy", self.domain.trim()))
    }

    pub fn render_caddyfile(&self) -> String {
        format!(
            "{} {{\n    tls {}\n    reverse_proxy {}\n}}\n",
            self.domain.trim(),
            self.email.trim(),
            self.upstream.trim()
        )
    }
}

/// Build an atomic Caddy reverse-proxy site registration/update plan.
///
/// Ensures `/etc/caddy/Caddyfile` imports `/etc/caddy/sites/*.caddy`, writes
/// the site fragment unconditionally (supporting updates), validates via
/// `caddy validate`, and gracefully reloads Caddy.
pub fn build_proxy_site_plan(site: &ProxySiteConfig) -> Result<Plan, CoreError> {
    site.validate()?;
    let path = site.site_path();
    let path_str = path.display().to_string();
    let backup_path_str = format!("{path_str}.bak");
    let caddyfile = site.render_caddyfile();
    let main_caddyfile = PathBuf::from("/etc/caddy/Caddyfile");
    let main_caddyfile_str = main_caddyfile.display().to_string();
    let main_caddyfile_bak = format!("{main_caddyfile_str}.tuxup.bak");

    let steps = vec![
        Step::new(
            "proxy-backup-main-caddyfile",
            "Snapshot main Caddyfile before ensuring import directive",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "set -eu; src=\"$1\"; bak=\"$2\"; if [ -f \"$src\" ]; then cp -p \"$src\" \"$bak\"; else rm -f \"$bak\"; fi".to_string(),
                    "_".to_string(),
                    main_caddyfile_str.clone(),
                    main_caddyfile_bak.clone(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                "set -eu; src=\"$1\"; bak=\"$2\"; if [ -f \"$bak\" ]; then mv \"$bak\" \"$src\"; else rm -f \"$src\"; fi; if systemctl is-active --quiet caddy; then timeout 30s systemctl reload caddy; fi".to_string(),
                "_".to_string(),
                main_caddyfile_str.clone(),
                main_caddyfile_bak.clone(),
            ],
            sudo: true,
        }),
        Step::new(
            "proxy-ensure-main-caddyfile",
            "Ensure main Caddyfile imports /etc/caddy/sites/*.caddy without overwriting existing config",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "set -eu; f=\"$1\"; mkdir -p \"$(dirname \"$f\")\"; touch \"$f\"; grep -qF 'import /etc/caddy/sites/*.caddy' \"$f\" || printf '\\nimport /etc/caddy/sites/*.caddy\\n' >> \"$f\"".to_string(),
                    "_".to_string(),
                    main_caddyfile_str.clone(),
                ],
                sudo: true,
            },
            IdempotencyCheck::CommandSucceeds {
                program: "grep".to_string(),
                args: vec![
                    "-qF".to_string(),
                    "import /etc/caddy/sites/*.caddy".to_string(),
                    main_caddyfile_str,
                ],
            },
        )
        .with_rollback(Action::Command {
            program: "true".to_string(),
            args: vec![],
            sudo: false,
        }),
        Step::new(
            format!("proxy-backup-{}", site.domain),
            format!("Snapshot existing Caddy site configuration for {}", site.domain),
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "set -eu; src=\"$1\"; bak=\"$2\"; if [ -f \"$src\" ]; then cp -p \"$src\" \"$bak\"; else rm -f \"$bak\"; fi".to_string(),
                    "_".to_string(),
                    path_str.clone(),
                    backup_path_str.clone(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                "set -eu; src=\"$1\"; bak=\"$2\"; if [ -f \"$bak\" ]; then mv \"$bak\" \"$src\"; else rm -f \"$src\"; fi".to_string(),
                "_".to_string(),
                path_str,
                backup_path_str.clone(),
            ],
            sudo: true,
        }),
        Step::new(
            format!("proxy-write-{}", site.domain),
            format!("Write Caddy site configuration for {}", site.domain),
            Action::WriteFile {
                path: path.clone(),
                contents: caddyfile,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::RemoveFile { path })
        .with_sudo(true),
        Step::new(
            format!("proxy-validate-{}", site.domain),
            "Validate Caddyfile before reloading",
            Action::Command {
                program: "caddy".to_string(),
                args: vec![
                    "validate".to_string(),
                    "--config".to_string(),
                    "/etc/caddy/Caddyfile".to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_read_only(),
        Step::new(
            format!("proxy-reload-{}", site.domain),
            "Gracefully reload Caddy service",
            Action::Command {
                program: "timeout".to_string(),
                args: vec![
                    "30s".to_string(),
                    "systemctl".to_string(),
                    "reload".to_string(),
                    "caddy".to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "true".to_string(),
            args: vec![],
            sudo: false,
        })
        .with_verify_retry(VerifyRetry::new(500, 2)),
        Step::new(
            format!("proxy-cleanup-backup-{}", site.domain),
            format!("Remove temporary Caddy backup for {} after verification", site.domain),
            Action::RemoveFile {
                path: PathBuf::from(backup_path_str),
            },
            IdempotencyCheck::Always,
        )
        .with_sudo(true)
        .with_post_verify_cleanup(),
        Step::new(
            "proxy-cleanup-main-caddyfile-backup",
            "Remove temporary main Caddyfile backup after verification",
            Action::RemoveFile {
                path: PathBuf::from(main_caddyfile_bak),
            },
            IdempotencyCheck::Always,
        )
        .with_sudo(true)
        .with_post_verify_cleanup(),
    ];

    Ok(Plan::new(
        format!("proxy-{}", site.domain),
        format!("Proxy {}", site.domain),
        steps,
    ))
}

/// Build a clean reverse-proxy site removal plan.
pub fn build_proxy_remove_plan(domain: &str) -> Result<Plan, CoreError> {
    let dummy = ProxySiteConfig {
        domain: domain.to_string(),
        email: "admin@example.invalid".to_string(),
        upstream: "localhost:8080".to_string(),
        guide_url: None,
    };
    dummy.validate()?;
    let path = dummy.site_path();
    let steps = vec![
        Step::new(
            format!("proxy-remove-{domain}"),
            format!("Remove Caddy site configuration for {domain}"),
            Action::RemoveFile { path },
            IdempotencyCheck::Always,
        )
        .with_sudo(true),
        Step::new(
            format!("proxy-reload-after-remove-{domain}"),
            "Reload Caddy after site removal",
            Action::Command {
                program: "timeout".to_string(),
                args: vec![
                    "30s".to_string(),
                    "systemctl".to_string(),
                    "reload".to_string(),
                    "caddy".to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        ),
    ];
    Ok(Plan::new(
        format!("proxy-remove-{domain}"),
        format!("Remove Proxy {domain}"),
        steps,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::MockExecutor;
    use crate::os::{ExecutionGate, SupportedOs};
    use crate::transaction::{apply, ApplyStatus};

    #[test]
    fn proxy_rejects_invalid_domain_email_or_caddy_injection() {
        let bad_domain = ProxySiteConfig {
            domain: "not a domain".to_string(),
            email: "ops@example.invalid".to_string(),
            upstream: "localhost:8080".to_string(),
            guide_url: None,
        };
        assert!(build_proxy_site_plan(&bad_domain).is_err());

        let bad_upstream = ProxySiteConfig {
            domain: "app.example.com".to_string(),
            email: "ops@example.invalid".to_string(),
            upstream: "localhost:8080\n}".to_string(),
            guide_url: None,
        };
        assert!(build_proxy_site_plan(&bad_upstream).is_err());
    }

    #[test]
    fn caddy_site_reload_and_rollback_commands_are_bounded() {
        let site = ProxySiteConfig {
            domain: "app.example.com".to_string(),
            email: "ops@invalid".to_string(),
            upstream: "localhost:8080".to_string(),
            guide_url: None,
        };
        let plan = build_proxy_site_plan(&site).unwrap();
        let reload = plan
            .steps
            .iter()
            .find(|step| step.id == "proxy-reload-app.example.com")
            .unwrap();
        assert!(matches!(
            &reload.action,
            Action::Command { program, args, .. }
                if program == "timeout"
                    && args == &["30s", "systemctl", "reload", "caddy"]
        ));

        let rollback = plan.steps[0].rollback.as_ref().unwrap();
        assert!(matches!(
            rollback,
            Action::Command { program, args, .. }
                if program == "sh"
                    && args.get(1).is_some_and(|script| script.contains("timeout 30s systemctl reload caddy"))
        ));

        let remove = build_proxy_remove_plan("app.example.com").unwrap();
        assert!(remove.steps.iter().any(|step| matches!(
            &step.action,
            Action::Command { program, args, .. }
                if step.id == "proxy-reload-after-remove-app.example.com"
                    && program == "timeout"
                    && args == &["30s", "systemctl", "reload", "caddy"]
        )));

        let mut exec = MockExecutor::new().fail_on("proxy-reload-app.example.com");
        let report = apply(
            &plan,
            &mut exec,
            &ExecutionGate::allow(SupportedOs::DebianBookworm),
        )
        .unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert!(exec
            .rolled_back
            .contains(&"proxy-write-app.example.com".to_string()));
    }

    #[test]
    fn proxy_rolls_back_site_file_when_caddy_validate_fails() {
        let site = ProxySiteConfig {
            domain: "app.example.com".to_string(),
            email: "ops@example.invalid".to_string(),
            upstream: "localhost:8080".to_string(),
            guide_url: None,
        };
        let plan = build_proxy_site_plan(&site).unwrap();
        let mut exec = MockExecutor::new().fail_on("proxy-validate-app.example.com");
        exec.mark_satisfied("proxy-ensure-main-caddyfile");
        let gate = ExecutionGate::allow(SupportedOs::DebianBookworm);
        let report = apply(&plan, &mut exec, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert!(exec
            .rolled_back
            .contains(&"proxy-write-app.example.com".to_string()));
    }
}
