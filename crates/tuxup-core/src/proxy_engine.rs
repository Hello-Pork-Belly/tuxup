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
pub enum TlsMode {
    #[default]
    #[serde(alias = "acme")]
    LetsEncrypt,
    #[serde(alias = "cloudflare-origin")]
    CloudflareOriginCert,
    HttpOnly,
}

#[allow(non_upper_case_globals)]
impl TlsMode {
    pub const Acme: Self = Self::LetsEncrypt;
    pub const CloudflareOrigin: Self = Self::CloudflareOriginCert;
}

pub type SslMode = TlsMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyProfile {
    #[default]
    Standard,
    WordPressHardened,
    MediaStreaming,
    WebSocketFriendly,
    LargeUpload,
    AdguardDoh,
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
    #[serde(default)]
    pub profile: ProxyProfile,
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
            profile: ProxyProfile::Standard,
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

pub const CLOUDFLARE_CIDRS: &[&str] = &[
    "173.245.48.0/20",
    "103.21.244.0/22",
    "103.22.200.0/22",
    "103.31.4.0/22",
    "141.101.64.0/18",
    "108.162.192.0/18",
    "190.93.240.0/20",
    "188.114.96.0/20",
    "197.234.240.0/22",
    "198.41.128.0/17",
    "162.158.0.0/15",
    "104.16.0.0/13",
    "104.24.0.0/14",
    "172.64.0.0/13",
    "131.0.72.0/22",
    "2400:cb00::/32",
    "2606:4700::/32",
    "2803:f800::/32",
    "2405:b500::/32",
    "2405:8100::/32",
    "2a06:98c0::/29",
    "2c0f:f248::/32",
];

fn profile_nginx(profile: ProxyProfile) -> String {
    match profile {
        ProxyProfile::Standard => String::new(),
        ProxyProfile::MediaStreaming => "\n    proxy_buffering off;\n    proxy_http_version 1.1;\n    proxy_set_header Upgrade $http_upgrade;\n    proxy_set_header Connection \"upgrade\";\n    proxy_read_timeout 3600s;\n    proxy_send_timeout 3600s;\n".into(),
        ProxyProfile::WebSocketFriendly => "\n    proxy_http_version 1.1;\n    proxy_set_header Host $host;\n    proxy_set_header X-Forwarded-Proto $scheme;\n    proxy_set_header X-Forwarded-Host $host;\n    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n    proxy_set_header Upgrade $http_upgrade;\n    proxy_set_header Connection \"upgrade\";\n    proxy_read_timeout 3600s;\n".into(),
        ProxyProfile::LargeUpload => "\n    client_max_body_size 20g;\n    proxy_request_buffering off;\n    proxy_buffering off;\n    proxy_read_timeout 3600s;\n    proxy_send_timeout 3600s;\n".into(),
        ProxyProfile::AdguardDoh => String::new(),
        ProxyProfile::WordPressHardened => "\n    location ~* /uploads/.*\\.php$ { return 403; }\n    location = /xmlrpc.php { return 403; }\n    location = /wp-login.php { limit_req zone=wp_login burst=5 nodelay; }\n    location ~* \\.(css|js|jpg|jpeg|png|gif|ico|webp)$ { expires 30d; }\n    location ~ \\.php$ {\n        fastcgi_pass unix:/run/php/php-fpm.sock;\n        fastcgi_cache wordpress;\n        fastcgi_cache_valid 200 60m;\n        fastcgi_cache_bypass $skip_cache;\n        fastcgi_no_cache $skip_cache;\n    }\n    set $skip_cache 0;\n    if ($request_method = POST) { set $skip_cache 1; }\n    if ($query_string != \"\") { set $skip_cache 1; }\n".into(),
    }
}

fn profile_caddy(profile: ProxyProfile) -> (String, String) {
    match profile {
        ProxyProfile::Standard => (String::new(), String::new()),
        ProxyProfile::MediaStreaming => ("\n    header {\n        +Connection {http.request.header.Connection}\n        +Upgrade {http.request.header.Upgrade}\n    }\n".into(), "\n        flush_interval -1\n        transport http {\n            versions 1.1\n            read_timeout 1h\n            write_timeout 1h\n        }\n".into()),
        ProxyProfile::WebSocketFriendly => ("\n    header {\n        +Connection {http.request.header.Connection}\n        +Upgrade {http.request.header.Upgrade}\n    }\n".into(), String::new()),
        ProxyProfile::LargeUpload => ("\n    request_body {\n        max_size 20GB\n    }\n".into(), "\n        flush_interval -1\n        transport http {\n            versions 1.1\n            read_timeout 1h\n            write_timeout 1h\n        }\n".into()),
        ProxyProfile::AdguardDoh => ("    handle /dns-query* {\n        reverse_proxy localhost:3004\n    }\n    handle {\n        reverse_proxy localhost:3003\n    }\n".into(), String::new()),
        // Caddy has no built-in request rate-limit handler; only Nginx emits the wp-login zone.
        ProxyProfile::WordPressHardened => ("\n    @uploads_php path_regexp uploads_php ^/uploads/.*\\.php$\n    respond @uploads_php 403\n    @xmlrpc path /xmlrpc.php\n    respond @xmlrpc 403\n    @static path *.css *.js *.jpg *.jpeg *.png *.gif *.ico *.webp\n    header @static Cache-Control \"public, max-age=2592000\"\n".into(), String::new()),
    }
}

fn cloudflare_nginx() -> String {
    let mut out =
        String::from("\n    real_ip_header CF-Connecting-IP;\n    real_ip_recursive on;\n");
    for cidr in CLOUDFLARE_CIDRS {
        out.push_str(&format!("    set_real_ip_from {cidr};\n"));
    }
    out
}

fn cloudflare_caddy() -> String {
    let trusted = CLOUDFLARE_CIDRS.join(" ");
    format!(
        "\n        trusted_proxies static {trusted}\n        header_up X-Real-IP {{client_ip}}\n        header_up CF-Connecting-IP {{http.request.header.CF-Connecting-IP}}\n"
    )
}

fn render_engine_site(config: &ProxyEngineConfig, domain: &str, upstream: &str) -> String {
    let cf = config.ssl == SslMode::CloudflareOrigin;
    match config.engine {
        ProxyEngine::Caddy => {
            let tls = if cf { format!("    tls {} {}\n", config.certificate_path.as_ref().unwrap().display(), config.private_key_path.as_ref().unwrap().display()) } else { String::new() };
            let (site_profile, reverse_profile) = profile_caddy(config.profile);
            let real_ip = if cf { cloudflare_caddy() } else { String::new() };
            let site_address = if config.ssl == SslMode::HttpOnly { format!("http://{domain}") } else { domain.to_string() };
            if config.profile == ProxyProfile::AdguardDoh {
                format!("{site_address} {{\n{tls}{real_ip}{site_profile}}}\n")
            } else {
                format!("{site_address} {{\n{tls}{site_profile}    reverse_proxy {upstream} {{{real_ip}{reverse_profile}    }}\n}}\n")
            }
        }
        ProxyEngine::Nginx => {
            let tls = if cf { format!("    listen 443 ssl;\n    ssl_certificate {};\n    ssl_certificate_key {};\n", config.certificate_path.as_ref().unwrap().display(), config.private_key_path.as_ref().unwrap().display()) } else { String::new() };
            let real_ip = if cf { cloudflare_nginx() } else { String::new() };
            let acme = if !cf { "    location /.well-known/acme-challenge/ { root /var/www/html; }\n" } else { "" };
            let profile = profile_nginx(config.profile);
            let limit_zone = if config.profile == ProxyProfile::WordPressHardened { "limit_req_zone $binary_remote_addr zone=wp_login:10m rate=5r/m;\nfastcgi_cache_path /var/cache/nginx/wordpress levels=1:2 keys_zone=wordpress:10m inactive=60m;\n" } else { "" };
            let proxy_bits = if matches!(config.profile, ProxyProfile::MediaStreaming | ProxyProfile::WebSocketFriendly | ProxyProfile::LargeUpload) { profile.clone() } else { String::new() };
            let wp_bits = if config.profile == ProxyProfile::WordPressHardened { profile } else { String::new() };
            if config.profile == ProxyProfile::AdguardDoh {
                format!("{limit_zone}server {{\n    listen 80;\n{tls}    server_name {domain};\n{acme}{real_ip}    location = /dns-query {{ proxy_pass http://localhost:3004; }}\n    location / {{ proxy_pass http://localhost:3003; }}\n}}\n")
            } else {
                format!("{limit_zone}server {{\n    listen 80;\n{tls}    server_name {domain};\n{acme}{real_ip}    location / {{\n        proxy_pass http://{upstream};{proxy_bits}    }}\n{wp_bits}}}\n")
            }
        }
        ProxyEngine::Ols => format!("docRoot /var/www/{domain}/html\nindex {{ index.php, index.html }}\ncontext / {{\n  type proxy\n  handler {domain}\n  addDefaultCharset off\n}}\nextprocessor {domain} {{\n  type proxy\n  address http://{upstream}\n  maxConns 100\n  pcKeepAliveTimeout 60\n}}\n{}", if cf { format!("vhssl {{\n  keyFile {}\n  certFile {}\n  certChain 1\n}}\n", config.private_key_path.as_ref().unwrap().display(), config.certificate_path.as_ref().unwrap().display()) } else { String::new() }),
    }
}

fn validate_https_url(url: &str) -> bool {
    crate::is_valid_https_url(url)
}

fn pem_block_is_well_formed(contents: &str, begin: &str, end: &str) -> bool {
    if contents
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r'))
    {
        return false;
    }
    let input = contents.trim();
    let Some(rest) = input.strip_prefix(begin) else {
        return false;
    };
    let Some(body) = rest.strip_suffix(end) else {
        return false;
    };
    let body = body.trim();
    if body.is_empty() || body.contains("-----BEGIN") || body.contains("-----END") {
        return false;
    }
    let compact: String = body.chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
    if compact.is_empty() || compact.len() % 4 != 0 || !compact.is_ascii() {
        return false;
    }
    let bytes = compact.as_bytes();
    let padding = bytes.iter().rev().take_while(|b| **b == b'=').count();
    if padding > 2
        || bytes[..bytes.len() - padding]
            .iter()
            .any(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'+' | b'/'))
    {
        return false;
    }
    let value = |b: u8| -> u8 {
        match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => 0,
        }
    };
    if (padding == 2 && value(bytes[bytes.len() - 3]) & 0x0f != 0)
        || (padding == 1 && value(bytes[bytes.len() - 2]) & 0x03 != 0)
    {
        return false;
    }
    !bytes[bytes.len() - padding..].iter().any(|b| *b != b'=')
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PemValidationError {
    Certificate,
    PrivateKey,
    Swapped,
    Io(String),
    Permissions,
}

impl PemValidationError {
    pub fn i18n_key(&self) -> &'static str {
        match self {
            Self::Certificate => "proxy.tls.cert_error",
            Self::PrivateKey => "proxy.tls.key_error",
            Self::Swapped => "proxy.tls.swapped_error",
            Self::Io(_) => "proxy.tls.read_error",
            Self::Permissions => "proxy.tls.permissions_error",
        }
    }
}

pub fn validate_cloudflare_pem_typed(
    cert_path: &Path,
    key_path: &Path,
) -> Result<(), PemValidationError> {
    let cert = std::fs::read_to_string(cert_path)
        .map_err(|e| PemValidationError::Io(format!("certificate: {e}")))?;
    let key = std::fs::read_to_string(key_path)
        .map_err(|e| PemValidationError::Io(format!("private key: {e}")))?;
    let cert_begin = "-----BEGIN CERTIFICATE-----";
    let cert_end = "-----END CERTIFICATE-----";
    let key_markers = [
        ("-----BEGIN PRIVATE KEY-----", "-----END PRIVATE KEY-----"),
        (
            "-----BEGIN RSA PRIVATE KEY-----",
            "-----END RSA PRIVATE KEY-----",
        ),
        (
            "-----BEGIN EC PRIVATE KEY-----",
            "-----END EC PRIVATE KEY-----",
        ),
    ];
    let cert_ok = pem_block_is_well_formed(&cert, cert_begin, cert_end);
    let key_ok = key_markers
        .iter()
        .any(|(begin, end)| pem_block_is_well_formed(&key, begin, end));
    if !cert_ok
        && (cert.contains("PRIVATE KEY") || cert.contains("BEGIN RSA") || cert.contains("BEGIN EC"))
    {
        return Err(PemValidationError::Swapped);
    }
    if !key_ok && key.contains("BEGIN CERTIFICATE") {
        return Err(PemValidationError::Swapped);
    }
    if !cert_ok {
        return Err(PemValidationError::Certificate);
    }
    if !key_ok {
        return Err(PemValidationError::PrivateKey);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(key_path)
            .map_err(|e| PemValidationError::Io(format!("private key permissions: {e}")))?
            .permissions()
            .mode()
            & 0o777;
        if mode & !0o600 != 0 {
            return Err(PemValidationError::Permissions);
        }
    }
    Ok(())
}

pub fn validate_cloudflare_pem(cert_path: &Path, key_path: &Path) -> Result<(), CoreError> {
    validate_cloudflare_pem_typed(cert_path, key_path).map_err(|error| {
        let key = error.i18n_key();
        CoreError::State(match error {
            PemValidationError::Io(detail) => format!("{key}: {detail}"),
            _ => key.into(),
        })
    })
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
    if config.ssl == SslMode::CloudflareOriginCert {
        let cert = config
            .certificate_path
            .as_ref()
            .expect("validated certificate path");
        steps.push(
            Step::new(
                "proxy-certificate-mode",
                "Set certificate mode 0644 and root ownership",
                Action::Command {
                    program: "sh".into(),
                    args: vec![
                        "-c".into(),
                        "chown root:root \"$1\" && chmod 0644 \"$1\"".into(),
                        "_".into(),
                        cert.display().to_string(),
                    ],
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
        let key = config
            .private_key_path
            .as_ref()
            .expect("validated key path");
        steps.push(
            Step::new(
                "proxy-private-key-mode",
                "Enforce private key mode 0600",
                Action::Command {
                    program: "sh".into(),
                    args: vec![
                        "-c".into(),
                        "chown root:root \"$1\" && chmod 0600 \"$1\"".into(),
                        "_".into(),
                        key.display().to_string(),
                    ],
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
    if engine != ProxyEngine::Caddy
        || config.ssl != SslMode::LetsEncrypt
        || config.profile != ProxyProfile::Standard
        || (config.domain.is_some() && config.upstream.is_some())
    {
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
    fn tls_and_profile_defaults_are_backward_compatible() {
        assert_eq!(ProxyEngineConfig::default().ssl, TlsMode::LetsEncrypt);
        assert_eq!(ProxyEngineConfig::default().profile, ProxyProfile::Standard);
        let legacy: ProxyEngineConfig =
            serde_json::from_str(r#"{"engine":"caddy","ssl":"acme"}"#).unwrap();
        assert_eq!(legacy.ssl, TlsMode::LetsEncrypt);
        assert_eq!(legacy.profile, ProxyProfile::Standard);
    }

    #[test]
    fn websocket_profile_preserves_upgrade_headers_for_nginx_and_caddy() {
        let nginx = profile_nginx(ProxyProfile::WebSocketFriendly);
        assert!(nginx.contains("proxy_set_header Upgrade $http_upgrade"));
        assert!(nginx.contains("X-Forwarded-Proto $scheme"));
        assert!(nginx.contains("X-Forwarded-Host $host"));
        assert!(nginx.contains("proxy_read_timeout 3600s"));
        let (site, _) = profile_caddy(ProxyProfile::WebSocketFriendly);
        assert!(site.contains("+Upgrade {http.request.header.Upgrade}"));
    }

    #[test]
    fn proxy_tls_and_profiles_render_required_directives() {
        let base = ProxyEngineConfig {
            engine: ProxyEngine::Nginx,
            domain: Some("site.example.invalid".into()),
            upstream: Some("localhost:8080".into()),
            ..Default::default()
        };
        let standard = render_engine_site(&base, "site.example.invalid", "localhost:8080");
        assert!(standard.contains("listen 80"));
        assert!(!standard.contains("ssl_certificate"));
        assert!(!standard.contains("CF-Connecting-IP"));
        let cf = render_engine_site(
            &ProxyEngineConfig {
                ssl: SslMode::CloudflareOriginCert,
                certificate_path: Some("/etc/example/cert.pem".into()),
                private_key_path: Some("/etc/example/key.pem".into()),
                ..base.clone()
            },
            "site.example.invalid",
            "localhost:8080",
        );
        assert!(cf.contains("ssl_certificate"));
        assert!(cf.contains("real_ip_header CF-Connecting-IP"));
        for cidr in CLOUDFLARE_CIDRS {
            assert!(cf.contains(cidr));
        }
        let http = render_engine_site(
            &ProxyEngineConfig {
                ssl: SslMode::HttpOnly,
                ..base.clone()
            },
            "site.example.invalid",
            "localhost:8080",
        );
        assert!(!http.contains("ssl_certificate"));
        assert!(!http.contains("listen 443"));
        let caddy_cf = render_engine_site(
            &ProxyEngineConfig {
                engine: ProxyEngine::Caddy,
                ssl: SslMode::CloudflareOriginCert,
                certificate_path: Some("/etc/example/cert.pem".into()),
                private_key_path: Some("/etc/example/key.pem".into()),
                ..Default::default()
            },
            "site.example.invalid",
            "localhost:8080",
        );
        assert!(caddy_cf.contains("CF-Connecting-IP"));
        assert!(caddy_cf.contains("trusted_proxies static"));
        for cidr in CLOUDFLARE_CIDRS {
            assert!(caddy_cf.contains(cidr));
        }
        let caddy_http = render_engine_site(
            &ProxyEngineConfig {
                engine: ProxyEngine::Caddy,
                ssl: SslMode::HttpOnly,
                ..Default::default()
            },
            "site.example.invalid",
            "localhost:8080",
        );
        assert!(!caddy_http.contains("tls "));
        assert!(caddy_http.starts_with("http://site.example.invalid"));
        assert!(!caddy_http.contains("CF-Connecting-IP"));
        let wp = render_engine_site(
            &ProxyEngineConfig {
                profile: ProxyProfile::WordPressHardened,
                ..base.clone()
            },
            "site.example.invalid",
            "localhost:8080",
        );
        assert!(wp.contains("uploads/.*\\.php$"));
        assert!(wp.contains("xmlrpc.php"));
        assert!(wp.contains("wp_login"));
        assert!(wp.contains("fastcgi_cache"));
        let media = render_engine_site(
            &ProxyEngineConfig {
                profile: ProxyProfile::MediaStreaming,
                ..base
            },
            "site.example.invalid",
            "localhost:8080",
        );
        assert!(media.contains("proxy_buffering off"));
        assert!(media.contains("Upgrade $http_upgrade"));
        assert!(media.contains("3600s"));
        assert!(!media.contains("xmlrpc.php"));
        let uploads = render_engine_site(
            &ProxyEngineConfig {
                engine: ProxyEngine::Nginx,
                profile: ProxyProfile::LargeUpload,
                ..Default::default()
            },
            "site.example.invalid",
            "localhost:2283",
        );
        assert!(uploads.contains("client_max_body_size 20g"));
        assert!(uploads.contains("proxy_request_buffering off"));
        let adguard = render_engine_site(
            &ProxyEngineConfig {
                engine: ProxyEngine::Nginx,
                profile: ProxyProfile::AdguardDoh,
                ..Default::default()
            },
            "site.example.invalid",
            "localhost:3003",
        );
        assert!(adguard.contains("location = /dns-query"));
        assert!(adguard.contains("localhost:3004"));
        assert!(adguard.contains("localhost:3003"));
        let caddy_adguard = render_engine_site(
            &ProxyEngineConfig {
                engine: ProxyEngine::Caddy,
                profile: ProxyProfile::AdguardDoh,
                ..Default::default()
            },
            "site.example.invalid",
            "localhost:3003",
        );
        assert!(caddy_adguard.contains("handle /dns-query*"));
        assert!(!caddy_adguard.contains("reverse_proxy localhost:3003 {"));
        let caddy_wp = render_engine_site(
            &ProxyEngineConfig {
                engine: ProxyEngine::Caddy,
                profile: ProxyProfile::WordPressHardened,
                ..Default::default()
            },
            "site.example.invalid",
            "localhost:8080",
        );
        let caddy_reverse = caddy_wp.find("reverse_proxy").unwrap();
        let caddy_uploads = caddy_wp.find("@uploads_php").unwrap();
        assert!(caddy_uploads < caddy_reverse);
        assert!(caddy_wp.find("respond @uploads_php 403").unwrap() < caddy_reverse);
        assert!(!caddy_wp.contains("rate_limit"));
        let caddy_media = render_engine_site(
            &ProxyEngineConfig {
                engine: ProxyEngine::Caddy,
                profile: ProxyProfile::MediaStreaming,
                ..Default::default()
            },
            "site.example.invalid",
            "localhost:8080",
        );
        let media_reverse = caddy_media.find("reverse_proxy").unwrap();
        let media_open = caddy_media[media_reverse..].find('{').unwrap() + media_reverse;
        let media_close = caddy_media[media_open..].find("    }").unwrap() + media_open;
        let flush = caddy_media.find("flush_interval -1").unwrap();
        assert!(media_open < flush && flush < media_close);
        assert!(caddy_media.find("header {").unwrap() < media_reverse);
        let cf_reverse = caddy_cf.find("reverse_proxy").unwrap();
        let cf_trusted = caddy_cf.find("trusted_proxies static").unwrap();
        let cf_reverse_close = caddy_cf[cf_reverse..].find("\n    }").unwrap() + cf_reverse;
        assert!(cf_reverse < cf_trusted && cf_trusted < cf_reverse_close);
        assert!(caddy_cf.contains("header_up X-Real-IP {client_ip}"));
        assert!(
            caddy_cf.contains("header_up CF-Connecting-IP {http.request.header.CF-Connecting-IP}")
        );
        assert!(!caddy_cf.contains("client_ip_headers"));
        assert!(!caddy_cf.contains("{ servers"));
    }

    #[test]
    fn strict_pem_validation_rejects_malformed_and_accepts_all_supported_keys() {
        let cert = "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n";
        for kind in ["PRIVATE KEY", "RSA PRIVATE KEY", "EC PRIVATE KEY"] {
            assert!(pem_block_is_well_formed(
                cert,
                "-----BEGIN CERTIFICATE-----",
                "-----END CERTIFICATE-----"
            ));
            let key = format!("-----BEGIN {kind}-----\nYWJj\n-----END {kind}-----\n");
            assert!(pem_block_is_well_formed(
                &key,
                &format!("-----BEGIN {kind}-----"),
                &format!("-----END {kind}-----")
            ));
        }
        for bad in [
            "-----BEGIN CERTIFICATE-----\nYWJj",
            "YWJj\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\n\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\nYWJ!\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\nYWJ=\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\nYWJj\0\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\nY	WJj\n-----END CERTIFICATE-----",
        ] {
            assert!(
                !pem_block_is_well_formed(
                    bad,
                    "-----BEGIN CERTIFICATE-----",
                    "-----END CERTIFICATE-----"
                ),
                "accepted malformed PEM: {bad:?}"
            );
        }
        assert!(!pem_block_is_well_formed(
            "-----BEGIN PRIVATE KEY-----\nYWJj\n-----END PRIVATE KEY-----",
            "-----BEGIN CERTIFICATE-----",
            "-----END CERTIFICATE-----"
        ));
    }

    #[test]
    fn typed_pem_validation_reports_certificate_key_swapped_and_permission_errors() {
        let root = std::env::temp_dir().join(format!("tuxup-pem-typed-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let cert_path = root.join("cert.pem");
        let key_path = root.join("key.pem");
        let cert = "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n";
        let key = "-----BEGIN PRIVATE KEY-----\nYWJj\n-----END PRIVATE KEY-----\n";
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        let set_key_mode = |mode| {
            #[cfg(unix)]
            std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(mode)).unwrap();
            #[cfg(not(unix))]
            let _ = mode;
        };
        std::fs::write(&cert_path, "broken").unwrap();
        std::fs::write(&key_path, key).unwrap();
        set_key_mode(0o600);
        assert_eq!(
            validate_cloudflare_pem_typed(&cert_path, &key_path),
            Err(PemValidationError::Certificate)
        );
        std::fs::write(&cert_path, cert).unwrap();
        std::fs::write(&key_path, "broken").unwrap();
        assert_eq!(
            validate_cloudflare_pem_typed(&cert_path, &key_path),
            Err(PemValidationError::PrivateKey)
        );
        std::fs::write(&cert_path, key).unwrap();
        std::fs::write(&key_path, cert).unwrap();
        assert_eq!(
            validate_cloudflare_pem_typed(&cert_path, &key_path),
            Err(PemValidationError::Swapped)
        );
        std::fs::write(&cert_path, cert).unwrap();
        std::fs::write(&key_path, key).unwrap();
        set_key_mode(0o644);
        #[cfg(unix)]
        assert_eq!(
            validate_cloudflare_pem_typed(&cert_path, &key_path),
            Err(PemValidationError::Permissions)
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn profile_plan_failure_rolls_back_site_write() {
        let plan = build_proxy_engine_plan(&ProxyEngineConfig {
            engine: ProxyEngine::Nginx,
            profile: ProxyProfile::MediaStreaming,
            domain: Some("site.example.invalid".into()),
            upstream: Some("localhost:8080".into()),
            ..Default::default()
        })
        .unwrap();
        let mut executor = MockExecutor::new().fail_on("proxy-engine-preflight");
        let report = apply(
            &plan,
            &mut executor,
            &ExecutionGate::allow(SupportedOs::DebianBookworm),
        )
        .unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert!(executor
            .rolled_back
            .iter()
            .any(|id| id == "proxy-site-write"));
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
