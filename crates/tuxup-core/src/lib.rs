#![forbid(unsafe_code)]
//! Core primitives for tuxup: OS gating, the deterministic transaction engine,
//! replaceable system execution and persisted state.

/// Strict shared validation for optional public documentation links.
pub fn is_valid_https_url(url: &str) -> bool {
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !host.is_empty()
        && host != ":"
        && !host.starts_with(':')
        && !host.ends_with(':')
        && !host.contains(':')
}

pub mod action;
pub mod backup;
pub mod docker;
pub mod doctor;
pub mod error;
pub mod executor;
pub mod harden;
pub mod jellyfin;
pub mod os;
pub mod plan;
pub mod preflight;
pub mod proxy;
pub mod proxy_engine;
pub mod self_update;
pub mod state;
pub mod transaction;
pub mod wordpress;

pub use action::{
    Action, IdempotencyCheck, Step, StepReversibility, VerifyRetry, VERIFY_RETRY_MAX_ATTEMPTS,
};
pub use backup::{build_backup_plan, build_restore_plan, BackupConfig};
pub use docker::{build_docker_install_plan, build_docker_uninstall_plan, DockerConfig};
pub use error::{CoreError, ExecutorError};
pub use executor::{LocalExecutor, MockExecutor, SystemExecutor};
pub use harden::{build_harden_plan, HardenConfig};
pub use jellyfin::{
    build_jellyfin_preset_plan, render_compose_service as render_jellyfin_compose_service,
    render_network_config as render_jellyfin_network_config,
    render_system_config as render_jellyfin_system_config, JELLYFIN_MEMORY_LIMIT_MIB,
};
pub use os::{detect_current, ExecutionGate, OsInfo, SupportedOs};
pub use plan::{ChangePreview, Plan, StepPreview};
pub use proxy::{build_proxy_remove_plan, build_proxy_site_plan, ProxySiteConfig};
pub use proxy_engine::{
    build_proxy_engine_plan, build_proxy_engine_plan_with_installed,
    build_proxy_engine_remove_plan, ensure_engine_compatible, validate_cloudflare_pem,
    validate_cloudflare_pem_typed, PemValidationError, ProxyEngine, ProxyEngineConfig,
    ProxyProfile, SslMode, TlsMode, CLOUDFLARE_CIDRS,
};
pub use state::{InstalledApp, StateFile, StateLock};
pub use transaction::{
    apply, preview, rollback, verify, ApplyReport, ApplyStatus, RollbackReport, RollbackStatus,
    StepFailure, VerifyCheck, VerifyReport,
};
pub use wordpress::{
    mu_plugin_templates, render_compose_services, render_cron_line, render_systemd_service,
    render_systemd_timer, render_wp_config_defines, wordpress_backup_config, WordPressConfig,
    WordPressPostConfig, MU_PLUGIN_DIR, WORDPRESS_BACKUP_RETENTION_DAYS, WP_CONFIG_MODE,
};
