#![forbid(unsafe_code)]

mod config;
mod self_update_backend;
mod tui;

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use tuxup_catalog::{
    uninstall_plan_for, App, Catalog, CatalogError, CatalogSource, SUPPORTED_OS_IDS,
};
use tuxup_core::{
    apply, build_backup_plan, build_docker_install_plan, build_docker_uninstall_plan,
    build_harden_plan, build_proxy_engine_plan_with_installed, build_proxy_engine_remove_plan,
    build_proxy_site_plan, build_restore_plan, detect_current,
    doctor::{diagnose, SystemDoctorProbes},
    preview, ApplyReport, ApplyStatus, BackupConfig, ChangePreview, DockerConfig, ExecutionGate,
    HardenConfig, LocalExecutor, MockExecutor, Plan, ProxyEngine, ProxyEngineConfig, ProxyProfile,
    ProxySiteConfig, SslMode, StateFile, StateLock, StepReversibility, SupportedOs, SystemExecutor,
    WordPressPostConfig, WORDPRESS_BACKUP_RETENTION_DAYS,
};
use tuxup_i18n::{visible_apps, I18n, Lang};
use tuxup_mcp::ServerContext;

#[derive(Parser, Debug)]
#[command(
    name = "tuxup",
    version,
    about = "A beginner-friendly Rust TUI and CLI for safely self-hosting apps on a Linux VPS"
)]
struct Cli {
    /// UI language: en, ja, or zh
    #[arg(long, global = true, value_name = "en|ja|zh")]
    lang: Option<String>,

    /// External catalog location: local path or http(s) URL
    #[arg(long, global = true, value_name = "PATH_OR_URL")]
    catalog: Option<String>,

    /// Emit machine-readable JSON
    #[arg(long, global = true)]
    json: bool,

    /// Skip interactive confirmation
    #[arg(long, global = true)]
    yes: bool,

    /// Open the classic three-column interface
    #[arg(long, global = true)]
    advanced: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug, Clone)]
enum Commands {
    /// List applications in the catalog
    List,
    /// Show details for an application
    Info {
        /// Application id
        app: String,
    },
    /// Preview the change plan for an application
    Plan {
        /// Application id
        app: String,
        #[arg(long, value_parser = ["lightweight-caddy-nginx"])]
        deployment_option: Option<String>,
        #[arg(long, value_parser = ["docker", "host"])]
        mode: Option<String>,
        /// Explicitly enable WordPress multisite
        #[arg(long)]
        multisite: bool,
        /// Domain required for WordPress multisite
        #[arg(long)]
        domain: Option<String>,
        /// Configure a reverse proxy and TLS for this app and domain
        #[arg(long)]
        proxy_domain: Option<String>,
        /// Select 1 for Let's Encrypt, 2 for an origin certificate, or 3 for HTTP only
        #[arg(long, default_value = "1", value_parser = ["1", "2", "3"])]
        proxy_choice: String,
        #[arg(long)]
        proxy_email: Option<String>,
        #[arg(long)]
        proxy_cert_path: Option<PathBuf>,
        #[arg(long)]
        proxy_key_path: Option<PathBuf>,
    },
    /// Apply the change plan for an application
    Apply {
        /// Application id
        app: String,
        #[arg(long, value_parser = ["lightweight-caddy-nginx"])]
        deployment_option: Option<String>,
        #[arg(long, value_parser = ["docker", "host"])]
        mode: Option<String>,
        /// Explicitly enable WordPress multisite
        #[arg(long)]
        multisite: bool,
        /// Domain required for WordPress multisite
        #[arg(long)]
        domain: Option<String>,
        /// Configure a reverse proxy and TLS for this app and domain
        #[arg(long)]
        proxy_domain: Option<String>,
        /// Select 1 for Let's Encrypt, 2 for an origin certificate, or 3 for HTTP only
        #[arg(long, default_value = "1", value_parser = ["1", "2", "3"])]
        proxy_choice: String,
        #[arg(long)]
        proxy_email: Option<String>,
        #[arg(long)]
        proxy_cert_path: Option<PathBuf>,
        #[arg(long)]
        proxy_key_path: Option<PathBuf>,
        /// Show what would happen without changing the system
        #[arg(long)]
        dry_run: bool,
    },
    /// Show supported OS and installed applications
    Status,
    /// Run read-only host readiness checks
    Doctor,
    /// Explicitly opt in to local DNS and safely disable the systemd-resolved stub
    AdguardDns {
        /// Apply the local DNS configuration (requires global --yes to skip confirmation)
        #[arg(long)]
        enable_local: bool,
        /// Preview without changing the host
        #[arg(long)]
        dry_run: bool,
    },
    /// Show read-only Docker Compose logs for an installed application
    Logs {
        /// Built-in application id
        app: String,
        /// Number of recent lines to show (1 through 1000)
        #[arg(long, default_value_t = 100, value_parser = parse_log_tail)]
        tail: usize,
    },
    /// Check or plan a verified self-update
    SelfUpdate {
        #[arg(long)]
        check: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long, value_name = "TAG")]
        version: Option<String>,
    },
    /// Run clean uninstall actions for an application
    Rollback {
        /// Application id
        app: String,
        /// Show what would happen without changing the system
        #[arg(long)]
        dry_run: bool,
    },
    /// Harden SSH, firewall, fail2ban, and unattended-upgrades
    Harden {
        /// Target SSH port
        #[arg(long, default_value_t = 22)]
        ssh_port: u16,
        /// Path to authorized_keys file checked before modifying sshd
        #[arg(long, value_name = "PATH")]
        authorized_keys: Option<PathBuf>,
        /// Show what would happen without changing the system
        #[arg(long)]
        dry_run: bool,
    },
    /// Install or uninstall Docker Engine and Compose plugin
    Docker {
        #[command(subcommand)]
        action: DockerAction,
    },
    /// Manage Caddy, Nginx, or OpenLiteSpeed reverse-proxy sites and HTTPS
    Proxy {
        #[command(subcommand)]
        action: ProxyAction,
    },
    /// Create a tar + SHA-256 snapshot backup
    Backup {
        /// Output archive path
        #[arg(long, default_value = "/var/backups/tuxup-snapshot.tar.gz")]
        output: PathBuf,
        /// Show what would happen without changing the system
        #[arg(long)]
        dry_run: bool,
    },
    /// Restore a checksum-verified snapshot backup
    Restore {
        /// Input archive path
        #[arg(long)]
        archive: PathBuf,
        /// Expected 64-char SHA-256 hex digest
        #[arg(long)]
        sha256: String,
        /// Extraction root directory
        #[arg(long, default_value = "/")]
        target: PathBuf,
        /// Show what would happen without changing the system
        #[arg(long)]
        dry_run: bool,
    },
    /// Post-install WordPress maintenance (mailer, Turnstile, local backup)
    Wp {
        #[command(subcommand)]
        action: WpAction,
    },
    /// Run the read-only stdio MCP server
    Mcp,
    /// Launch the interactive TUI
    Tui,
}

#[derive(Subcommand, Debug, Clone)]
enum WpAction {
    /// Supply or update the optional mailer API key after installation
    #[command(name = "configure-mailer")]
    Mailer {
        /// Mailer API key
        #[arg(long)]
        api_key: Option<String>,
        /// Select api or smtp transport
        #[arg(long, default_value = "api", value_parser = ["api", "smtp"])]
        provider: String,
        /// HTTPS endpoint for an API provider
        #[arg(long)]
        endpoint: Option<String>,
        /// SMTP host, when provider is smtp
        #[arg(long)]
        smtp_host: Option<String>,
        #[arg(long)]
        smtp_port: Option<u16>,
        #[arg(long)]
        smtp_user: Option<String>,
        #[arg(long)]
        smtp_password: Option<String>,
        #[arg(long, value_parser = ["tls", "ssl", "none"])]
        smtp_encryption: Option<String>,
        /// Show the rendered configuration without writing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Supply or update the optional Turnstile keys after installation
    #[command(name = "configure-turnstile")]
    Turnstile {
        /// Turnstile site key
        #[arg(long)]
        site_key: Option<String>,
        /// Turnstile secret key
        #[arg(long)]
        secret_key: Option<String>,
        /// HTTPS verification endpoint
        #[arg(long)]
        verify_endpoint: Option<String>,
        /// Show the rendered configuration without writing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Show the local 7-day rolling backup plan for WordPress
    #[command(name = "configure-backup")]
    Backup {
        /// Retention period in days (1 through 365)
        #[arg(long, default_value_t = WORDPRESS_BACKUP_RETENTION_DAYS, value_parser = parse_retention_days)]
        retention_days: u32,
        /// Show the plan without writing anything
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Clone, Default)]
struct MediaProxyOptions {
    domain: Option<String>,
    choice: String,
    email: Option<String>,
    certificate_path: Option<PathBuf>,
    private_key_path: Option<PathBuf>,
}

fn build_app_plan(
    app: &tuxup_catalog::App,
    installed: &[&tuxup_catalog::App],
    deployment_option: Option<&str>,
    multisite: bool,
    domain: Option<&str>,
    media_proxy: &MediaProxyOptions,
) -> Result<Plan, String> {
    if let Some(proxy_domain) = media_proxy.domain.as_deref() {
        let ssl = match media_proxy.choice.as_str() {
            "1" => SslMode::LetsEncrypt,
            "2" => SslMode::CloudflareOriginCert,
            "3" => SslMode::HttpOnly,
            _ => return Err("proxy choice must be 1, 2, or 3".into()),
        };
        if app.id == "vaultwarden" && ssl == SslMode::HttpOnly {
            return Err("Vaultwarden requires HTTPS; HTTP-only proxy mode is not allowed".into());
        }
        if ssl == SslMode::CloudflareOriginCert
            && (media_proxy.certificate_path.is_none() || media_proxy.private_key_path.is_none())
        {
            return Err("choice 2 requires --proxy-cert-path and --proxy-key-path".into());
        }
        if app.id == "wordpress" {
            return Err("WordPress uses its dedicated hardened proxy setup".into());
        }
        let upstream = match app.id.as_str() {
            "jellyfin" => "localhost:8096",
            "vaultwarden" => "localhost:8222",
            "uptime-kuma" => "localhost:3001",
            "ghost" => "localhost:2368",
            "umami" => "localhost:3002",
            "n8n" => "localhost:5678",
            "halo" => "localhost:8091",
            "immich" => "localhost:2283",
            "adguard-home" => "localhost:3003",
            _ => return Err("proxy setup is not available for this app".into()),
        };
        let profile = if app.id == "jellyfin" {
            ProxyProfile::MediaStreaming
        } else if matches!(app.id.as_str(), "uptime-kuma" | "vaultwarden" | "n8n") {
            ProxyProfile::WebSocketFriendly
        } else if app.id == "immich" {
            ProxyProfile::LargeUpload
        } else if app.id == "adguard-home" {
            ProxyProfile::AdguardDoh
        } else {
            ProxyProfile::Standard
        };
        let env = match app.id.as_str() {
            "ghost" => vec![("url".to_string(), format!("https://{proxy_domain}"))],
            "n8n" => vec![(
                "WEBHOOK_URL".to_string(),
                format!("https://{proxy_domain}/"),
            )],
            _ => Vec::new(),
        };
        return tuxup_catalog::build_compose_plan_with_proxy_profile(
            app,
            installed,
            &env,
            &ProxyEngineConfig {
                ssl,
                certificate_path: media_proxy.certificate_path.clone(),
                private_key_path: media_proxy.private_key_path.clone(),
                domain: Some(proxy_domain.to_string()),
                email: media_proxy.email.clone(),
                engine: ProxyEngine::Caddy,
                ..Default::default()
            },
            profile,
            upstream,
        )
        .map_err(|error| error.to_string());
    }
    tuxup_catalog::build_compose_plan_with_wordpress_config(
        app,
        installed,
        &[],
        None,
        deployment_option,
        &wordpress_install_config(multisite, domain),
    )
    .map_err(|error| error.to_string())
}

fn cmd_wp(cli: &Cli, action: &WpAction) -> Result<(), String> {
    let lang = parse_lang(cli)?;
    let i18n = I18n::new(lang);
    match action {
        WpAction::Mailer {
            api_key,
            provider,
            endpoint,
            smtp_host,
            smtp_port,
            smtp_user,
            smtp_password,
            smtp_encryption,
            dry_run,
        } => {
            let path = config::wordpress_config_path()
                .ok_or_else(|| "cannot resolve user config directory".to_string())?;
            let mut saved = config::read_wordpress_config(&path);
            let post = WordPressPostConfig {
                mailer_api_key: api_key.clone().or(saved.mailer_api_key.clone()),
                mailer_endpoint: endpoint.clone().or(saved.mailer_endpoint.clone()),
                mailer_provider: Some(provider.clone()),
                backup_retention_days: if saved.backup_retention_days == 0 {
                    WORDPRESS_BACKUP_RETENTION_DAYS
                } else {
                    saved.backup_retention_days
                },
                ..Default::default()
            };
            post.validate().map_err(|e| e.to_string())?;
            if provider == "api" && post.mailer_endpoint.is_none() {
                return Err("--endpoint is required for the api provider".into());
            }
            if provider == "api" && post.mailer_api_key.is_none() {
                return Err("--api-key is required for the api provider".into());
            }
            let effective_smtp_host = smtp_host.as_ref().or(saved.smtp_host.as_ref());
            if provider == "smtp"
                && !effective_smtp_host.is_some_and(|host| {
                    !host.is_empty()
                        && host
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
                })
            {
                return Err("--smtp-host is required and must contain only letters, digits, dots, or hyphens".into());
            }
            saved.mailer_provider = Some(provider.clone());
            saved.mailer_endpoint = post.mailer_endpoint.clone();
            saved.mailer_api_key = post.mailer_api_key.clone();
            saved.smtp_host = smtp_host.clone().or(saved.smtp_host);
            saved.smtp_port = (*smtp_port).or(saved.smtp_port);
            saved.smtp_user = smtp_user.clone().or(saved.smtp_user);
            saved.smtp_password = smtp_password.clone().or(saved.smtp_password);
            saved.smtp_encryption = smtp_encryption.clone().or(saved.smtp_encryption);
            config::persist_wordpress_config(&path, &saved, *dry_run).map_err(|e| e.to_string())?;
            println!(
                "Mailer settings {} (secret values masked).",
                if *dry_run {
                    "validated; dry-run, no changes written"
                } else {
                    "saved"
                }
            );
            print!("{}", post.render_env());
            Ok(())
        }
        WpAction::Turnstile {
            site_key,
            secret_key,
            verify_endpoint,
            dry_run,
        } => {
            let path = config::wordpress_config_path()
                .ok_or_else(|| "cannot resolve user config directory".to_string())?;
            let mut saved = config::read_wordpress_config(&path);
            let post = WordPressPostConfig {
                turnstile_site_key: site_key.clone().or(saved.turnstile_site_key.clone()),
                turnstile_secret_key: secret_key.clone().or(saved.turnstile_secret_key.clone()),
                turnstile_verify_endpoint: verify_endpoint
                    .clone()
                    .or(saved.turnstile_verify_endpoint.clone()),
                backup_retention_days: if saved.backup_retention_days == 0 {
                    WORDPRESS_BACKUP_RETENTION_DAYS
                } else {
                    saved.backup_retention_days
                },
                ..Default::default()
            };
            post.validate().map_err(|e| e.to_string())?;
            if post.turnstile_site_key.is_some() && post.turnstile_verify_endpoint.is_none() {
                return Err("--verify-endpoint is required when configuring Turnstile".into());
            }
            saved.turnstile_site_key = post.turnstile_site_key.clone();
            saved.turnstile_secret_key = post.turnstile_secret_key.clone();
            saved.turnstile_verify_endpoint = post.turnstile_verify_endpoint.clone();
            config::persist_wordpress_config(&path, &saved, *dry_run).map_err(|e| e.to_string())?;
            println!(
                "Turnstile settings {} (secret values masked).",
                if *dry_run {
                    "validated; dry-run, no changes written"
                } else {
                    "saved"
                }
            );
            print!("{}", post.render_env());
            Ok(())
        }
        WpAction::Backup {
            retention_days,
            dry_run,
        } => {
            let cfg = tuxup_core::wordpress_backup_config(
                PathBuf::from("/var/lib/tuxup"),
                PathBuf::from("/var/lib/tuxup/wordpress"),
                PathBuf::from("/var/backups/tuxup-wordpress.tar.gz"),
            );
            let mut cfg = cfg;
            cfg.retention_days = *retention_days;
            cfg.validate().map_err(|e| e.to_string())?;
            let path = config::wordpress_config_path()
                .ok_or_else(|| "cannot resolve user config directory".to_string())?;
            let mut saved = config::read_wordpress_config(&path);
            saved.backup_retention_days = *retention_days;
            config::persist_wordpress_config(&path, &saved, *dry_run).map_err(|e| e.to_string())?;
            println!(
                "{} ({} days)",
                i18n.t("wp.backup_retention"),
                retention_days
            );
            println!("archive: {}", cfg.output_archive.display());
            if *dry_run {
                println!("dry-run: no changes written");
            }
            Ok(())
        }
    }
}

#[derive(Subcommand, Debug, Clone)]
enum DockerAction {
    /// Install Docker Engine and create shared proxy network
    Install {
        #[arg(long)]
        dry_run: bool,
    },
    /// Uninstall Docker Engine
    Uninstall {
        #[arg(long)]
        purge_data: bool,
        #[arg(long)]
        dry_run: bool,
    },
}

#[allow(clippy::large_enum_variant)]
#[derive(Subcommand, Debug, Clone)]
enum ProxyAction {
    /// Register or update a reverse-proxy site
    Add {
        #[arg(long)]
        domain: String,
        #[arg(long)]
        email: Option<String>,
        #[arg(long)]
        upstream: String,
        #[arg(long, default_value = "caddy", value_parser = ["caddy", "nginx", "ols"])]
        proxy: String,
        #[arg(long, default_value = "acme", value_parser = ["acme", "cloudflare-origin"])]
        ssl: String,
        #[arg(long, value_parser = ["lets-encrypt", "cf-origin", "none"])]
        tls: Option<String>,
        #[arg(long, value_name = "PATH")]
        cf_origin_cert: Option<PathBuf>,
        #[arg(long, value_name = "PATH")]
        cf_origin_key: Option<PathBuf>,
        #[arg(long, value_parser = ["standard", "wordpress-hardened", "media-streaming"], default_value = "standard")]
        profile: String,
        #[arg(
            long,
            help = "User-provisioned PEM certificate path readable by the proxy service account"
        )]
        cert_path: Option<PathBuf>,
        #[arg(
            long,
            help = "User-provisioned PEM key path; Tuxup sets mode 0600, so the proxy service account must own or be able to read it"
        )]
        key_path: Option<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a reverse-proxy site
    Remove {
        #[arg(long)]
        domain: String,
        #[arg(long, value_parser = ["caddy", "nginx", "ols"])]
        proxy: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
}

fn cmd_self_update<B: tuxup_core::self_update::SelfUpdateBackend>(
    cli: &Cli,
    check: bool,
    dry_run: bool,
    version: Option<&str>,
    backend: &mut B,
) -> Result<Value, String> {
    if check && dry_run {
        return Err("--check and --dry-run are mutually exclusive".into());
    }
    let lang = parse_lang(cli)?;
    let i18n = I18n::new(lang);
    let current = env!("CARGO_PKG_VERSION");
    let target = match version {
        Some(v) => v.trim_start_matches('v').to_owned(),
        None => {
            let output = backend
                .fetch("https://api.github.com/repos/Hello-Pork-Belly/tuxup/releases/latest")?;
            let value: serde_json::Value =
                serde_json::from_slice(&output).map_err(|err| err.to_string())?;
            value["tag_name"]
                .as_str()
                .ok_or("latest release has no tag_name")?
                .trim_start_matches('v')
                .to_owned()
        }
    };
    let ordering = tuxup_core::self_update::compare_versions(current, &target)?;
    let arch = std::env::consts::ARCH;
    let plan = tuxup_core::self_update::plan(
        &target,
        arch,
        &format!("https://github.com/Hello-Pork-Belly/tuxup/releases/download/v{target}"),
        &std::env::current_exe().map_err(|e| e.to_string())?,
    )?;
    let needs = ordering == std::cmp::Ordering::Less;
    if check {
        let check_result = json!({
            "current_version": current,
            "latest_version": target,
            "update_available": needs,
            "asset_name": plan.asset,
            "dry_run": false,
            "check_only": true,
            "writes": false
        });
        if cli.json {
            print_json(&check_result)?;
        } else if needs {
            println!("{}: {current} -> {target}", i18n.t("self_update.available"));
        } else {
            println!("{}", i18n.t("self_update.current"));
        }
        return Ok(check_result);
    }
    if !needs {
        if cli.json {
            println!(
                "{}",
                json!({"current":current,"target":target,"needs_upgrade":false,"writes":false})
            );
        } else {
            println!("{}", i18n.t("self_update.current"));
        }
        return Ok(json!({"current":current,"target":target,"needs_upgrade":false,"writes":false}));
    }
    if cli.json {
        println!(
            "{}",
            json!({"current":current,"target":target,"needs_upgrade":true,"asset_url":plan.asset_url,"sums_url":plan.sums_url,"replace_path":plan.replace_path,"checksum_required":true,"writes":false})
        );
    } else {
        println!(
            "{}: {}\n{}: {}\n{}: {}",
            i18n.t("self_update.download"),
            plan.asset_url,
            i18n.t("self_update.verify"),
            plan.asset,
            i18n.t("self_update.replace"),
            plan.replace_path.display()
        );
    }
    if dry_run {
        return Ok(
            json!({"current":current,"target":target,"needs_upgrade":true,"asset_url":plan.asset_url,"sums_url":plan.sums_url,"replace_path":plan.replace_path,"checksum_required":true,"writes":false}),
        );
    }
    if !cli.yes {
        print!("{} ", i18n.t("self_update.confirm"));
        io::stdout().flush().map_err(|e| e.to_string())?;
        let mut answer = String::new();
        io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            return Ok(json!({"current":current,"target":target,"cancelled":true,"writes":false}));
        }
    }
    tuxup_core::self_update::apply(backend, &plan)?;
    if cli.json {
        println!(
            "{}",
            json!({"current":current,"target":target,"updated":true,"checksum_verified":true})
        );
    } else {
        println!("{}", i18n.t("self_update.updated"));
    }
    Ok(json!({"current":current,"target":target,"updated":true,"checksum_verified":true}))
}

fn main() {
    let cli = Cli::parse();
    let json_check = cli.json
        && matches!(
            cli.command.as_ref(),
            Some(Commands::SelfUpdate { check: true, .. })
        );
    if let Err(err) = run(cli) {
        if json_check {
            println!("{}", self_update_error_json(&err));
        } else {
            eprintln!("error: {err}");
        }
        std::process::exit(1);
    }
}

fn self_update_error_json(error: &str) -> Value {
    json!({
        "error": error,
        "current_version": env!("CARGO_PKG_VERSION"),
        "latest_version": Value::Null,
        "update_available": Value::Null,
        "asset_name": Value::Null,
        "dry_run": false,
        "check_only": true,
        "writes": false
    })
}

fn run(cli: Cli) -> Result<(), String> {
    let mut executor = LocalExecutor::new(false);
    run_with_executor(cli, &mut executor, &StateFile::default_path(), None)
}

fn localized_proxy_error(error: tuxup_core::CoreError, i18n: &I18n) -> String {
    let message = error.to_string();
    for key in [
        "proxy.tls.cert_error",
        "proxy.tls.key_error",
        "proxy.tls.swapped_error",
        "proxy.tls.read_error",
        "proxy.tls.permissions_error",
    ] {
        if message.contains(key) {
            return i18n.t(key).to_string();
        }
    }
    message
}

fn run_with_executor(
    cli: Cli,
    executor: &mut dyn tuxup_core::SystemExecutor,
    state_path: &Path,
    os_override: Option<SupportedOs>,
) -> Result<(), String> {
    let command = cli.command.clone().unwrap_or(Commands::Tui);
    match command {
        Commands::List => cmd_list(&cli),
        Commands::Info { app } => cmd_info(&cli, &app),
        Commands::Plan {
            app,
            deployment_option,
            mode,
            multisite,
            domain,
            proxy_domain,
            proxy_choice,
            proxy_email,
            proxy_cert_path,
            proxy_key_path,
        } => cmd_plan(
            &cli,
            &app,
            deployment_option.as_deref(),
            mode.as_deref(),
            multisite,
            domain.as_deref(),
            MediaProxyOptions {
                domain: proxy_domain,
                choice: proxy_choice,
                email: proxy_email,
                certificate_path: proxy_cert_path,
                private_key_path: proxy_key_path,
            },
            os_override,
        ),
        Commands::Apply {
            app,
            deployment_option,
            mode,
            multisite,
            domain,
            proxy_domain,
            proxy_choice,
            proxy_email,
            proxy_cert_path,
            proxy_key_path,
            dry_run,
        } => cmd_apply(
            &cli,
            &app,
            deployment_option.as_deref(),
            mode.as_deref(),
            multisite,
            domain.as_deref(),
            MediaProxyOptions {
                domain: proxy_domain,
                choice: proxy_choice,
                email: proxy_email,
                certificate_path: proxy_cert_path,
                private_key_path: proxy_key_path,
            },
            dry_run,
            executor,
            state_path,
            os_override,
        ),
        Commands::Status => cmd_status(&cli, state_path),
        Commands::SelfUpdate {
            check,
            dry_run,
            version,
        } => {
            let mut backend = self_update_backend::CurlUpdateBackend;
            cmd_self_update(&cli, check, dry_run, version.as_deref(), &mut backend).map(|_| ())
        }
        Commands::Doctor => cmd_doctor(&cli, state_path),
        Commands::AdguardDns {
            enable_local,
            dry_run,
        } => cmd_adguard_dns(&cli, enable_local, dry_run, executor),
        Commands::Logs { app, tail } => {
            let catalog = tuxup_catalog::load_builtin().map_err(|err| err.to_string())?;
            let output = read_app_logs(&app, tail, &catalog, state_path, executor)?;
            print!("{output}");
            Ok(())
        }
        Commands::Rollback { app, dry_run } => {
            cmd_rollback(&cli, &app, dry_run, executor, state_path, os_override)
        }
        Commands::Harden {
            ssh_port,
            authorized_keys,
            dry_run,
        } => {
            let os = os_override.map(Ok).unwrap_or_else(|| {
                if dry_run {
                    Ok(detect_current().unwrap_or(SupportedOs::DebianBookworm))
                } else {
                    detect_current().map_err(|e| e.to_string())
                }
            })?;
            let sudo_user = std::env::var("SUDO_USER").ok();
            let authorized_keys = resolve_authorized_keys_path(
                authorized_keys,
                sudo_user.clone(),
                sudo_user_home(sudo_user.as_deref()),
                std::env::var_os("HOME").map(PathBuf::from),
                |path| path.is_file(),
            );
            let cfg = HardenConfig::new(ssh_port, authorized_keys);
            let plan = build_harden_plan(&cfg, os).map_err(|e| e.to_string())?;
            execute_plan(&cli, &plan, dry_run, executor, state_path, os_override)
        }
        Commands::Docker { action } => match action {
            DockerAction::Install { dry_run } => {
                let os = os_override.map(Ok).unwrap_or_else(|| {
                    if dry_run {
                        Ok(detect_current().unwrap_or(SupportedOs::DebianBookworm))
                    } else {
                        detect_current().map_err(|e| e.to_string())
                    }
                })?;
                let plan = build_docker_install_plan(&DockerConfig::default(), os)
                    .map_err(|e| e.to_string())?;
                execute_plan(&cli, &plan, dry_run, executor, state_path, os_override)
            }
            DockerAction::Uninstall {
                purge_data,
                dry_run,
            } => {
                let plan = build_docker_uninstall_plan(purge_data);
                execute_plan(&cli, &plan, dry_run, executor, state_path, os_override)
            }
        },
        Commands::Proxy { action } => match action {
            ProxyAction::Add {
                domain,
                email,
                upstream,
                proxy,
                ssl,
                tls,
                cf_origin_cert,
                cf_origin_key,
                profile,
                cert_path,
                key_path,
                dry_run,
            } => {
                let proxy_i18n = I18n::new(parse_lang(&cli)?);
                let engine = match proxy.as_str() {
                    "nginx" => ProxyEngine::Nginx,
                    "ols" => ProxyEngine::Ols,
                    _ => ProxyEngine::Caddy,
                };
                let ssl_mode = match tls.as_deref() {
                    Some("cf-origin") => SslMode::CloudflareOriginCert,
                    Some("none") => SslMode::HttpOnly,
                    Some("lets-encrypt") => SslMode::LetsEncrypt,
                    _ if ssl == "cloudflare-origin" => SslMode::CloudflareOriginCert,
                    _ => SslMode::LetsEncrypt,
                };
                let cert_path = cf_origin_cert.or(cert_path);
                let key_path = cf_origin_key.or(key_path);
                let profile = match profile.as_str() {
                    "wordpress-hardened" => ProxyProfile::WordPressHardened,
                    "media-streaming" => ProxyProfile::MediaStreaming,
                    _ => ProxyProfile::Standard,
                };
                let email = email
                    .or_else(|| (ssl_mode == SslMode::Acme).then_some(String::new()))
                    .unwrap_or_default();
                if ssl_mode == SslMode::LetsEncrypt && email.is_empty() {
                    return Err("--email is required for ACME SSL".into());
                }
                let installed_engine = StateFile::load(state_path)
                    .map_err(|e| e.to_string())?
                    .proxy_engine;
                let mut engine_plan = build_proxy_engine_plan_with_installed(
                    &ProxyEngineConfig {
                        engine,
                        ssl: ssl_mode,
                        certificate_path: cert_path,
                        private_key_path: key_path,
                        domain: Some(domain.clone()),
                        email: Some(email.clone()),
                        upstream: Some(upstream.clone()),
                        guide_url: None,
                        profile,
                    },
                    installed_engine,
                )
                .map_err(|e| localized_proxy_error(e, &proxy_i18n))?;
                if ssl_mode == SslMode::LetsEncrypt
                    && engine == ProxyEngine::Caddy
                    && profile == ProxyProfile::Standard
                {
                    let site = ProxySiteConfig {
                        domain,
                        email,
                        upstream,
                        guide_url: None,
                    };
                    let site_plan = build_proxy_site_plan(&site).map_err(|e| e.to_string())?;
                    engine_plan.steps.extend(site_plan.steps);
                }
                execute_plan(
                    &cli,
                    &engine_plan,
                    dry_run,
                    executor,
                    state_path,
                    os_override,
                )
            }
            ProxyAction::Remove {
                domain,
                proxy,
                dry_run,
            } => {
                let engine = match proxy.as_deref() {
                    Some("nginx") => ProxyEngine::Nginx,
                    Some("ols") => ProxyEngine::Ols,
                    Some("caddy") => ProxyEngine::Caddy,
                    _ => StateFile::load(state_path)
                        .map_err(|e| e.to_string())?
                        .proxy_engine
                        .unwrap_or(ProxyEngine::Caddy),
                };
                let plan =
                    build_proxy_engine_remove_plan(engine, &domain).map_err(|e| e.to_string())?;
                execute_plan(&cli, &plan, dry_run, executor, state_path, os_override)
            }
        },
        Commands::Backup { output, dry_run } => {
            let cfg = BackupConfig {
                state_dir: PathBuf::from("/var/lib/tuxup"),
                proxy_dir: PathBuf::from("/etc/caddy"),
                apps_dir: PathBuf::from("/opt/tuxup"),
                output_archive: output,
                retention_days: 7,
                rolling_archive: false,
            };
            let plan = build_backup_plan(&cfg).map_err(|e| e.to_string())?;
            execute_plan(&cli, &plan, dry_run, executor, state_path, os_override)
        }
        Commands::Restore {
            archive,
            sha256,
            target,
            dry_run,
        } => {
            let plan = build_restore_plan(&archive, &sha256, &target).map_err(|e| e.to_string())?;
            execute_plan(&cli, &plan, dry_run, executor, state_path, os_override)
        }
        Commands::Wp { action } => cmd_wp(&cli, &action),
        Commands::Mcp => cmd_mcp(&cli),
        Commands::Tui => cmd_tui(&cli),
    }
}

fn execute_plan(
    cli: &Cli,
    plan: &Plan,
    dry_run: bool,
    executor: &mut dyn tuxup_core::SystemExecutor,
    state_path: &Path,
    os_override: Option<SupportedOs>,
) -> Result<(), String> {
    let lang = parse_lang(cli)?;
    let i18n = I18n::new(lang);
    let preview_report = if dry_run {
        preview(plan, &mut MockExecutor::dry_run())
    } else {
        preview(plan, executor)
    }
    .map_err(|err| err.to_string())?;
    if dry_run {
        if cli.json {
            print_json(&preview_report)?;
        } else {
            print_preview(&preview_report, &i18n);
        }
        return Ok(());
    }
    if !cli.yes {
        return Err(hint_error(
            "confirmation required: pass --yes or --dry-run",
            lang,
            "cli.hint.confirm",
        ));
    }
    let supported: Vec<String> = SUPPORTED_OS_IDS.iter().map(ToString::to_string).collect();
    let gate = if let Some(os) = os_override {
        ExecutionGate::allow(os)
    } else {
        ExecutionGate::detect(&supported).map_err(|err| err.to_string())?
    };
    let report =
        apply(plan, executor, &gate).map_err(|err| permission_hint(err.to_string(), lang))?;
    if report.status == ApplyStatus::Applied && plan.app_id.starts_with("proxy-engine-") {
        let path = state_path;
        let _lock = StateLock::acquire(path).map_err(|e| e.to_string())?;
        let mut state = StateFile::load(path).map_err(|e| e.to_string())?;
        state.proxy_engine = proxy_engine_from_plan_app_id(&plan.app_id);
        state.save(path).map_err(|e| e.to_string())?;
    }
    if cli.json {
        print_json(&report)?;
    } else {
        print_apply(&report, &i18n, "cli.apply_header");
    }
    if is_failure_status(report.status) {
        return Err(permission_hint(
            report
                .error
                .unwrap_or_else(|| "execution failed and was rolled back".to_string()),
            lang,
        ));
    }
    Ok(())
}

fn resolve_authorized_keys_path(
    explicit: Option<PathBuf>,
    sudo_user: Option<String>,
    sudo_home: Option<PathBuf>,
    env_home: Option<PathBuf>,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(path) = explicit {
        return path;
    }

    let mut candidates = Vec::new();
    if sudo_user
        .as_deref()
        .is_some_and(|user| !user.is_empty() && user != "root")
    {
        if let Some(home) = sudo_home {
            candidates.push(home.join(".ssh/authorized_keys"));
        }
    }
    if let Some(home) = env_home {
        candidates.push(home.join(".ssh/authorized_keys"));
    }
    candidates.push(PathBuf::from("/root/.ssh/authorized_keys"));

    candidates
        .into_iter()
        .find(|path| exists(path))
        .unwrap_or_else(|| PathBuf::from("/root/.ssh/authorized_keys"))
}

fn sudo_user_home(sudo_user: Option<&str>) -> Option<PathBuf> {
    let user = sudo_user.filter(|user| !user.is_empty() && *user != "root")?;
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    passwd.lines().find_map(|line| {
        let mut fields = line.split(':');
        (fields.next()? == user).then(|| fields.nth(4).map(PathBuf::from))?
    })
}

fn proxy_engine_from_plan_app_id(app_id: &str) -> Option<ProxyEngine> {
    match app_id.strip_prefix("proxy-engine-")? {
        "caddy" => Some(ProxyEngine::Caddy),
        "nginx" => Some(ProxyEngine::Nginx),
        "ols" => Some(ProxyEngine::Ols),
        _ => None,
    }
}

fn resolve_lang(explicit: Option<&str>, saved: Lang) -> Result<Lang, String> {
    explicit
        .map(Lang::parse)
        .transpose()
        .map(|lang| lang.unwrap_or(saved))
        .map_err(|err| err.to_string())
}

fn parse_lang(cli: &Cli) -> Result<Lang, String> {
    resolve_lang(cli.lang.as_deref(), config::saved_lang())
}

fn permission_hint(original: String, lang: Lang) -> String {
    if original.to_ascii_lowercase().contains("permission denied") {
        hint_error(&original, lang, "cli.hint.permission")
    } else {
        original
    }
}

fn unknown_app_error(app_id: &str, lang: Lang) -> String {
    hint_error(
        &format!("unknown app `{app_id}`"),
        lang,
        "cli.hint.unknown-app",
    )
}

fn hint_error(original: &str, lang: Lang, key: &str) -> String {
    let hint = I18n::new(lang).t(key);
    format!("{original}. {hint}")
}

fn load_catalog(cli: &Cli) -> Result<Catalog, String> {
    match &cli.catalog {
        Some(source) => CatalogSource::parse(source)
            .and_then(|parsed| parsed.load())
            .map_err(|err| err.to_string()),
        None => tuxup_catalog::load_builtin().map_err(|err| err.to_string()),
    }
}

fn localized_ram_note<'a>(app: &'a App, i18n: &I18n) -> Option<&'a str> {
    let key = match app.id.as_str() {
        "adguard-home" => Some("preset.adguard_home_warning"),
        "n8n" => Some("preset.n8n_warning"),
        "halo" => Some("preset.halo_warning"),
        "immich" => Some("preset.immich_warning"),
        _ => None,
    };
    key.map(|key| i18n.t(key)).or(app.ram_note.as_deref())
}

fn cmd_list(cli: &Cli) -> Result<(), String> {
    let lang = parse_lang(cli)?;
    let i18n = I18n::new(lang);
    let catalog = load_catalog(cli)?;
    let visible = visible_apps(&catalog, lang);

    if cli.json {
        let payload = catalog_json_payload(&catalog, lang, &visible);
        print_json(&payload)?;
        return Ok(());
    }

    println!("{}:", i18n.t("cli.list_header"));
    for category in &catalog.categories {
        println!("\n{} [{}]", i18n.category_name(&category.id), category.id);
        for app in visible.iter().filter(|app| app.category == category.id) {
            let optional = if app.optional {
                format!(" ({})", i18n.t("cli.optional"))
            } else {
                String::new()
            };
            let note = localized_ram_note(app, &i18n)
                .map(|note| format!(" — {note}"))
                .unwrap_or_default();
            println!(
                "  - {} ({}) · {} MiB{optional} — {}{note}",
                app.name, app.id, app.ram_mib, app.description
            );
        }
    }
    Ok(())
}

fn catalog_json_payload(catalog: &Catalog, lang: Lang, visible: &[&App]) -> Value {
    let i18n = I18n::new(lang);
    let categories: Vec<Value> = catalog
        .categories
        .iter()
        .map(|category| {
            let app_ids: Vec<&str> = visible
                .iter()
                .filter(|app| app.category == category.id)
                .map(|app| app.id.as_str())
                .collect();
            json!({
                "id": category.id,
                "name": category.name,
                "display_name": i18n.category_name(&category.id),
                "apps": app_ids
            })
        })
        .collect();
    let apps: Vec<Value> = catalog
        .apps
        .iter()
        .map(|app| {
            json!({
                "id": app.id,
                "name": app.name,
                "description": app.description,
                "category": app.category,
                "recommended_memory_mb": app.ram_mib,
                "ram_mib": app.ram_mib,
                "supported_os": app.supported_os,
                "ports": app.ports,
                "dependencies": app.dependencies,
                "optional": app.optional,
                "hardware_transcoding": app.hardware_transcoding,
                "guide_url": app.guide_url,
                "deployment_options": app.deployment_options,
                "features": app.features,
                "install_modes": app.install_modes,
                "default_mode": app.default_mode,
                "min_disk_mib": app.min_disk_mib
            })
        })
        .collect();
    json!({ "language": lang.code(), "categories": categories, "apps": apps })
}

fn cmd_info(cli: &Cli, app_id: &str) -> Result<(), String> {
    let lang = parse_lang(cli)?;
    let i18n = I18n::new(lang);
    let catalog = load_catalog(cli)?;
    let app = catalog
        .app(app_id)
        .ok_or_else(|| unknown_app_error(app_id, lang))?;
    if cli.json {
        print_json(app)?;
    } else {
        println!("{} ({})", app.name, app.id);
        println!("{}", app.description);
        println!("{}: {} MiB", i18n.t("cli.ram"), app.ram_mib);
        println!(
            "{}: {} MiB",
            i18n.t("preflight.minimum_disk"),
            app.min_disk_mib
        );
        println!(
            "{}: {}",
            i18n.t("deploy.mode"),
            i18n.t("deploy.docker_only")
        );
        println!(
            "{}: {}",
            i18n.t("cli.category"),
            i18n.category_name(&app.category)
        );
        if let Some(note) = localized_ram_note(app, &i18n) {
            println!("{}: {note}", i18n.t("cli.ram_note"));
        }
        if !app.deployment_options.is_empty() {
            println!(
                "{}: {}",
                i18n.t("cli.deployment_options"),
                app.deployment_options.join(", ")
            );
        }
        if let Some(url) = &app.guide_url {
            println!("{}: {url}", i18n.t("cli.guide_url"));
        }
    }
    Ok(())
}

fn validate_mode(app: &App, mode: Option<&str>) -> Result<(), String> {
    let selected = mode.unwrap_or(match app.default_mode {
        tuxup_catalog::InstallMode::Docker => "docker",
        tuxup_catalog::InstallMode::Host => "host",
    });
    let supported = match selected {
        "docker" => app
            .install_modes
            .contains(&tuxup_catalog::InstallMode::Docker),
        // Host mode remains disabled until deterministic install, health, and
        // allowlisted uninstall execution are implemented and tested.
        "host" => false,
        _ => false,
    };
    if supported {
        Ok(())
    } else {
        Err(format!(
            "{} supports Docker only; no safe host install and uninstall path is declared",
            app.name
        ))
    }
}

fn show_fit(app: &App, lang: Lang) -> Result<(), String> {
    let host = tuxup_core::preflight::HostProbe::snapshot(&tuxup_core::preflight::SystemHostProbe)?;
    let ports: Vec<u16> = app.ports.iter().map(|port| port.host).collect();
    let report = tuxup_core::preflight::check_app_fit(
        &host,
        &app.id,
        u64::from(app.ram_mib),
        u64::from(app.min_disk_mib),
        &ports,
    );
    let i18n = I18n::new(lang);
    match report.tier {
        tuxup_core::preflight::FitTier::Blocked => Err(format!(
            "{}: {}",
            i18n.t("preflight.blocked"),
            i18n.t("preflight.blocked.advice")
        )),
        tuxup_core::preflight::FitTier::Warning => {
            let message = format!(
                "{} | {}: {} MiB | {}: {} MiB | {}: {} MiB | {}: {} MiB | {}",
                i18n.t("preflight.warning"),
                i18n.t("preflight.available_memory"),
                host.ram_mib + host.swap_mib,
                i18n.t("preflight.recommended_specs"),
                app.ram_mib,
                i18n.t("preflight.free_disk"),
                host.disk_free_mib,
                i18n.t("preflight.minimum_disk"),
                app.min_disk_mib,
                i18n.t("preflight.risk")
            );
            eprintln!("{message}");
            if let Some(note) = localized_ram_note(app, &i18n) {
                eprintln!("{note}");
            }
            Ok(())
        }
        tuxup_core::preflight::FitTier::Recommended => {
            eprintln!("{}", i18n.t("preflight.recommended"));
            Ok(())
        }
    }
}

fn frontload_docker_if_missing(
    plan: &mut Plan,
    lang: Lang,
    os_override: Option<SupportedOs>,
) -> Result<(), String> {
    let engine_ready = std::process::Command::new("docker")
        .arg("info")
        .output()
        .is_ok_and(|output| output.status.success());
    let compose_ready = std::process::Command::new("docker")
        .args(["compose", "version"])
        .output()
        .is_ok_and(|output| output.status.success());
    if engine_ready && compose_ready {
        return Ok(());
    }
    let os = match os_override {
        Some(os) => os,
        None => detect_current().map_err(|error| error.to_string())?,
    };
    let docker = build_docker_install_plan(&DockerConfig::default(), os)
        .map_err(|error| error.to_string())?;
    let label = I18n::new(lang).t("preflight.docker_first");
    prepend_docker_install(plan, docker, label);
    Ok(())
}

fn prepend_docker_install(plan: &mut Plan, mut docker: Plan, label: &str) {
    for step in &mut docker.steps {
        step.description = format!("{label}: {}", step.description);
    }
    docker.steps.append(&mut plan.steps);
    plan.steps = docker.steps;
}

fn wordpress_install_config(multisite: bool, domain: Option<&str>) -> tuxup_core::WordPressConfig {
    let saved_retention = config::wordpress_config_path()
        .map(|path| config::read_wordpress_config(&path).backup_retention_days)
        .filter(|days| (1..=365).contains(days))
        .unwrap_or(WORDPRESS_BACKUP_RETENTION_DAYS);
    tuxup_core::WordPressConfig {
        multisite,
        domain: domain.map(str::to_string),
        backup_retention_days: saved_retention,
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_plan(
    cli: &Cli,
    app_id: &str,
    deployment_option: Option<&str>,
    mode: Option<&str>,
    multisite: bool,
    domain: Option<&str>,
    media_proxy: MediaProxyOptions,
    os_override: Option<SupportedOs>,
) -> Result<(), String> {
    let lang = parse_lang(cli)?;
    let i18n = I18n::new(lang);
    let catalog = load_catalog(cli)?;
    let app = catalog
        .app(app_id)
        .ok_or_else(|| unknown_app_error(app_id, lang))?;
    validate_mode(app, mode)?;
    if os_override.is_none() {
        show_fit(app, lang)?;
    }
    if app_id == "jellyfin" && !cli.json {
        println!("{}", i18n.t("jellyfin.direct_play_warning"));
    }
    if multisite && (app_id != "wordpress" || domain.is_none()) {
        return Err("--multisite requires the wordpress app and --domain".into());
    }
    if multisite {
        println!("{}", i18n.t("wp.multisite_hint"));
    }
    let mut plan = build_app_plan(app, &[], deployment_option, multisite, domain, &media_proxy)?;
    frontload_docker_if_missing(&mut plan, lang, os_override)?;

    let mut executor = LocalExecutor::new(true);
    let change_preview = preview(&plan, &mut executor).map_err(|err| err.to_string())?;

    if cli.json {
        print_json(&change_preview)?;
    } else {
        print_preview(&change_preview, &i18n);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_apply(
    cli: &Cli,
    app_id: &str,
    deployment_option: Option<&str>,
    mode: Option<&str>,
    multisite: bool,
    domain: Option<&str>,
    media_proxy: MediaProxyOptions,
    dry_run: bool,
    executor: &mut dyn tuxup_core::SystemExecutor,
    state_path: &Path,
    os_override: Option<SupportedOs>,
) -> Result<(), String> {
    let lang = parse_lang(cli)?;
    let i18n = I18n::new(lang);
    let catalog = load_catalog(cli)?;
    let app = catalog
        .app(app_id)
        .ok_or_else(|| unknown_app_error(app_id, lang))?;
    validate_mode(app, mode)?;
    if os_override.is_none() {
        show_fit(app, lang)?;
    }
    if app_id == "jellyfin" && !cli.json {
        println!("{}", i18n.t("jellyfin.direct_play_warning"));
    }
    let gate = gate_for(&catalog, app_id, dry_run, os_override)?;
    gate.check().map_err(|err| err.to_string())?;

    let state_path = state_path.to_path_buf();
    let _state_lock = if dry_run {
        None
    } else {
        Some(StateLock::acquire(&state_path).map_err(|err| err.to_string())?)
    };
    let mut state = if dry_run {
        None
    } else {
        Some(StateFile::load(&state_path).map_err(|err| err.to_string())?)
    };
    let installed_apps: Vec<&tuxup_catalog::App> = state
        .as_ref()
        .map(|s| {
            s.apps
                .keys()
                .filter(|id| id.as_str() != app_id)
                .filter_map(|id| catalog.app(id))
                .collect()
        })
        .unwrap_or_default();
    if multisite && (app_id != "wordpress" || domain.is_none()) {
        return Err("--multisite requires the wordpress app and --domain".into());
    }
    if multisite {
        println!("{}", i18n.t("wp.multisite_hint"));
    }
    let mut plan = build_app_plan(
        app,
        &installed_apps,
        deployment_option,
        multisite,
        domain,
        &media_proxy,
    )?;
    frontload_docker_if_missing(&mut plan, lang, os_override)?;

    let change_preview = preview(&plan, executor).map_err(|err| err.to_string())?;
    if !cli.json {
        print_preview(&change_preview, &i18n);
    }
    if !dry_run && !cli.yes && !confirm(&i18n)? {
        println!("{}", i18n.t("cli.cancelled"));
        return Ok(());
    }

    let report = if dry_run {
        apply(&plan, &mut MockExecutor::dry_run(), &gate)
    } else {
        apply(&plan, executor, &gate)
    }
    .map_err(|err| err.to_string())?;

    if !dry_run && report.status == ApplyStatus::Applied {
        if let Some(state) = state.as_mut() {
            if let Some(recorded_steps) = recorded_steps_for_apply(&plan, &report, state) {
                state
                    .record_app(plan.app_id.clone(), plan.id.clone(), recorded_steps)
                    .map_err(|err| {
                        format!(
                            "application changes were applied but recording state failed: {err}; manual recovery is required"
                        )
                    })?;
                state.save(&state_path).map_err(|err| {
                    format!(
                        "application changes were applied but saving state failed: {err}; manual recovery is required"
                    )
                })?;
            }
        }
    }

    if cli.json {
        print_json(&serde_json::json!({ "preview": change_preview, "report": report }))?;
    } else {
        print_apply(&report, &i18n, "cli.apply_header");
    }

    if is_failure_status(report.status) {
        return Err(report
            .error
            .unwrap_or_else(|| "application failed and was rolled back".to_string()));
    }
    Ok(())
}

fn cmd_adguard_dns(
    cli: &Cli,
    enable_local: bool,
    dry_run: bool,
    executor: &mut dyn tuxup_core::SystemExecutor,
) -> Result<(), String> {
    if !enable_local {
        return Err("local DNS requires explicit --enable-local opt-in".into());
    }
    let i18n = I18n::new(parse_lang(cli)?);
    let plan = tuxup_catalog::build_adguard_dnsstub_plan();
    let change_preview = preview(&plan, executor).map_err(|error| error.to_string())?;
    print_preview(&change_preview, &i18n);
    if dry_run {
        return Ok(());
    }
    if !cli.yes && !confirm(&i18n)? {
        println!("{}", i18n.t("cli.cancelled"));
        return Ok(());
    }
    let os = detect_current().map_err(|error| error.to_string())?;
    let gate = ExecutionGate::allow(os);
    let report = apply(&plan, executor, &gate).map_err(|error| error.to_string())?;
    println!("{}: {:?}", i18n.t("cli.result"), report.status);
    Ok(())
}

fn cmd_doctor(cli: &Cli, state_path: &Path) -> Result<(), String> {
    let lang = parse_lang(cli)?;
    let i18n = I18n::new(lang);
    let sudo_user = std::env::var("SUDO_USER").ok();
    let authorized_keys = resolve_authorized_keys_path(
        None,
        sudo_user.clone(),
        sudo_user_home(sudo_user.as_deref()),
        std::env::var_os("HOME").map(PathBuf::from),
        |path| path.is_file(),
    );
    let report = diagnose(&SystemDoctorProbes {
        state_path: state_path.to_path_buf(),
        authorized_keys,
    });
    let status_name = |status| match status {
        tuxup_core::doctor::DoctorStatus::Pass => "pass",
        tuxup_core::doctor::DoctorStatus::Warn => "warn",
        tuxup_core::doctor::DoctorStatus::Fail => "fail",
    };
    let localized = report
        .checks
        .iter()
        .map(|check| localized_doctor_check(check, &i18n, status_name(check.status)))
        .collect::<Vec<_>>();
    let overall = status_name(report.overall);
    if cli.json {
        print_json(&json!({ "overall": overall, "checks": localized }))?;
    } else {
        println!(
            "{}: {}",
            i18n.t("doctor.overall"),
            i18n.t(&format!("doctor.status.{overall}"))
        );
        for check in localized {
            println!(
                "[{}] {}: {}",
                i18n.t(&format!(
                    "doctor.status.{}",
                    check["status"].as_str().unwrap_or("warn")
                )),
                check["id"].as_str().unwrap_or(""),
                check["summary"].as_str().unwrap_or("")
            );
            if let Some(hint) = check["hint"].as_str() {
                println!("  {hint}");
            }
            if let Some(remediation) = check["remediation"].as_str() {
                println!("  {}: {remediation}", i18n.t("doctor.remediation.label"));
            }
        }
    }
    doctor_exit_result(report.overall)
}

fn localized_doctor_check(
    check: &tuxup_core::doctor::DoctorCheck,
    i18n: &I18n,
    state: &str,
) -> Value {
    let key = match check.id.as_str() {
        "architecture" => "arch",
        id => id,
    };
    let summary = i18n.t(&format!("doctor.{key}.{state}"));
    let hint = check
        .hint
        .as_ref()
        .map(|_| i18n.t(&format!("doctor.{key}.hint")));
    let mut value = json!({ "id": check.id, "status": state, "summary": summary, "hint": hint });
    if check.remediation.is_some() {
        value["remediation"] = json!(i18n.t(&format!("doctor.{key}.remediation")));
    }
    value
}

fn doctor_exit_result(overall: tuxup_core::doctor::DoctorStatus) -> Result<(), String> {
    if overall == tuxup_core::doctor::DoctorStatus::Fail {
        Err("doctor found a failed check".into())
    } else {
        Ok(())
    }
}

fn cmd_status(cli: &Cli, state_path: &Path) -> Result<(), String> {
    let lang = parse_lang(cli)?;
    let i18n = I18n::new(lang);
    let state = StateFile::load(state_path).map_err(|err| err.to_string())?;
    let detected = detect_current();

    if cli.json {
        let payload = status_json_payload(&state, state_path, &detected);
        print_json(&payload)?;
        return Ok(());
    }

    println!("{}", i18n.t("cli.status_header"));
    println!(
        "  {}: {}",
        i18n.t("cli.supported_os"),
        SUPPORTED_OS_IDS.join(", ")
    );
    match &detected {
        Ok(os) => println!("  OS: {}", os.pretty_name()),
        Err(err) => println!("  OS: {err}"),
    }
    println!(
        "  {}: {}",
        i18n.t("cli.proxy_engine"),
        state
            .proxy_engine
            .map(|engine| format!("{engine:?}").to_ascii_lowercase())
            .unwrap_or_else(|| "-".into())
    );
    if state.apps.is_empty() {
        println!("  {}: -", i18n.t("cli.installed"));
    } else {
        for app in state.apps.values() {
            println!(
                "  - {} [{}] ({})",
                app.app_id, app.plan_id, app.installed_at_unix
            );
        }
    }
    Ok(())
}

fn status_json_payload(
    state: &StateFile,
    state_path: &Path,
    detected: &Result<SupportedOs, tuxup_core::CoreError>,
) -> Value {
    let detected_json = match detected {
        Ok(os) => json!({ "id": os.id(), "name": os.pretty_name() }),
        Err(err) => json!({ "error": err.to_string() }),
    };
    json!({
        "host": {
            "state_path": state_path.display().to_string(),
            "supported_os": SUPPORTED_OS_IDS,
            "detected_os": detected_json
        },
        "installed_apps": state.apps.values().collect::<Vec<_>>(),
        "proxy": {
            "engine": state.proxy_engine.map(|engine| format!("{engine:?}").to_ascii_lowercase())
        }
    })
}

fn parse_retention_days(value: &str) -> Result<u32, String> {
    let days = value
        .parse::<u32>()
        .map_err(|_| "retention must be an integer between 1 and 365".to_string())?;
    if !(1..=365).contains(&days) {
        return Err("retention must be between 1 and 365 days".into());
    }
    Ok(days)
}

fn parse_log_tail(value: &str) -> Result<usize, String> {
    let tail = value
        .parse::<usize>()
        .map_err(|_| "--tail must be an integer between 1 and 1000".to_string())?;
    if !(1..=1000).contains(&tail) {
        return Err("--tail must be between 1 and 1000".into());
    }
    Ok(tail)
}

fn read_app_logs(
    app_id: &str,
    tail: usize,
    catalog: &Catalog,
    state_path: &Path,
    executor: &mut dyn SystemExecutor,
) -> Result<String, String> {
    if !(1..=1000).contains(&tail) {
        return Err("--tail must be between 1 and 1000".into());
    }
    catalog
        .app(app_id)
        .ok_or_else(|| format!("unknown built-in app `{app_id}`"))?;
    let state = StateFile::load(state_path).map_err(|err| err.to_string())?;
    if !state
        .apps
        .get(app_id)
        .is_some_and(|installed| installed.app_id == app_id)
    {
        return Err(format!(
            "`{app_id}` is not recorded as installed; review `tuxup plan {app_id} --dry-run` before installing."
        ));
    }
    let compose_version = vec!["compose".to_string(), "version".to_string()];
    executor
        .capture_output("docker", &compose_version)
        .map_err(|_| {
            "Docker Compose is unavailable; review `tuxup docker install --dry-run` before installing Docker."
                .to_string()
        })?;
    let compose_file = format!("/opt/tuxup/apps/{app_id}/docker-compose.yml");
    let args = vec![
        "compose".to_string(),
        "-f".to_string(),
        compose_file,
        "logs".to_string(),
        "--no-color".to_string(),
        "--tail".to_string(),
        tail.to_string(),
    ];
    let output = executor.capture_output("docker", &args).map_err(|_| {
        format!("Could not read logs for `{app_id}`; verify Docker Compose and the installed app.")
    })?;
    String::from_utf8(output).map_err(|_| "Docker Compose logs were not valid UTF-8".into())
}

fn cmd_rollback(
    cli: &Cli,
    app_id: &str,
    dry_run: bool,
    executor: &mut dyn tuxup_core::SystemExecutor,
    state_path: &Path,
    os_override: Option<SupportedOs>,
) -> Result<(), String> {
    let lang = parse_lang(cli)?;
    let i18n = I18n::new(lang);
    let catalog = load_catalog(cli)?;
    let app = catalog
        .app(app_id)
        .ok_or_else(|| unknown_app_error(app_id, lang))?;
    let plan = uninstall_plan_for(&catalog, app_id).map_err(|err| err.to_string())?;

    let state_path = state_path.to_path_buf();
    let _state_lock = if dry_run {
        None
    } else {
        Some(StateLock::acquire(&state_path).map_err(|err| err.to_string())?)
    };
    let mut state = StateFile::load(&state_path).map_err(|err| err.to_string())?;
    ensure_managed(&state, app_id)?;

    let gate = gate_for(&catalog, app_id, dry_run, os_override)?;
    gate.check().map_err(|err| err.to_string())?;

    if !dry_run {
        let change_preview = preview(&plan, executor).map_err(|err| err.to_string())?;
        print_rollback_preview(&change_preview, app, &i18n, cli.json)?;
        if !cli.yes && !confirm(&i18n)? {
            println!("{}", i18n.t("cli.cancelled"));
            return Ok(());
        }
    }

    let report = if dry_run {
        apply(&plan, &mut MockExecutor::dry_run(), &gate)
    } else {
        apply(&plan, executor, &gate)
    }
    .map_err(|err| err.to_string())?;

    if !dry_run && report.status == ApplyStatus::Applied {
        state.remove_app(app_id);
        state.save(&state_path).map_err(|err| {
            format!(
                "uninstall changes were applied but saving state failed: {err}; manual recovery is required"
            )
        })?;
    }

    if cli.json {
        print_json(&report)?;
    } else {
        print_apply(&report, &i18n, "cli.rollback_header");
    }

    if is_failure_status(report.status) {
        return Err(report
            .error
            .unwrap_or_else(|| "uninstall failed".to_string()));
    }
    Ok(())
}

fn gate_for(
    catalog: &Catalog,
    app_id: &str,
    dry_run: bool,
    os_override: Option<SupportedOs>,
) -> Result<ExecutionGate, String> {
    let app = catalog
        .app(app_id)
        .ok_or_else(|| CatalogError::UnknownApp(app_id.to_string()).to_string())?;
    if dry_run || os_override.is_some() {
        let os =
            os_override.unwrap_or_else(|| detect_current().unwrap_or(SupportedOs::DebianBookworm));
        Ok(ExecutionGate::new(
            ExecutionGate::allow(os).os_info,
            app.supported_os.clone(),
        ))
    } else {
        ExecutionGate::detect(&app.supported_os).map_err(|err| err.to_string())
    }
}

fn ensure_managed(state: &StateFile, app_id: &str) -> Result<(), String> {
    match state.apps.get(app_id) {
        Some(record) if !record.steps.is_empty() => Ok(()),
        Some(_) => Err(format!(
            "refusing to roll back `{app_id}`: installed record has no applied steps"
        )),
        None => Err(format!(
            "refusing to roll back `{app_id}`: not managed by tuxup (no installed record)"
        )),
    }
}

fn is_failure_status(status: ApplyStatus) -> bool {
    !matches!(status, ApplyStatus::Applied | ApplyStatus::DryRun)
}

fn print_rollback_preview(
    change_preview: &ChangePreview,
    app: &App,
    i18n: &I18n,
    json: bool,
) -> Result<(), String> {
    if json {
        let payload = json!({
            "preview": change_preview,
            "volume_scope": app.volumes,
            "uninstall_actions": app.uninstall,
        });
        print_json(&payload)?;
    } else {
        print_preview(change_preview, i18n);
        if !app.volumes.is_empty() {
            println!("  data scope: {}", app.volumes.join(", "));
        }
    }
    Ok(())
}

fn cmd_mcp(cli: &Cli) -> Result<(), String> {
    let catalog = load_catalog(cli)?;
    let ctx = ServerContext::new(catalog, StateFile::default_path());
    tuxup_mcp::serve_stdio(&ctx).map_err(|err| format!("mcp server: {err}"))
}

fn cmd_tui(cli: &Cli) -> Result<(), String> {
    let lang = parse_lang(cli)?;
    let catalog = load_catalog(cli)?;
    tui::run(
        &catalog,
        lang,
        cli.advanced,
        cli.lang.is_none() && !config::has_saved_lang(),
    )
}

fn confirm(i18n: &I18n) -> Result<bool, String> {
    eprint!("{} ", i18n.t("cli.confirm"));
    let _ = io::stderr().flush();
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|err| format!("read confirmation: {err}"))?;
    Ok(matches!(
        line.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn print_json(value: &impl serde::Serialize) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|err| err.to_string())?;
    println!("{text}");
    Ok(())
}

fn print_preview(change_preview: &ChangePreview, i18n: &I18n) {
    println!(
        "{}: {} ({})",
        i18n.t("cli.plan_header"),
        change_preview.app_name,
        change_preview.plan_id
    );
    if change_preview.requires_sudo {
        println!("  [{}]", i18n.t("cli.sudo"));
    }
    if change_preview.steps.is_empty() {
        println!("  {}", i18n.t("cli.no_steps"));
    }
    for step in &change_preview.steps {
        let status = if step.satisfied {
            i18n.t("cli.satisfied")
        } else {
            i18n.t("cli.pending")
        };
        let sudo = if step.sudo {
            format!("[{}] ", i18n.t("cli.sudo"))
        } else {
            String::new()
        };
        println!("  - {} ({}) {sudo}{}", step.id, status, step.action);
        if let Some(rollback) = &step.rollback {
            println!("      rollback: {rollback}");
        }
    }
}

fn recorded_steps_for_apply(
    plan: &Plan,
    report: &ApplyReport,
    state: &StateFile,
) -> Option<Vec<String>> {
    if report.status != ApplyStatus::Applied {
        return None;
    }
    let executed: std::collections::BTreeSet<&str> =
        report.executed.iter().map(String::as_str).collect();
    let mutating_executed: Vec<String> = plan
        .steps
        .iter()
        .filter(|step| {
            step.reversibility() != StepReversibility::ReadOnly
                && executed.contains(step.id.as_str())
        })
        .map(|step| step.id.clone())
        .collect();
    if !mutating_executed.is_empty() {
        return Some(mutating_executed);
    }

    // A re-apply that only ran read-only guards (all mutations already
    // satisfied) must not replace a real install record with guard ids.
    if state.is_installed(&plan.app_id) {
        return None;
    }
    let mutating_plan: Vec<String> = plan
        .steps
        .iter()
        .filter(|step| step.reversibility() != StepReversibility::ReadOnly)
        .map(|step| step.id.clone())
        .collect();
    if mutating_plan.is_empty() {
        None
    } else {
        Some(mutating_plan)
    }
}

fn print_apply(report: &ApplyReport, i18n: &I18n, header_key: &str) {
    println!("{}: {}", i18n.t(header_key), report.app_id);
    if report.dry_run {
        println!("  [{}]", i18n.t("cli.dry_run"));
    }
    println!("  status: {:?}", report.status);
    if !report.executed.is_empty() {
        println!("  executed: {}", report.executed.join(", "));
    }
    if !report.skipped.is_empty() {
        println!(
            "  {}: {}",
            i18n.t("cli.satisfied"),
            report.skipped.join(", ")
        );
    }
    if !report.rolled_back.is_empty() {
        println!("  rolled_back: {}", report.rolled_back.join(", "));
    }
    for failure in &report.rollback_errors {
        println!(
            "  rollback error ({}): {}",
            failure.step_id, failure.message
        );
    }
    if let Some(err) = &report.error {
        println!("  error: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct SelfUpdateMock {
        calls: Cell<usize>,
    }
    impl tuxup_core::self_update::SelfUpdateBackend for SelfUpdateMock {
        fn fetch(&mut self, _: &str) -> Result<Vec<u8>, String> {
            self.calls.set(self.calls.get() + 1);
            Ok(Vec::new())
        }
        fn sha256(&mut self, _: &[u8]) -> Result<String, String> {
            self.calls.set(self.calls.get() + 1);
            Ok(String::new())
        }
        fn replace(&mut self, _: &Path, _: &[u8]) -> Result<(), String> {
            self.calls.set(self.calls.get() + 1);
            Ok(())
        }
    }

    fn parse(args: &[&str]) -> Cli {
        Cli::parse_from(std::iter::once("tuxup").chain(args.iter().copied()))
    }

    #[test]
    fn docker_only_apps_reject_host_mode_through_cli_routing() {
        let cli = Cli::try_parse_from(["tuxup", "plan", "tailscale", "--mode", "host"]).unwrap();
        let error = run_with_executor(
            cli,
            &mut MockExecutor::new(),
            Path::new("/tmp/tuxup-state-test.json"),
            Some(SupportedOs::DebianBookworm),
        )
        .unwrap_err();
        assert!(error.contains("supports Docker only"));
        let catalog = tuxup_catalog::builtin();
        let app = catalog.app("tailscale").unwrap();
        assert!(validate_mode(app, Some("docker")).is_ok());
        assert!(validate_mode(app, Some("host")).is_err());
    }

    #[test]
    fn custom_catalog_host_mode_fails_closed() {
        let catalog = tuxup_catalog::builtin();
        let mut app = catalog.app("tailscale").unwrap().clone();
        app.install_modes.push(tuxup_catalog::InstallMode::Host);
        assert!(validate_mode(&app, Some("host")).is_err());
    }

    #[test]
    fn cli_dry_run_with_docker_frontload_records_no_mutating_calls() {
        let cli =
            Cli::try_parse_from(["tuxup", "--json", "apply", "tailscale", "--dry-run"]).unwrap();
        let mut executor = MockExecutor::new();
        let state =
            std::env::temp_dir().join(format!("tuxup-cmd637-dry-run-{}.json", std::process::id()));
        run_with_executor(
            cli,
            &mut executor,
            &state,
            Some(SupportedOs::DebianBookworm),
        )
        .unwrap();
        assert!(
            executor.calls.iter().all(|call| !call.starts_with("run:")),
            "dry-run must not perform mutating executor calls: {:?}",
            executor.calls
        );
        let _ = std::fs::remove_file(state);
    }

    #[test]
    fn jellyfin_dry_run_keeps_host_unmodified() {
        let cli =
            Cli::try_parse_from(["tuxup", "--json", "apply", "jellyfin", "--dry-run"]).unwrap();
        let mut executor = MockExecutor::new();
        let state =
            std::env::temp_dir().join(format!("tuxup-jellyfin-dry-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&state);
        run_with_executor(
            cli,
            &mut executor,
            &state,
            Some(SupportedOs::DebianBookworm),
        )
        .unwrap();
        assert!(executor.calls.iter().all(|call| !call.starts_with("run:")));
        assert!(!state.exists());
    }

    #[test]
    fn docker_install_is_frontloaded_and_dry_run_has_zero_executor_writes() {
        let mut app_plan = Plan::new(
            "sample",
            "Sample",
            vec![tuxup_core::Step::new(
                "deploy-app",
                "Deploy app",
                tuxup_core::Action::Command {
                    program: "docker".into(),
                    args: vec!["compose".into(), "up".into()],
                    sudo: false,
                },
                tuxup_core::IdempotencyCheck::Always,
            )],
        );
        let docker_plan =
            build_docker_install_plan(&DockerConfig::default(), SupportedOs::DebianBookworm)
                .unwrap();
        prepend_docker_install(&mut app_plan, docker_plan, "Install Docker first");
        assert_eq!(app_plan.steps.first().unwrap().id, "docker-install-engine");
        assert_eq!(app_plan.steps.last().unwrap().id, "deploy-app");
        assert!(app_plan
            .steps
            .first()
            .unwrap()
            .description
            .contains("Install Docker first"));
        let gate = ExecutionGate::new(
            tuxup_core::OsInfo {
                id: "debian".into(),
                version_id: "12".into(),
                pretty_name: "Debian 12".into(),
            },
            vec!["debian-12".into()],
        );
        let mut executor = MockExecutor::dry_run();
        let report = apply(&app_plan, &mut executor, &gate).unwrap();
        assert_eq!(report.status, ApplyStatus::DryRun);
        assert!(
            executor.calls.is_empty(),
            "dry-run must not invoke the executor"
        );
    }

    #[test]
    fn list_json_has_catalog_metadata_and_parses() {
        let catalog = tuxup_catalog::builtin();
        let value = catalog_json_payload(&catalog, Lang::En, &visible_apps(&catalog, Lang::En));
        let parsed: Value = serde_json::from_str(&value.to_string()).unwrap();
        assert!(parsed["apps"].is_array());
        let app = &parsed["apps"][0];
        for field in [
            "id",
            "name",
            "category",
            "recommended_memory_mb",
            "supported_os",
        ] {
            assert!(app.get(field).is_some(), "missing {field}");
        }
        assert_eq!(app["recommended_memory_mb"], app["ram_mib"]);
        assert!(parsed["categories"].is_array());
    }

    #[test]
    fn status_json_has_host_installed_and_proxy_state() {
        let state = StateFile::default();
        let value = status_json_payload(
            &state,
            Path::new("/tmp/state.json"),
            &Ok(SupportedOs::UbuntuNoble),
        );
        let parsed: Value = serde_json::from_str(&value.to_string()).unwrap();
        assert_eq!(parsed["host"]["detected_os"]["id"], "ubuntu-24.04");
        assert!(parsed["host"]["supported_os"].is_array());
        assert!(parsed["installed_apps"].is_array());
        assert!(parsed["proxy"].get("engine").is_some());
    }

    #[test]
    fn self_update_check_json_schema_covers_up_to_date_and_update_available() {
        for version in ["1.2.4", "1.2.5"] {
            let cli = parse(&["--json", "self-update", "--check", "--version", version]);
            let (check, dry_run, selected) = match cli.command.as_ref().unwrap() {
                Commands::SelfUpdate {
                    check,
                    dry_run,
                    version,
                } => (*check, *dry_run, version.as_deref()),
                _ => panic!("expected self-update"),
            };
            let mut backend = SelfUpdateMock {
                calls: Cell::new(0),
            };
            let result = cmd_self_update(&cli, check, dry_run, selected, &mut backend).unwrap();
            let parsed: Value = serde_json::from_str(&result.to_string()).unwrap();
            for field in [
                "current_version",
                "latest_version",
                "update_available",
                "asset_name",
                "dry_run",
                "check_only",
                "writes",
            ] {
                assert!(parsed.get(field).is_some(), "missing {field}");
            }
            assert_eq!(parsed["latest_version"], version);
            assert_eq!(parsed["update_available"], version == "1.2.5");
            assert_eq!(parsed["dry_run"], false);
            assert_eq!(parsed["check_only"], true);
            assert_eq!(parsed["writes"], false);
            assert_eq!(backend.calls.get(), 0);
        }
        let error: Value =
            serde_json::from_str(&self_update_error_json("offline").to_string()).unwrap();
        assert_eq!(error["error"], "offline");
        assert_eq!(error["check_only"], true);
        assert_eq!(error["writes"], false);
    }

    #[test]
    fn self_update_check_and_dry_run_are_read_only_with_json_writes_false() {
        for args in [
            vec![
                "--json",
                "--lang",
                "en",
                "self-update",
                "--version",
                "1.2.3",
                "--check",
            ],
            vec![
                "--json",
                "--lang",
                "en",
                "self-update",
                "--version",
                "1.2.3",
                "--dry-run",
            ],
        ] {
            let cli = parse(&args);
            let (check, dry_run) = match cli.command.as_ref().unwrap() {
                Commands::SelfUpdate { check, dry_run, .. } => (*check, *dry_run),
                _ => panic!("expected self-update"),
            };
            let mut backend = SelfUpdateMock {
                calls: Cell::new(0),
            };
            let result =
                cmd_self_update(&cli, check, dry_run, Some("1.2.3"), &mut backend).unwrap();
            assert_eq!(backend.calls.get(), 0);
            assert_eq!(result["writes"], false);
        }
    }

    #[test]
    fn language_priority_and_hints_preserve_original_errors() {
        assert_eq!(resolve_lang(Some("en"), Lang::Zh).unwrap(), Lang::En);
        assert_eq!(resolve_lang(None, Lang::Zh).unwrap(), Lang::Zh);
        assert_eq!(resolve_lang(None, Lang::En).unwrap(), Lang::En);
        assert_eq!(resolve_lang(Some("ja"), Lang::Zh).unwrap(), Lang::Ja);
        for lang in [Lang::En, Lang::Ja, Lang::Zh] {
            let message = hint_error("confirmation required", lang, "cli.hint.confirm");
            assert!(message.contains("confirmation required"));
            assert!(message.contains(I18n::new(lang).t("cli.hint.confirm")));
            let unknown = unknown_app_error("missing-id", lang);
            assert!(unknown.contains("unknown app `missing-id`"));
            assert!(unknown.contains("tuxup list"));
            let original = "operation failed: Permission denied";
            let permission = permission_hint(original.into(), lang);
            assert!(permission.contains(original));
            assert!(permission.contains("tuxup"));
        }
    }

    #[test]
    fn authorized_keys_explicit_path_wins_without_filesystem_checks() {
        let explicit = PathBuf::from("/custom/keys");
        let result = resolve_authorized_keys_path(
            Some(explicit.clone()),
            Some("operator".into()),
            Some(PathBuf::from("/home/operator")),
            Some(PathBuf::from("/home/other")),
            |_| false,
        );
        assert_eq!(result, explicit);
    }

    #[test]
    fn authorized_keys_prefers_existing_sudo_user_path() {
        let sudo_keys = PathBuf::from("/home/operator/.ssh/authorized_keys");
        let result = resolve_authorized_keys_path(
            None,
            Some("operator".into()),
            Some(PathBuf::from("/home/operator")),
            Some(PathBuf::from("/root")),
            |path| path == sudo_keys,
        );
        assert_eq!(result, sudo_keys);
    }

    #[test]
    fn authorized_keys_uses_home_then_root_fallback() {
        let home_keys = PathBuf::from("/home/local/.ssh/authorized_keys");
        let home_result = resolve_authorized_keys_path(
            None,
            None,
            None,
            Some(PathBuf::from("/home/local")),
            |path| path == home_keys,
        );
        assert_eq!(home_result, home_keys);

        let root_keys = PathBuf::from("/root/.ssh/authorized_keys");
        let fallback = resolve_authorized_keys_path(
            None,
            Some("operator".into()),
            Some(PathBuf::from("/home/operator")),
            Some(PathBuf::from("/home/local")),
            |_| false,
        );
        assert_eq!(fallback, root_keys);
    }

    #[test]
    fn parses_global_flags_and_subcommand() {
        let cli = parse(&["--lang", "zh", "--catalog", "custom.toml", "--json", "list"]);
        assert_eq!(cli.lang.as_deref(), Some("zh"));
        assert_eq!(cli.catalog.as_deref(), Some("custom.toml"));
        assert!(cli.json);
        assert!(matches!(cli.command, Some(Commands::List)));
        let advanced = parse(&["--advanced"]);
        assert!(advanced.advanced);
    }

    #[test]
    fn doctor_json_localizes_remediation_and_omits_it_for_pass() {
        let i18n = I18n::new(Lang::En);
        let passing = tuxup_core::doctor::DoctorCheck {
            id: "docker".into(),
            status: tuxup_core::doctor::DoctorStatus::Pass,
            summary: "ready".into(),
            hint: None,
            remediation: None,
        };
        let pass_json = localized_doctor_check(&passing, &i18n, "pass");
        assert!(pass_json.get("remediation").is_none());
        let warning = tuxup_core::doctor::DoctorCheck {
            status: tuxup_core::doctor::DoctorStatus::Warn,
            hint: Some("Docker unavailable".into()),
            remediation: Some("Review plan".into()),
            ..passing
        };
        let warn_json = localized_doctor_check(&warning, &i18n, "warn");
        assert_eq!(
            warn_json["remediation"],
            i18n.t("doctor.docker.remediation")
        );
    }

    #[test]
    fn doctor_exit_status_fails_only_for_failed_checks() {
        use tuxup_core::doctor::DoctorStatus;
        assert!(doctor_exit_result(DoctorStatus::Pass).is_ok());
        assert!(doctor_exit_result(DoctorStatus::Warn).is_ok());
        assert!(doctor_exit_result(DoctorStatus::Fail).is_err());
    }

    #[test]
    fn doctor_cli_flags_and_localized_strings_are_available() {
        for lang in ["en", "ja", "zh"] {
            let cli = parse(&["--lang", lang, "--json", "doctor"]);
            assert!(matches!(cli.command, Some(Commands::Doctor)));
            assert!(cli.json);
            let i18n = I18n::new(Lang::parse(lang).unwrap());
            assert_ne!(i18n.t("doctor.os.pass"), "doctor.os.pass");
            assert_ne!(i18n.t("doctor.docker.hint"), "doctor.docker.hint");
        }
    }

    #[test]
    fn no_subcommand_defaults_to_tui() {
        let cli = parse(&[]);
        assert!(cli.command.is_none());
        assert_eq!(cli.lang, None);
    }

    #[test]
    fn parses_apply_dry_run_and_yes() {
        let cli = parse(&["--yes", "apply", "navidrome", "--dry-run"]);
        assert!(cli.yes);
        match cli.command {
            Some(Commands::Apply { app, dry_run, .. }) => {
                assert_eq!(app, "navidrome");
                assert!(dry_run);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn explicit_adguard_local_dns_command_is_dry_run_capable() {
        let cli = parse(&["adguard-dns", "--enable-local", "--dry-run"]);
        assert!(matches!(
            cli.command,
            Some(Commands::AdguardDns {
                enable_local: true,
                dry_run: true
            })
        ));
        let mut executor = MockExecutor::dry_run();
        assert!(cmd_adguard_dns(&cli, true, true, &mut executor).is_ok());
        assert!(cmd_adguard_dns(&cli, false, true, &mut executor).is_err());
    }

    #[test]
    fn parses_rollback_dry_run() {
        let cli = parse(&["rollback", "caddy", "--dry-run"]);
        match cli.command {
            Some(Commands::Rollback { app, dry_run }) => {
                assert_eq!(app, "caddy");
                assert!(dry_run);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn proxy_plan_rejects_an_engine_conflict_with_persisted_state() {
        assert!(build_proxy_engine_plan_with_installed(
            &ProxyEngineConfig {
                engine: ProxyEngine::Nginx,
                ..Default::default()
            },
            Some(ProxyEngine::Caddy)
        )
        .is_err());
    }

    #[test]
    fn proxy_plan_app_id_records_and_persists_primary_engine() {
        let plan = Plan::new("proxy-engine-nginx", "Install Nginx", Vec::new());
        assert_eq!(plan.id, "plan-proxy-engine-nginx");
        let mut state = StateFile::new();
        state.proxy_engine = proxy_engine_from_plan_app_id(&plan.app_id);
        let path =
            std::env::temp_dir().join(format!("tuxup-state-proxy-{}.json", std::process::id()));
        state.save(&path).unwrap();
        assert_eq!(
            StateFile::load(&path).unwrap().proxy_engine,
            Some(ProxyEngine::Nginx)
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn parses_wordpress_multisite_opt_in_for_plan_and_apply() {
        let plan = parse(&[
            "plan",
            "wordpress",
            "--multisite",
            "--domain",
            "site.example",
        ]);
        assert!(
            matches!(plan.command, Some(Commands::Plan { multisite: true, domain: Some(domain), .. }) if domain == "site.example")
        );
        let apply = parse(&[
            "apply",
            "wordpress",
            "--multisite",
            "--domain",
            "site.example",
            "--dry-run",
        ]);
        assert!(matches!(
            apply.command,
            Some(Commands::Apply {
                multisite: true,
                dry_run: true,
                ..
            })
        ));
        let missing_domain = parse(&["plan", "wordpress", "--multisite"]);
        assert!(matches!(
            missing_domain.command,
            Some(Commands::Plan {
                multisite: true,
                domain: None,
                ..
            })
        ));
    }

    #[test]
    fn jellyfin_plan_accepts_media_proxy_choice() {
        let cli = parse(&[
            "plan",
            "jellyfin",
            "--proxy-domain",
            "media.example",
            "--proxy-choice",
            "3",
        ]);
        assert!(matches!(
            cli.command,
            Some(Commands::Plan { proxy_domain: Some(domain), proxy_choice, .. })
                if domain == "media.example" && proxy_choice == "3"
        ));
        let options = MediaProxyOptions {
            domain: Some("media.example".into()),
            choice: "3".into(),
            ..Default::default()
        };
        let catalog = tuxup_catalog::builtin();
        let plan = build_app_plan(
            catalog.app("jellyfin").unwrap(),
            &[],
            None,
            false,
            None,
            &options,
        )
        .unwrap();
        assert!(plan.steps.iter().any(|step| step.id == "proxy-site-write"));
    }

    #[test]
    fn phase_one_apps_have_proxy_site_steps() {
        let catalog = tuxup_catalog::builtin();
        let options = MediaProxyOptions {
            domain: Some("app.example".into()),
            choice: "1".into(),
            email: Some("operator@example.invalid".into()),
            ..Default::default()
        };
        for id in [
            "jellyfin",
            "vaultwarden",
            "uptime-kuma",
            "ghost",
            "umami",
            "n8n",
            "halo",
            "immich",
            "adguard-home",
        ] {
            let plan = build_app_plan(catalog.app(id).unwrap(), &[], None, false, None, &options)
                .unwrap_or_else(|error| panic!("{id}: {error}"));
            assert!(
                plan.steps.iter().any(|step| step.id == "proxy-site-write"),
                "{id} must include the ACME proxy-site write step"
            );
        }
        let wordpress = build_app_plan(
            catalog.app("wordpress").unwrap(),
            &[],
            None,
            false,
            Some("app.example"),
            &MediaProxyOptions::default(),
        )
        .unwrap();
        assert!(wordpress
            .steps
            .iter()
            .any(|step| step.id == "proxy-site-write"));
    }

    #[test]
    fn vaultwarden_proxy_rejects_http_only_mode() {
        let catalog = tuxup_catalog::builtin();
        let options = MediaProxyOptions {
            domain: Some("vault.example".into()),
            choice: "3".into(),
            ..Default::default()
        };
        let error = build_app_plan(
            catalog.app("vaultwarden").unwrap(),
            &[],
            None,
            false,
            None,
            &options,
        )
        .unwrap_err();
        assert_eq!(
            error,
            "Vaultwarden requires HTTPS; HTTP-only proxy mode is not allowed"
        );
    }

    #[test]
    fn preset_proxy_plans_select_websocket_profile_and_ghost_https_url() {
        let catalog = tuxup_catalog::builtin();
        let options = MediaProxyOptions {
            domain: Some("app.example".into()),
            choice: "1".into(),
            ..Default::default()
        };
        let uptime = build_app_plan(
            catalog.app("uptime-kuma").unwrap(),
            &[],
            None,
            false,
            None,
            &options,
        )
        .unwrap();
        assert!(uptime.steps.iter().any(|step| {
            matches!(&step.action, tuxup_core::Action::WriteFile { contents, .. }
                if contents.contains("reverse_proxy localhost:3001")
                    && contents.contains("Upgrade {http.request.header.Upgrade}"))
        }));

        let vaultwarden = build_app_plan(
            catalog.app("vaultwarden").unwrap(),
            &[],
            None,
            false,
            None,
            &options,
        )
        .unwrap();
        assert!(vaultwarden.steps.iter().any(|step| {
            matches!(&step.action, tuxup_core::Action::WriteFile { contents, .. }
                if contents.contains("reverse_proxy localhost:8222")
                    && contents.contains("Upgrade {http.request.header.Upgrade}"))
        }));

        let ghost = build_app_plan(
            catalog.app("ghost").unwrap(),
            &[],
            None,
            false,
            None,
            &options,
        )
        .unwrap();
        assert!(ghost.steps.iter().any(|step| {
            matches!(&step.action, tuxup_core::Action::WriteFile { contents, .. }
                if contents.contains("url: \"https://app.example\""))
        }));
    }

    #[test]
    fn maintenance_commands_parse_and_bound_retention() {
        let mailer = parse(&[
            "wp",
            "configure-mailer",
            "--provider",
            "smtp",
            "--smtp-host",
            "mail.example",
        ]);
        assert!(
            matches!(mailer.command, Some(Commands::Wp { action: WpAction::Mailer { provider, .. } }) if provider == "smtp")
        );
        let turnstile = parse(&[
            "wp",
            "configure-turnstile",
            "--site-key",
            "public123",
            "--secret-key",
            "secret123",
            "--dry-run",
        ]);
        assert!(matches!(
            turnstile.command,
            Some(Commands::Wp {
                action: WpAction::Turnstile { dry_run: true, .. }
            })
        ));
        assert!(parse_retention_days("7").is_ok());
        assert!(parse_retention_days("0").is_err());
        assert!(parse_retention_days("366").is_err());
        assert!(parse_retention_days("7d").is_err());
    }

    #[test]
    fn parses_info_json_and_language_flags() {
        for lang in ["en", "ja", "zh"] {
            let cli = parse(&["--json", "--lang", lang, "info", "wordpress"]);
            assert!(cli.json);
            assert_eq!(cli.lang.as_deref(), Some(lang));
            assert!(matches!(cli.command, Some(Commands::Info { app }) if app == "wordpress"));
        }
    }

    #[test]
    fn proxy_pem_errors_are_localized_instead_of_exposing_translation_keys() {
        let i18n = I18n::new(Lang::En);
        let message = localized_proxy_error(
            tuxup_core::CoreError::State("proxy.tls.cert_error".into()),
            &i18n,
        );
        assert_ne!(message, "proxy.tls.cert_error");
        assert!(message.contains("certificate PEM is invalid"));
    }

    #[test]
    fn parses_proxy_options_and_engine_specific_remove() {
        let add = parse(&[
            "proxy",
            "add",
            "--domain",
            "site.example.com",
            "--upstream",
            "localhost:8080",
            "--proxy",
            "nginx",
            "--ssl",
            "cloudflare-origin",
            "--cert-path",
            "/tmp/cert.pem",
            "--key-path",
            "/tmp/key.pem",
        ]);
        assert!(
            matches!(add.command, Some(Commands::Proxy { action: ProxyAction::Add { proxy, ssl, cert_path: Some(_), key_path: Some(_), .. } }) if proxy == "nginx" && ssl == "cloudflare-origin")
        );
        let tls_none = parse(&[
            "proxy",
            "add",
            "--domain",
            "site.example.invalid",
            "--upstream",
            "localhost:8080",
            "--tls",
            "none",
            "--profile",
            "media-streaming",
            "--dry-run",
        ]);
        assert!(
            matches!(tls_none.command, Some(Commands::Proxy { action: ProxyAction::Add { tls: Some(tls), profile, dry_run: true, .. } }) if tls == "none" && profile == "media-streaming")
        );
        let remove = parse(&[
            "proxy",
            "remove",
            "--domain",
            "site.example.com",
            "--proxy",
            "ols",
        ]);
        assert!(
            matches!(remove.command, Some(Commands::Proxy { action: ProxyAction::Remove { proxy, .. } }) if proxy.as_deref() == Some("ols"))
        );
    }

    #[test]
    fn noninteractive_cli_runs_subcommands_with_mock_executor_and_isolated_state() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let catalog_path = root.join("../tuxup-catalog/catalog/builtin.toml");
        let temp = std::env::temp_dir().join(format!("tuxup-cli-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let state_path = temp.join("state.json");
        let mut state = StateFile::new();
        state
            .record_app(
                "navidrome",
                "plan-navidrome",
                vec!["install-navidrome".into()],
            )
            .unwrap();
        state.save(&state_path).unwrap();
        let cert = temp.join("origin.crt");
        let key = temp.join("origin.key");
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
        let common = [
            "--json".to_string(),
            "--lang".to_string(),
            "zh".to_string(),
            "--catalog".to_string(),
            catalog_path.to_string_lossy().into_owned(),
        ];
        let commands: Vec<Vec<String>> = vec![
            vec!["list".into()],
            vec!["info".into(), "wordpress".into()],
            vec![
                "plan".into(),
                "wordpress".into(),
                "--multisite".into(),
                "--domain".into(),
                "site.example.invalid".into(),
            ],
            vec![
                "apply".into(),
                "navidrome".into(),
                "--yes".into(),
                "--dry-run".into(),
            ],
            vec!["status".into()],
            vec!["rollback".into(), "navidrome".into(), "--dry-run".into()],
            vec!["harden".into(), "--dry-run".into()],
            vec!["docker".into(), "install".into(), "--dry-run".into()],
            vec![
                "proxy".into(),
                "add".into(),
                "--domain".into(),
                "svc.example.invalid".into(),
                "--email".into(),
                "operator@example.invalid".into(),
                "--upstream".into(),
                "localhost:8080".into(),
                "--proxy".into(),
                "nginx".into(),
                "--ssl".into(),
                "acme".into(),
                "--dry-run".into(),
            ],
            vec![
                "proxy".into(),
                "add".into(),
                "--domain".into(),
                "svc.example.invalid".into(),
                "--upstream".into(),
                "localhost:8080".into(),
                "--tls".into(),
                "cf-origin".into(),
                "--cf-origin-cert".into(),
                cert.to_string_lossy().into_owned(),
                "--cf-origin-key".into(),
                key.to_string_lossy().into_owned(),
                "--dry-run".into(),
            ],
            vec!["backup".into(), "--dry-run".into()],
            vec![
                "restore".into(),
                "--archive".into(),
                "snapshot.tar.gz".into(),
                "--sha256".into(),
                "a".repeat(64),
                "--dry-run".into(),
            ],
        ];
        for command in commands {
            let is_cf_dry_run = command.iter().any(|arg| arg == "cf-origin")
                && command.iter().any(|arg| arg == "--dry-run");
            let args: Vec<String> = common.iter().cloned().chain(command).collect();
            let cli =
                Cli::try_parse_from(std::iter::once("tuxup".to_string()).chain(args)).unwrap();
            let mut executor = MockExecutor::new();
            run_with_executor(
                cli,
                &mut executor,
                &state_path,
                Some(SupportedOs::DebianBookworm),
            )
            .unwrap();
            if is_cf_dry_run {
                assert!(executor.executed.is_empty());
                assert!(executor.captured_commands.is_empty());
            }
        }
        for command in [vec!["harden", "--yes"], vec!["docker", "install", "--yes"]] {
            let args: Vec<String> = common
                .iter()
                .cloned()
                .chain(command.into_iter().map(str::to_string))
                .collect();
            let cli =
                Cli::try_parse_from(std::iter::once("tuxup".to_string()).chain(args)).unwrap();
            run_with_executor(
                cli,
                &mut MockExecutor::new(),
                &state_path,
                Some(SupportedOs::DebianBookworm),
            )
            .unwrap();
        }
        let app_catalog = load_catalog(&parse(&["list"])).unwrap();
        let app_plan = tuxup_catalog::build_compose_plan_with_deployment_option(
            app_catalog.app("navidrome").unwrap(),
            &[],
            &[],
            None,
            None,
        )
        .unwrap();
        let verify_checks = app_plan
            .steps
            .iter()
            .filter(|step| step.read_only && step.retry.is_some())
            .map(|step| step.id.clone());
        let mut executor = MockExecutor::with_satisfied(verify_checks);
        let cli = Cli::try_parse_from(["tuxup", "--yes", "--json", "apply", "navidrome"]).unwrap();
        run_with_executor(
            cli,
            &mut executor,
            &state_path,
            Some(SupportedOs::DebianBookworm),
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn noninteractive_command_surface_accepts_all_expected_subcommands_and_flags() {
        let cases: &[&[&str]] = &[
            &["--json", "--lang", "zh", "list"],
            &["--catalog", "catalog.toml", "info", "wordpress"],
            &[
                "plan",
                "wordpress",
                "--multisite",
                "--domain",
                "site.example",
            ],
            &["--yes", "apply", "wordpress", "--dry-run"],
            &["status"],
            &["logs", "jellyfin"],
            &["logs", "jellyfin", "--tail", "5"],
            &["rollback", "wordpress", "--dry-run"],
            &["harden", "--dry-run"],
            &["docker", "install", "--dry-run"],
            &[
                "proxy",
                "add",
                "--domain",
                "site.example",
                "--upstream",
                "localhost:8080",
                "--proxy",
                "nginx",
                "--ssl",
                "cloudflare-origin",
                "--dry-run",
            ],
            &["backup", "--dry-run"],
            &[
                "restore",
                "--archive",
                "snapshot.tar.gz",
                "--sha256",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "--dry-run",
            ],
        ];
        for args in cases {
            assert!(parse(args).command.is_some(), "failed args: {args:?}");
        }
    }

    #[test]
    fn logs_rejects_invalid_tail_and_unknown_apps_without_executor_calls() {
        let catalog = tuxup_catalog::load_builtin().unwrap();
        let state_path = Path::new("/path/that/does/not/exist");
        let mut executor = MockExecutor::new();
        assert!(
            read_app_logs("jellyfin", 0, &catalog, state_path, &mut executor)
                .unwrap_err()
                .contains("between 1 and 1000")
        );
        assert!(
            read_app_logs("jellyfin", 1001, &catalog, state_path, &mut executor)
                .unwrap_err()
                .contains("between 1 and 1000")
        );
        assert!(read_app_logs(
            "not-a-built-in-app",
            100,
            &catalog,
            state_path,
            &mut executor
        )
        .unwrap_err()
        .contains("unknown built-in app"));
        assert!(executor.captured_commands.is_empty());
        assert!(Cli::try_parse_from(["tuxup", "logs", "jellyfin", "--tail", "0"]).is_err());
        assert!(Cli::try_parse_from(["tuxup", "logs", "jellyfin", "--tail", "1001"]).is_err());
    }

    #[test]
    fn logs_uses_argv_read_only_and_reports_missing_docker_or_uninstalled_app() {
        let catalog = tuxup_catalog::load_builtin().unwrap();
        let path =
            std::env::temp_dir().join(format!("tuxup-logs-state-{}.json", std::process::id()));
        let mut state = StateFile::default();
        state.apps.insert(
            "jellyfin".into(),
            tuxup_core::InstalledApp {
                app_id: "jellyfin".into(),
                plan_id: "jellyfin-plan".into(),
                steps: vec!["compose-up".into()],
                installed_at_unix: 0,
            },
        );
        std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        let mut executor = MockExecutor::new().with_capture_results([
            Ok(b"Docker Compose version".to_vec()),
            Ok(b"service | ready\n".to_vec()),
        ]);
        assert_eq!(
            read_app_logs("jellyfin", 5, &catalog, &path, &mut executor).unwrap(),
            "service | ready\n"
        );
        assert_eq!(executor.captured_commands.len(), 2);
        assert_eq!(
            executor.captured_commands[0],
            ("docker".into(), vec!["compose".into(), "version".into()])
        );
        assert_eq!(executor.captured_commands[1].0, "docker");
        assert_eq!(
            executor.captured_commands[1].1,
            vec![
                "compose",
                "-f",
                "/opt/tuxup/apps/jellyfin/docker-compose.yml",
                "logs",
                "--no-color",
                "--tail",
                "5"
            ]
        );
        let mut missing = MockExecutor::new().with_capture_results([Err("docker missing".into())]);
        let error = read_app_logs("jellyfin", 100, &catalog, &path, &mut missing).unwrap_err();
        assert!(error.contains("Docker Compose is unavailable"));
        let _ = std::fs::remove_file(&path);

        let mut empty_executor = MockExecutor::new();
        let error = read_app_logs(
            "jellyfin",
            100,
            &catalog,
            Path::new("/missing"),
            &mut empty_executor,
        )
        .unwrap_err();
        assert!(error.contains("not recorded as installed"));
        assert!(empty_executor.captured_commands.is_empty());
    }

    #[test]
    fn rejects_unknown_language() {
        let cli = parse(&["--lang", "fr", "list"]);
        assert!(parse_lang(&cli).is_err());
    }

    #[test]
    fn loads_builtin_and_external_catalogs() {
        let builtin_cli = parse(&["list"]);
        assert!(load_catalog(&builtin_cli)
            .unwrap()
            .app("tailscale")
            .is_some());

        let cli = parse(&["--catalog", "https://example.com/catalog.toml", "list"]);
        assert!(load_catalog(&cli).is_err());
    }

    #[test]
    fn consecutive_apply_preserves_existing_installed_record() {
        use tuxup_core::{ExecutionGate, MockExecutor, OsInfo};

        let catalog = tuxup_catalog::builtin();
        let plan = tuxup_catalog::plan_for(&catalog, "wordpress").unwrap();
        let app = catalog.app("wordpress").unwrap();
        let gate = ExecutionGate::new(
            OsInfo {
                id: "debian".to_string(),
                version_id: "12".to_string(),
                pretty_name: "Debian 12".to_string(),
            },
            app.supported_os.clone(),
        );
        let verify_checks = plan
            .steps
            .iter()
            .filter(|step| step.read_only && step.retry.is_some())
            .map(|step| step.id.clone());
        let mut executor = MockExecutor::with_satisfied(verify_checks);
        let mut state = StateFile::new();

        let first = apply(&plan, &mut executor, &gate).unwrap();
        assert_eq!(first.status, ApplyStatus::Applied);
        let recorded = recorded_steps_for_apply(&plan, &first, &state).unwrap();
        assert_eq!(recorded, vec!["install-wordpress".to_string()]);
        assert!(recorded.iter().all(|step| !step.starts_with("guard-")));
        state
            .record_app(plan.app_id.clone(), plan.id.clone(), recorded)
            .unwrap();
        let installed_record = state.apps.get("wordpress").unwrap().clone();

        let second = apply(&plan, &mut executor, &gate).unwrap();
        assert_eq!(second.status, ApplyStatus::Applied);
        assert_eq!(second.executed, vec!["guard-wordpress".to_string()]);
        assert_eq!(recorded_steps_for_apply(&plan, &second, &state), None);
        assert_eq!(state.apps.get("wordpress"), Some(&installed_record));
        assert_eq!(
            installed_record.steps,
            vec!["install-wordpress".to_string()]
        );
    }

    #[test]
    fn unmanaged_apps_cannot_be_rolled_back() {
        let state = StateFile::new();
        let err = ensure_managed(&state, "caddy").unwrap_err();
        assert!(err.contains("not managed"), "{err}");

        let mut managed = StateFile::new();
        managed
            .record_app("caddy", "plan-caddy", vec!["install-caddy".into()])
            .unwrap();
        assert!(ensure_managed(&managed, "caddy").is_ok());

        let mut empty_record = StateFile::new();
        empty_record.apps.insert(
            "caddy".to_string(),
            tuxup_core::InstalledApp {
                app_id: "caddy".to_string(),
                plan_id: "plan-caddy".to_string(),
                steps: Vec::new(),
                installed_at_unix: 0,
            },
        );
        let err = ensure_managed(&empty_record, "caddy").unwrap_err();
        assert!(err.contains("no applied steps"), "{err}");
    }

    #[test]
    fn gate_for_unknown_app_fails() {
        let catalog = tuxup_catalog::builtin();
        assert!(gate_for(&catalog, "does-not-exist", false, None).is_err());
    }

    #[test]
    fn failure_statuses_are_not_successes() {
        assert!(!is_failure_status(ApplyStatus::Applied));
        assert!(!is_failure_status(ApplyStatus::DryRun));
        assert!(is_failure_status(ApplyStatus::RolledBack));
        assert!(is_failure_status(ApplyStatus::PartiallyRolledBack));
        assert!(is_failure_status(ApplyStatus::RollbackFailed));
        assert!(is_failure_status(ApplyStatus::Failed));
    }
}
