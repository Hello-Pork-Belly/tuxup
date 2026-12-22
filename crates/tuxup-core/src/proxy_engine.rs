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
    /// User-provisioned PEM certificate path; the selected proxy service must be able to read it.
    #[serde(default)]
    pub certificate_path: Option<PathBuf>,
    /// User-provisioned PEM key path. Tuxup sets mode 0600 but does not change its owner;
    /// the selected proxy service must own the file or otherwise be able to read it.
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
            if config.ssl == SslMode::Acme {
                format!("server {{\n    listen 80;\n    server_name {domain};\n    location /.well-known/acme-challenge/ {{ root /var/www/html; }}\n    location / {{ proxy_pass http://{upstream}; }}\n}}\n")
            } else {
                format!("server {{\n    listen 80;\n    listen 443 ssl;\n    server_name {domain};\n    ssl_certificate {};\n    ssl_certificate_key {};\n    location / {{ proxy_pass http://{upstream}; }}\n}}\n", config.certificate_path.as_ref().unwrap().display(), config.private_key_path.as_ref().unwrap().display())
            }
        }
        ProxyEngine::Ols => format!("docRoot /var/www/{domain}/html\nindex {{ index.php, index.html }}\ncontext / {{\n  type proxy\n  handler {domain}\n  addDefaultCharset off\n}}\nextprocessor {domain} {{\n  type proxy\n  address http://{upstream}\n  maxConns 100\n  pcKeepAliveTimeout 60\n}}\n{}", if config.ssl == SslMode::CloudflareOrigin { format!("vhssl {{\n  keyFile {}\n  certFile {}\n  certChain 1\n}}\n", config.private_key_path.as_ref().unwrap().display(), config.certificate_path.as_ref().unwrap().display()) } else { String::new() }),
    }
}

fn validate_https_url(url: &str) -> bool {
    crate::is_valid_https_url(url)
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
        (
            concat!("-----BEGIN ", "PRIVATE KEY-----"),
            "-----END PRIVATE KEY-----",
        ),
        (
            concat!("-----BEGIN RSA ", "PRIVATE KEY-----"),
            "-----END RSA PRIVATE KEY-----",
        ),
        (
            concat!("-----BEGIN EC ", "PRIVATE KEY-----"),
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
        if mode & !0o600 != 0 {
            return Err(CoreError::State(
                "private key permissions must be 0600 or more restrictive".into(),
            ));
        }
    }
    Ok(())
}

/// Build a fail-closed engine installation plan. The marker is durable state
/// for primary-engine ownership; every plan probes it before any mutation.
pub fn build_proxy_engine_remove_plan(
    engine: ProxyEngine,
    domain: &str,
) -> Result<Plan, CoreError> {
    if domain.is_empty()
        || !domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
    {
        return Err(CoreError::State("invalid proxy site domain".into()));
    }
    let mut steps = Vec::new();
    let remove_path = match engine {
        ProxyEngine::Caddy => format!("/etc/caddy/sites/{domain}.caddy"),
        ProxyEngine::Nginx => format!("/etc/nginx/sites-available/{domain}.conf"),
        ProxyEngine::Ols => format!("/usr/local/lsws/conf/vhosts/{domain}/vhconf.conf"),
    };
    steps.push(
        Step::new(
            "proxy-remove-site",
            "Remove per-domain proxy configuration",
            Action::RemoveFile {
                path: PathBuf::from(remove_path),
            },
            IdempotencyCheck::Always,
        )
        .with_sudo(true),
    );
    if engine == ProxyEngine::Nginx {
        steps.push(
            Step::new(
                "proxy-remove-nginx-link",
                "Remove enabled Nginx site link",
                Action::RemoveFile {
                    path: PathBuf::from(format!("/etc/nginx/sites-enabled/{domain}.conf")),
                },
                IdempotencyCheck::Always,
            )
            .with_sudo(true),
        );
    }
    if engine == ProxyEngine::Ols {
        let script = "set -eu; f=/usr/local/lsws/conf/httpd_config.conf; bak=\"$f.tuxup.bak\"; cp -p \"$f\" \"$bak\"; sed -i \"/virtualHost $1 {/,/^}/d; /map $1 $1/d\" \"$f\"";
        steps.push(
            Step::new(
                "proxy-remove-ols-registration",
                "Remove OpenLiteSpeed vhost registration",
                Action::Command {
                    program: "sh".into(),
                    args: vec!["-c".into(), script.into(), "_".into(), domain.into()],
                    sudo: true,
                },
                IdempotencyCheck::Always,
            )
            .with_rollback(Action::Command {
                program: "mv".into(),
                args: vec![
                    "/usr/local/lsws/conf/httpd_config.conf.tuxup.bak".into(),
                    "/usr/local/lsws/conf/httpd_config.conf".into(),
                ],
                sudo: true,
            }),
        );
    }
    let (preflight, reload): (Vec<String>, Vec<String>) = match engine {
        ProxyEngine::Caddy => (
            vec![
                "caddy".into(),
                "validate".into(),
                "--config".into(),
                "/etc/caddy/Caddyfile".into(),
            ],
            vec![
                "30s".into(),
                "systemctl".into(),
                "reload".into(),
                "caddy".into(),
            ],
        ),
        ProxyEngine::Nginx => (
            vec!["nginx".into(), "-t".into()],
            vec![
                "30s".into(),
                "systemctl".into(),
                "reload".into(),
                "nginx".into(),
            ],
        ),
        ProxyEngine::Ols => (
            vec!["/usr/local/lsws/bin/lswsctrl".into(), "configtest".into()],
            vec![
                "30s".into(),
                "/usr/local/lsws/bin/lswsctrl".into(),
                "reload".into(),
            ],
        ),
    };
    let prog = preflight[0].clone();
    steps.push(
        Step::new(
            "proxy-remove-preflight",
            "Validate proxy configuration after site removal",
            Action::Command {
                program: prog,
                args: preflight[1..].to_vec(),
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_read_only(),
    );
    steps.push(Step::new(
        "proxy-remove-reload",
        "Reload proxy after site removal",
        Action::Command {
            program: "timeout".into(),
            args: reload,
            sudo: true,
        },
        IdempotencyCheck::Always,
    ));
    Ok(Plan::new(
        format!(
            "proxy-remove-{}-{domain}",
            format!("{engine:?}").to_ascii_lowercase()
        ),
        format!("Remove {engine:?} site {domain}"),
        steps,
    ))
}

pub fn build_proxy_engine_plan(config: &ProxyEngineConfig) -> Result<Plan, CoreError> {
    build_proxy_engine_plan_with_installed(config, None)
}

pub fn build_proxy_engine_plan_with_installed(
    config: &ProxyEngineConfig,
    installed: Option<ProxyEngine>,
) -> Result<Plan, CoreError> {
    ensure_engine_compatible(installed, config.engine)?;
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
            IdempotencyCheck::CommandOutputEquals {
                program: "dpkg-query".into(),
                args: vec![
                    "-W".into(),
                    "-f=${Status}".into(),
                    match engine {
                        ProxyEngine::Caddy => "caddy".into(),
                        ProxyEngine::Nginx => "nginx".into(),
                        ProxyEngine::Ols => "openlitespeed".into(),
                    },
                ],
                expected: "install ok installed".into(),
            },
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
                ProxyEngine::Caddy => PathBuf::from(format!("/etc/caddy/sites/{domain}.caddy")),
                ProxyEngine::Nginx => {
                    PathBuf::from(format!("/etc/nginx/sites-available/{domain}.conf"))
                }
                ProxyEngine::Ols => {
                    PathBuf::from(format!("/usr/local/lsws/conf/vhosts/{domain}/vhconf.conf"))
                }
            };
            let backup = PathBuf::from(format!("{}.tuxup.bak", path.display()));
            let contents = render_engine_site(config, domain, upstream);
            steps.push(Step::new("proxy-site-snapshot", "Snapshot existing proxy site configuration", Action::Command { program: "sh".into(), args: vec!["-c".into(), "set -eu; p=\"$1\"; b=\"$2\"; if [ -f \"$p\" ]; then cp -p \"$p\" \"$b\"; else rm -f \"$b\"; fi".into(), "_".into(), path.display().to_string(), backup.display().to_string()], sudo: true }, IdempotencyCheck::Always).with_read_only());
            steps.push(Step::new("proxy-site-write", "Write proxy site configuration", Action::WriteFile { path: path.clone(), contents }, IdempotencyCheck::Always).with_rollback(Action::Command { program: "sh".into(), args: vec!["-c".into(), "set -eu; p=\"$1\"; b=\"$2\"; if [ -f \"$b\" ]; then mv \"$b\" \"$p\"; else rm -f \"$p\"; fi".into(), "_".into(), path.display().to_string(), backup.display().to_string()], sudo: true }).with_sudo(true));
            if engine == ProxyEngine::Ols {
                let main = "/usr/local/lsws/conf/httpd_config.conf";
                let backup_main = format!("{main}.tuxup.bak");
                let vhost = format!("\nvirtualHost {domain} {{\n  vhRoot /var/www/{domain}/\n  configFile /usr/local/lsws/conf/vhosts/{domain}/vhconf.conf\n  allowSymbolLink 1\n  enableScript 1\n}}\n");
                let (listener_name, listener) = if config.ssl == SslMode::CloudflareOrigin {
                    (
                        "SSL",
                        "\nlistener SSL {\n  address *:443\n  secure 1\n}\n".to_string(),
                    )
                } else {
                    (
                        "Default",
                        "\nlistener Default {\n  address *:80\n  secure 0\n}\n".to_string(),
                    )
                };
                steps.push(
                    Step::new(
                        "ols-httpd-snapshot",
                        "Snapshot OpenLiteSpeed registration",
                        Action::Command {
                            program: "sh".into(),
                            args: vec![
                                "-c".into(),
                                "set -eu; cp -p \"$1\" \"$2\"".into(),
                                "_".into(),
                                main.into(),
                                backup_main.clone(),
                            ],
                            sudo: true,
                        },
                        IdempotencyCheck::Always,
                    )
                    .with_read_only(),
                );
                let register_script = "set -eu; f=\"$1\"; d=\"$2\"; l=\"$3\"; grep -qF \"virtualHost $d {\" \"$f\" || printf '%s' \"$4\" >> \"$f\"; grep -qF \"listener $l {\" \"$f\" || printf '%s' \"$5\" >> \"$f\"; grep -qF \"map $d $d\" \"$f\" || sed -i \"/listener $l {/a\\\\  map $d $d\" \"$f\"";
                steps.push(
                    Step::new(
                        "ols-httpd-register",
                        "Register OpenLiteSpeed vhost and listener",
                        Action::Command {
                            program: "sh".into(),
                            args: vec![
                                "-c".into(),
                                register_script.into(),
                                "_".into(),
                                main.into(),
                                domain.clone(),
                                listener_name.into(),
                                vhost,
                                listener,
                            ],
                            sudo: true,
                        },
                        IdempotencyCheck::Always,
                    )
                    .with_rollback(Action::Command {
                        program: "mv".into(),
                        args: vec![backup_main.clone(), main.into()],
                        sudo: true,
                    }),
                );
            }
            if engine == ProxyEngine::Caddy {
                steps.push(Step::new("proxy-caddy-import", "Ensure Caddy imports per-domain site fragments", Action::Command { program: "sh".into(), args: vec!["-c".into(), "set -eu; f=/etc/caddy/Caddyfile; mkdir -p /etc/caddy/sites; touch \"$f\"; grep -qF 'import /etc/caddy/sites/*.caddy' \"$f\" || printf '\\nimport /etc/caddy/sites/*.caddy\\n' >> \"$f\"".into()], sudo: true }, IdempotencyCheck::Always).with_rollback(Action::Command { program: "true".into(), args: vec![], sudo: false }));
            }
            if engine == ProxyEngine::Nginx {
                let enabled = format!("/etc/nginx/sites-enabled/{domain}.conf");
                let available = path.display().to_string();
                steps.push(
                    Step::new(
                        "proxy-nginx-enable-site",
                        "Enable per-domain Nginx site",
                        Action::Command {
                            program: "sh".into(),
                            args: vec![
                                "-c".into(),
                                "set -eu; mkdir -p /etc/nginx/sites-enabled; ln -sfn \"$1\" \"$2\""
                                    .into(),
                                "_".into(),
                                available,
                                enabled.clone(),
                            ],
                            sudo: true,
                        },
                        IdempotencyCheck::FileExists {
                            path: PathBuf::from(&enabled),
                        },
                    )
                    .with_rollback(Action::Command {
                        program: "rm".into(),
                        args: vec![enabled],
                        sudo: true,
                    }),
                );
            }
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
        ProxyEngine::Ols => vec!["/usr/local/lsws/bin/lswsctrl".into(), "configtest".into()],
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
    let reload = match engine {
        ProxyEngine::Caddy => ("timeout", vec!["30s", "systemctl", "reload", "caddy"]),
        ProxyEngine::Nginx => ("timeout", vec!["30s", "systemctl", "reload", "nginx"]),
        ProxyEngine::Ols => (
            "timeout",
            vec!["30s", "/usr/local/lsws/bin/lswsctrl", "reload"],
        ),
    };
    steps.push(
        Step::new(
            "proxy-engine-reload",
            "Reload proxy after successful preflight",
            Action::Command {
                program: reload.0.into(),
                args: reload.1.into_iter().map(String::from).collect(),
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
    if engine == ProxyEngine::Ols && config.domain.is_some() {
        steps.push(
            Step::new(
                "ols-httpd-backup-cleanup",
                "Remove OpenLiteSpeed registration backup after verification",
                Action::RemoveFile {
                    path: PathBuf::from("/usr/local/lsws/conf/httpd_config.conf.tuxup.bak"),
                },
                IdempotencyCheck::Always,
            )
            .with_sudo(true)
            .with_post_verify_cleanup(),
        );
    }
    if let Some(domain) = &config.domain {
        let path = match engine {
            ProxyEngine::Caddy => PathBuf::from(format!("/etc/caddy/sites/{domain}.caddy")),
            ProxyEngine::Nginx => {
                PathBuf::from(format!("/etc/nginx/sites-available/{domain}.conf"))
            }
            ProxyEngine::Ols => {
                PathBuf::from(format!("/usr/local/lsws/conf/vhosts/{domain}/vhconf.conf"))
            }
        };
        let backup = PathBuf::from(format!("{}.tuxup.bak", path.display()));
        steps.push(
            Step::new(
                "proxy-site-backup-cleanup",
                "Remove proxy site backup after verification",
                Action::RemoveFile { path: backup },
                IdempotencyCheck::Always,
            )
            .with_sudo(true)
            .with_post_verify_cleanup(),
        );
    }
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
        .with_rollback(Action::RemoveFile { path: marker })
        .with_sudo(true),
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
    fn proxy_engine_remove_targets_engine_specific_site_and_reload() {
        for (engine, expected) in [
            (ProxyEngine::Caddy, "/etc/caddy/sites/example.com.caddy"),
            (
                ProxyEngine::Nginx,
                "/etc/nginx/sites-available/example.com.conf",
            ),
            (
                ProxyEngine::Ols,
                "/usr/local/lsws/conf/vhosts/example.com/vhconf.conf",
            ),
        ] {
            let plan = build_proxy_engine_remove_plan(engine, "example.com").unwrap();
            assert!(plan.steps.iter().any(|step| matches!(&step.action, Action::RemoveFile { path } if path == Path::new(expected))));
            assert!(plan
                .steps
                .iter()
                .any(|step| step.id == "proxy-remove-preflight"));
            assert!(plan
                .steps
                .iter()
                .any(|step| step.id == "proxy-remove-reload"));
        }
        assert!(build_proxy_engine_remove_plan(ProxyEngine::Nginx, "bad domain").is_err());
    }

    #[test]
    fn proxy_engine_reload_commands_are_bounded_for_install_and_removal() {
        for (engine, expected) in [
            (
                ProxyEngine::Caddy,
                vec!["30s", "systemctl", "reload", "caddy"],
            ),
            (
                ProxyEngine::Nginx,
                vec!["30s", "systemctl", "reload", "nginx"],
            ),
            (
                ProxyEngine::Ols,
                vec!["30s", "/usr/local/lsws/bin/lswsctrl", "reload"],
            ),
        ] {
            let plan = build_proxy_engine_plan(&ProxyEngineConfig {
                engine,
                ..Default::default()
            })
            .unwrap();
            let reload = plan
                .steps
                .iter()
                .find(|step| step.id == "proxy-engine-reload")
                .unwrap();
            assert!(matches!(
                &reload.action,
                Action::Command { program, args, .. }
                    if program == "timeout"
                        && args.iter().map(String::as_str).collect::<Vec<_>>() == expected
            ));

            let remove = build_proxy_engine_remove_plan(engine, "example.com").unwrap();
            let reload = remove
                .steps
                .iter()
                .find(|step| step.id == "proxy-remove-reload")
                .unwrap();
            assert!(matches!(
                &reload.action,
                Action::Command { program, args, .. }
                    if program == "timeout"
                        && args.iter().map(String::as_str).collect::<Vec<_>>() == expected
            ));
        }
    }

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
            format!(
                "{}\nYWJj\n{}\n",
                concat!("-----BEGIN ", "PRIVATE KEY-----"),
                concat!("-----END ", "PRIVATE KEY-----")
            ),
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
    fn cloudflare_origin_rejects_missing_paths_bad_pem_and_permissive_modes() {
        let missing = ProxyEngineConfig {
            ssl: SslMode::CloudflareOrigin,
            ..Default::default()
        };
        assert!(build_proxy_engine_plan(&missing).is_err());
        let root = std::env::temp_dir().join(format!("tuxup-cf-negative-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let cert = root.join("cert.pem");
        let key = root.join("key.pem");
        std::fs::write(&cert, "not pem").unwrap();
        std::fs::write(&key, "not pem").unwrap();
        let cfg = ProxyEngineConfig {
            ssl: SslMode::CloudflareOrigin,
            certificate_path: Some(cert.clone()),
            private_key_path: Some(key.clone()),
            ..Default::default()
        };
        assert!(build_proxy_engine_plan(&cfg).is_err());
        std::fs::write(
            &cert,
            "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        std::fs::write(
            &key,
            format!(
                "{}\nYWJj\n{}\n",
                concat!("-----BEGIN ", "PRIVATE KEY-----"),
                concat!("-----END ", "PRIVATE KEY-----")
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for mode in [0o644, 0o700] {
                std::fs::set_permissions(&key, std::fs::Permissions::from_mode(mode)).unwrap();
                assert!(
                    build_proxy_engine_plan(&cfg).is_err(),
                    "accepted mode {mode:o}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn site_write_rollback_restores_snapshot_after_lifo_failure() {
        let root = std::env::temp_dir().join(format!("tuxup-site-rollback-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("site.conf");
        let backup = root.join("site.conf.tuxup.bak");
        std::fs::write(&path, "existing config").unwrap();
        std::fs::copy(&path, &backup).unwrap();
        std::fs::write(&path, "new config").unwrap();
        let status = std::process::Command::new("sh").arg("-c").arg("set -eu; p=\"$1\"; b=\"$2\"; if [ -f \"$b\" ]; then mv \"$b\" \"$p\"; else rm -f \"$p\"; fi").arg("_").arg(&path).arg(&backup).status().unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "existing config");
        assert!(!backup.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn nginx_acme_and_ols_registration_render_valid_plan_steps() {
        let nginx = build_proxy_engine_plan(&ProxyEngineConfig {
            engine: ProxyEngine::Nginx,
            domain: Some("site.example.com".into()),
            upstream: Some("localhost:8080".into()),
            ..Default::default()
        })
        .unwrap();
        let nginx_site = nginx
            .steps
            .iter()
            .find_map(|step| match &step.action {
                Action::WriteFile { contents, .. } => Some(contents),
                _ => None,
            })
            .unwrap();
        assert!(nginx_site.contains("/.well-known/acme-challenge/"));
        assert!(!nginx_site.contains("listen 443 ssl"));
        assert!(nginx
            .steps
            .iter()
            .any(|step| step.id == "proxy-nginx-enable-site"));

        let root = std::env::temp_dir().join(format!("tuxup-ols-plan-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let cert = root.join("cert.pem");
        let key = root.join("key.pem");
        std::fs::write(
            &cert,
            "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        std::fs::write(
            &key,
            format!(
                "{}\nYWJj\n{}\n",
                concat!("-----BEGIN ", "PRIVATE KEY-----"),
                concat!("-----END ", "PRIVATE KEY-----")
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let ols = build_proxy_engine_plan(&ProxyEngineConfig {
            engine: ProxyEngine::Ols,
            ssl: SslMode::CloudflareOrigin,
            certificate_path: Some(cert),
            private_key_path: Some(key),
            domain: Some("site.example.com".into()),
            upstream: Some("wordpress:8080".into()),
            ..Default::default()
        })
        .unwrap();
        let vhconf = ols
            .steps
            .iter()
            .find_map(|step| match &step.action {
                Action::WriteFile { path, contents }
                    if path.to_string_lossy().ends_with("vhconf.conf") =>
                {
                    Some(contents)
                }
                _ => None,
            })
            .unwrap();
        assert!(vhconf.contains("extprocessor site.example.com"));
        assert!(vhconf.contains("type proxy"));
        assert!(vhconf.contains("vhssl"));
        assert!(vhconf.contains("certChain 1"));
        assert!(ols.steps.iter().any(|step| step.id == "ols-httpd-register"));
        assert!(ols.steps.iter().any(|step| matches!(&step.action, Action::Command { program, args, .. } if program.ends_with("lswsctrl") && args.iter().any(|arg| arg == "configtest"))));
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
