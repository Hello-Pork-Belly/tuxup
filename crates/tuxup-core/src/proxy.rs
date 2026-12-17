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
    let caddyfile = site.render_caddyfile();
    let main_caddyfile = PathBuf::from("/etc/caddy/Caddyfile");

    let steps = vec![
        Step::new(
            "proxy-ensure-main-caddyfile",
            "Ensure main Caddyfile imports /etc/caddy/sites/*.caddy",
            Action::WriteFile {
                path: main_caddyfile.clone(),
                contents: "import /etc/caddy/sites/*.caddy\n".to_string(),
            },
            IdempotencyCheck::CommandSucceeds {
                program: "grep".to_string(),
                args: vec![
                    "-qF".to_string(),
                    "import /etc/caddy/sites/*.caddy".to_string(),
                    main_caddyfile.display().to_string(),
                ],
            },
        ),
        Step::new(
            format!("proxy-write-{}", site.domain),
            format!("Write Caddy site configuration for {}", site.domain),
            Action::WriteFile {
                path: path.clone(),
                contents: caddyfile,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::RemoveFile { path: path.clone() }),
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
                program: "systemctl".to_string(),
                args: vec!["reload".to_string(), "caddy".to_string()],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "systemctl".to_string(),
            args: vec!["reload".to_string(), "caddy".to_string()],
            sudo: true,
        })
        .with_verify_retry(VerifyRetry::new(500, 2)),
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
        email: "admin@example.com".to_string(),
        upstream: "localhost:8080".to_string(),
    };
    dummy.validate()?;
    let path = dummy.site_path();
    let steps = vec![
        Step::new(
            format!("proxy-remove-{domain}"),
            format!("Remove Caddy site configuration for {domain}"),
            Action::RemoveFile { path },
            IdempotencyCheck::Always,
        ),
        Step::new(
            format!("proxy-reload-after-remove-{domain}"),
            "Reload Caddy after site removal",
            Action::Command {
                program: "systemctl".to_string(),
                args: vec!["reload".to_string(), "caddy".to_string()],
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
            email: "ops@example.com".to_string(),
            upstream: "localhost:8080".to_string(),
        };
        assert!(build_proxy_site_plan(&bad_domain).is_err());

        let bad_upstream = ProxySiteConfig {
            domain: "app.example.com".to_string(),
            email: "ops@example.com".to_string(),
            upstream: "localhost:8080\n}".to_string(),
        };
        assert!(build_proxy_site_plan(&bad_upstream).is_err());
    }

    #[test]
    fn proxy_rolls_back_site_file_when_caddy_validate_fails() {
        let site = ProxySiteConfig {
            domain: "app.example.com".to_string(),
            email: "ops@example.com".to_string(),
            upstream: "localhost:8080".to_string(),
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
