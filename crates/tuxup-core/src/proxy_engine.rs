use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Action, CoreError, IdempotencyCheck, Plan, Step};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyEngine {
    #[default]
    Caddy,
    Nginx,
    Ols,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SslMode {
    #[default]
    Acme,
    CloudflareOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyEngineConfig {
    #[serde(default)]
    pub engine: ProxyEngine,
    #[serde(default)]
    pub ssl: SslMode,
    #[serde(default)]
    pub certificate_path: Option<PathBuf>,
    #[serde(default)]
    pub private_key_path: Option<PathBuf>,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub upstream: Option<String>,
    #[serde(default)]
    pub guide_url: Option<String>,
}

impl Default for ProxyEngineConfig {
    fn default() -> Self {
        Self {
            engine: ProxyEngine::Caddy,
            ssl: SslMode::Acme,
            certificate_path: None,
            private_key_path: None,
            domain: None,
            email: None,
            upstream: None,
            guide_url: None,
        }
    }
}

/// Pure state-machine guard shared by engine installation and upgrade flows.
pub fn ensure_engine_compatible(
    installed: Option<ProxyEngine>,
    requested: ProxyEngine,
) -> Result<(), CoreError> {
    if let Some(current) = installed {
        if current != requested {
            return Err(CoreError::State(format!("primary proxy `{current:?}` already owns ports 80/443; uninstall or switch it before installing `{requested:?}")));
        }
    }
    Ok(())
}

fn render_engine_site(config: &ProxyEngineConfig, domain: &str, upstream: &str) -> String {
    match config.engine {
        ProxyEngine::Caddy => match config.ssl {
            SslMode::Acme => format!("{domain} {{\n    reverse_proxy {upstream}\n}}\n"),
            SslMode::CloudflareOrigin => format!("{domain} {{\n    tls {} {}\n    reverse_proxy {upstream}\n}}\n", config.certificate_path.as_ref().unwrap().display(), config.private_key_path.as_ref().unwrap().display()),
        },
        ProxyEngine::Nginx => {
            let tls = if config.ssl == SslMode::CloudflareOrigin { format!("    ssl_certificate {};\n    ssl_certificate_key {};\n", config.certificate_path.as_ref().unwrap().display(), config.private_key_path.as_ref().unwrap().display()) } else { String::new() };
            format!("server {{\n    listen 80;\n    listen 443 ssl;\n    server_name {domain};\n{tls}    location / {{ proxy_pass http://{upstream}; }}\n}}\n")
        }
        ProxyEngine::Ols => format!("virtualHost {domain} {{\n  vhRoot /var/www/{domain}/\n  configFile /usr/local/lsws/conf/vhosts/{domain}.conf\n}}\n# upstream {upstream}; SSL mode {:?}\n", config.ssl),
    }
}

fn validate_https_url(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|rest| {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        !host.is_empty() && !host.contains(' ') && !url.chars().any(char::is_control)
    })
}

fn pem_block_is_well_formed(contents: &str, begin: &str, end: &str) -> bool {
    let Some((_, rest)) = contents.split_once(begin) else {
        return false;
    };
    let Some((body, _)) = rest.split_once(end) else {
        return false;
    };
    let body = body.trim();
    !body.is_empty()
        && body.lines().all(|line| {
            line.trim()
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        })
}

pub fn validate_cloudflare_pem(cert_path: &Path, key_path: &Path) -> Result<(), CoreError> {
    let cert = std::fs::read_to_string(cert_path)
        .map_err(|e| CoreError::State(format!("read certificate: {e}")))?;
    let key = std::fs::read_to_string(key_path)
        .map_err(|e| CoreError::State(format!("read private key: {e}")))?;
    if !pem_block_is_well_formed(
        &cert,
        "-----BEGIN CERTIFICATE-----",
        "-----END CERTIFICATE-----",
    ) {
        return Err(CoreError::State("certificate must be PEM encoded".into()));
    }
    let key_is_well_formed = [
        ("-----BEGIN PRIVATE KEY-----", "-----END PRIVATE KEY-----"),
        (
            "-----BEGIN RSA PRIVATE KEY-----",
            "-----END RSA PRIVATE KEY-----",
        ),
        (
            "-----BEGIN EC PRIVATE KEY-----",
            "-----END EC PRIVATE KEY-----",
        ),
    ]
    .iter()
    .any(|(begin, end)| pem_block_is_well_formed(&key, begin, end));
    if !key_is_well_formed {
        return Err(CoreError::State("private key must be PEM encoded".into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(key_path)
            .map_err(|e| CoreError::State(format!("read private key permissions: {e}")))?
            .permissions()
            .mode()
            & 0o777;
        if mode & 0o077 != 0 {
            return Err(CoreError::State(
                "private key permissions must be 0600 or more restrictive".into(),
            ));
        }
    }
    Ok(())
}

/// Build a fail-closed engine installation plan. The marker is durable state
/// for primary-engine ownership; every plan probes it before any mutation.
pub fn build_proxy_engine_plan(config: &ProxyEngineConfig) -> Result<Plan, CoreError> {
    if let Some(url) = &config.guide_url {
        if !validate_https_url(url) {
            return Err(CoreError::State(
                "guide_url must be a valid https:// URL".into(),
            ));
        }
    }
    match config.ssl {
        SslMode::Acme if config.certificate_path.is_some() || config.private_key_path.is_some() => {
            return Err(CoreError::State(
                "certificate and key paths require cloudflare-origin SSL".into(),
            ))
        }
        SslMode::CloudflareOrigin => {
            let cert = config.certificate_path.as_deref().ok_or_else(|| {
                CoreError::State("cloudflare-origin requires a certificate path".into())
            })?;
            let key = config.private_key_path.as_deref().ok_or_else(|| {
                CoreError::State("cloudflare-origin requires a private key path".into())
            })?;
            validate_cloudflare_pem(cert, key)?;
        }
        _ => {}
    }
    let engine = config.engine;
    let marker = PathBuf::from("/var/lib/tuxup/proxy-engine");
    let install_cmd = match engine {
        ProxyEngine::Caddy => "apt-get update && apt-get install -y caddy",
        ProxyEngine::Nginx => "apt-get update && apt-get install -y nginx",
        ProxyEngine::Ols => "apt-get update && apt-get install -y openlitespeed",
    };
    let current = format!("{engine:?}").to_ascii_lowercase();
    let service_guard = match engine {
        ProxyEngine::Caddy => "nginx openlitespeed lsws",
        ProxyEngine::Nginx => "caddy openlitespeed lsws",
        ProxyEngine::Ols => "caddy nginx",
    };
    let check = Step::new("proxy-engine-mutual-exclusion", "Ensure no other primary proxy owns ports 80/443", Action::Command { program: "sh".into(), args: vec!["-c".into(), format!("set -eu; f='{}'; if [ -f \"$f\" ] && [ \"$(cat \"$f\")\" != '{}' ]; then echo 'another primary proxy owns ports 80/443; uninstall or switch it first' >&2; exit 1; fi; for s in {}; do if systemctl is-active --quiet \"$s\"; then echo 'another primary proxy owns ports 80/443; uninstall or switch it first' >&2; exit 1; fi; done", marker.display(), current, service_guard)], sudo: true }, IdempotencyCheck::Always).with_read_only();
    let mut steps = vec![check];
    steps.push(
        Step::new(
            "proxy-engine-install",
            format!("Install {engine:?}"),
            Action::Command {
                program: "sh".into(),
                args: vec!["-c".into(), install_cmd.into()],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::Command {
            program: "sh".into(),
            args: vec![
                "-c".into(),
                match engine {
                    ProxyEngine::Caddy => "apt-get remove -y caddy",
                    ProxyEngine::Nginx => "apt-get remove -y nginx",
                    ProxyEngine::Ols => "apt-get remove -y openlitespeed",
                }
                .into(),
            ],
            sudo: true,
        }),
    );
    if config.ssl == SslMode::CloudflareOrigin {
        let key = config
            .private_key_path
            .as_ref()
            .expect("validated key path");
        steps.push(
            Step::new(
                "proxy-private-key-mode",
                "Enforce private key mode 0600",
                Action::Command {
                    program: "chmod".into(),
                    args: vec!["0600".into(), key.display().to_string()],
                    sudo: true,
                },
                IdempotencyCheck::Always,
            )
            .with_rollback(Action::Command {
                program: "true".into(),
                args: vec![],
                sudo: false,
            }),
        );
    }
    if engine != ProxyEngine::Caddy || config.ssl == SslMode::CloudflareOrigin {
        if let (Some(domain), Some(upstream)) = (&config.domain, &config.upstream) {
            if domain.is_empty()
                || !domain
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
                || !upstream
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '[' | ']'))
            {
                return Err(CoreError::State(
                    "invalid proxy site domain or upstream".into(),
                ));
            }
            let path = match engine {
                ProxyEngine::Caddy => PathBuf::from("/etc/caddy/sites/tuxup.caddy"),
                ProxyEngine::Nginx => PathBuf::from("/etc/nginx/conf.d/tuxup.conf"),
                ProxyEngine::Ols => PathBuf::from("/usr/local/lsws/conf/vhosts/tuxup.conf"),
            };
            let backup = PathBuf::from(format!("{}.tuxup.bak", path.display()));
            for path in config
                .certificate_path
                .iter()
                .chain(config.private_key_path.iter())
            {
                if !path
                    .to_string_lossy()
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
                {
                    return Err(CoreError::State(
                        "certificate paths contain unsupported characters".into(),
                    ));
                }
            }
            let contents = render_engine_site(config, domain, upstream);
            steps.push(Step::new("proxy-site-snapshot", "Snapshot existing proxy site configuration", Action::Command { program: "sh".into(), args: vec!["-c".into(), "set -eu; p=\"$1\"; b=\"$2\"; if [ -f \"$p\" ]; then cp -p \"$p\" \"$b\"; else rm -f \"$b\"; fi".into(), "_".into(), path.display().to_string(), backup.display().to_string()], sudo: true }, IdempotencyCheck::Always).with_rollback(Action::Command { program: "sh".into(), args: vec!["-c".into(), "set -eu; p=\"$1\"; b=\"$2\"; if [ -f \"$b\" ]; then mv \"$b\" \"$p\"; else rm -f \"$p\"; fi".into(), "_".into(), path.display().to_string(), backup.display().to_string()], sudo: true }));
            steps.push(Step::new("proxy-site-write", "Write proxy site configuration", Action::WriteFile { path: path.clone(), contents }, IdempotencyCheck::Always).with_rollback(Action::Command { program: "sh".into(), args: vec!["-c".into(), "set -eu; p=\"$1\"; b=\"$2\"; if [ -f \"$b\" ]; then mv \"$b\" \"$p\"; else rm -f \"$p\"; fi".into(), "_".into(), path.display().to_string(), backup.display().to_string()], sudo: true }).with_sudo(true));
        }
    }
    let preflight: Vec<String> = match engine {
        ProxyEngine::Caddy => vec![
            "caddy".into(),
            "validate".into(),
            "--config".into(),
            "/etc/caddy/Caddyfile".into(),
        ],
        ProxyEngine::Nginx => vec!["nginx".into(), "-t".into()],
        ProxyEngine::Ols => vec!["/usr/local/lsws/bin/openlitespeed".into(), "-t".into()],
    };
    steps.push(
        Step::new(
            "proxy-engine-preflight",
            "Validate proxy configuration before enabling",
            Action::Command {
                program: preflight[0].clone(),
                args: preflight[1..].to_vec(),
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_read_only(),
    );
    let marker_write = format!(
        "install -d {}; printf '%s\n' '{}' > '{}.tmp'; mv '{}.tmp' '{}'",
        marker.parent().unwrap().display(),
        format!("{engine:?}").to_ascii_lowercase(),
        marker.display(),
        marker.display(),
        marker.display()
    );
    steps.push(
        Step::new(
            "proxy-engine-record",
            "Record primary proxy ownership",
            Action::Command {
                program: "sh".into(),
                args: vec!["-c".into(), marker_write],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::RemoveFile { path: marker }),
    );
    Ok(Plan::new(
        format!(
            "proxy-engine-{}",
            format!("{engine:?}").to_ascii_lowercase()
        ),
        format!("Install {engine:?} proxy"),
        steps,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        executor::MockExecutor,
        os::{ExecutionGate, SupportedOs},
        transaction::{apply, ApplyStatus},
    };

    #[test]
    fn primary_proxy_engines_are_mutually_exclusive() {
        assert!(ensure_engine_compatible(Some(ProxyEngine::Caddy), ProxyEngine::Nginx).is_err());
        assert!(ensure_engine_compatible(Some(ProxyEngine::Nginx), ProxyEngine::Ols).is_err());
        assert!(ensure_engine_compatible(Some(ProxyEngine::Ols), ProxyEngine::Ols).is_ok());
    }

    #[test]
    fn plan_fails_closed_at_mutual_exclusion_guard() {
        let plan = build_proxy_engine_plan(&ProxyEngineConfig {
            engine: ProxyEngine::Nginx,
            ..Default::default()
        })
        .unwrap();
        let mut exec = MockExecutor::new().fail_on("proxy-engine-mutual-exclusion");
        let report = apply(
            &plan,
            &mut exec,
            &ExecutionGate::allow(SupportedOs::DebianBookworm),
        )
        .unwrap();
        assert_eq!(report.status, ApplyStatus::Failed);
        assert!(!exec.executed.iter().any(|id| id == "proxy-engine-install"));
    }

    #[test]
    fn cloudflare_origin_rejects_missing_or_non_pem_material() {
        let root = std::env::temp_dir().join(format!("tuxup-cf-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        let cert = root.join("origin.pem");
        let key = root.join("origin-key.pem");
        std::fs::write(
            &cert,
            "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        std::fs::write(
            &key,
            "-----BEGIN PRIVATE KEY-----\nYWJj\n-----END PRIVATE KEY-----\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let result = build_proxy_engine_plan(&ProxyEngineConfig {
            engine: ProxyEngine::Nginx,
            ssl: SslMode::CloudflareOrigin,
            certificate_path: Some(cert),
            private_key_path: Some(key.clone()),
            domain: Some("site.example.com".into()),
            upstream: Some("localhost:8080".into()),
            ..Default::default()
        })
        .unwrap();
        assert!(result
            .steps
            .iter()
            .any(|step| step.id == "proxy-private-key-mode"));
        assert!(result
            .steps
            .iter()
            .any(|step| step.id == "proxy-site-snapshot"));
        let file = result
            .steps
            .iter()
            .find_map(|step| match &step.action {
                crate::Action::WriteFile { contents, .. } => Some(contents),
                _ => None,
            })
            .unwrap();
        assert!(file.contains("ssl_certificate"));
        assert!(file.contains("ssl_certificate_key"));
        let mut executor = MockExecutor::new().fail_on("proxy-engine-preflight");
        let report = apply(
            &result,
            &mut executor,
            &ExecutionGate::allow(SupportedOs::DebianBookworm),
        )
        .unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert!(executor
            .rolled_back
            .iter()
            .any(|id| id == "proxy-site-write"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_non_https_engine_guide_urls() {
        let config = ProxyEngineConfig {
            guide_url: Some("http://example.invalid".into()),
            ..Default::default()
        };
        assert!(build_proxy_engine_plan(&config).is_err());
    }

    #[test]
    fn nginx_and_ols_plans_preflight_and_rollback() {
        for engine in [ProxyEngine::Nginx, ProxyEngine::Ols] {
            let plan = build_proxy_engine_plan(&ProxyEngineConfig {
                engine,
                ..Default::default()
            })
            .unwrap();
            assert!(plan.steps.iter().any(|s| s.id == "proxy-engine-preflight"));
            let mut exec = MockExecutor::new().fail_on("proxy-engine-preflight");
            let report = apply(
                &plan,
                &mut exec,
                &ExecutionGate::allow(SupportedOs::DebianBookworm),
            )
            .unwrap();
            assert_eq!(report.status, ApplyStatus::RolledBack);
        }
    }
}
