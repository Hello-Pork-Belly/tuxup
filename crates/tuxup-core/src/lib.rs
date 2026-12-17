#![forbid(unsafe_code)]
//! Core primitives for tuxup: OS gating, the deterministic transaction engine,
//! replaceable system execution and persisted state.

pub mod action;
pub mod backup;
pub mod docker;
pub mod error;
pub mod executor;
pub mod harden;
pub mod os;
pub mod plan;
pub mod proxy;
pub mod proxy_engine;
pub mod state;
pub mod transaction;

pub use action::{
    Action, IdempotencyCheck, Step, StepReversibility, VerifyRetry, VERIFY_RETRY_MAX_ATTEMPTS,
};
pub use backup::{build_backup_plan, build_restore_plan, BackupConfig};
pub use docker::{build_docker_install_plan, build_docker_uninstall_plan, DockerConfig};
pub use error::{CoreError, ExecutorError};
pub use executor::{LocalExecutor, MockExecutor, SystemExecutor};
pub use harden::{build_harden_plan, HardenConfig};
pub use os::{detect_current, ExecutionGate, OsInfo, SupportedOs};
pub use plan::{ChangePreview, Plan, StepPreview};
pub use proxy::{build_proxy_remove_plan, build_proxy_site_plan, ProxySiteConfig};
pub use proxy_engine::{
    build_proxy_engine_plan, ensure_engine_compatible, validate_cloudflare_pem, ProxyEngine,
    ProxyEngineConfig, SslMode,
};
pub use state::{InstalledApp, StateFile, StateLock};
pub use transaction::{
    apply, preview, rollback, verify, ApplyReport, ApplyStatus, RollbackReport, RollbackStatus,
    StepFailure, VerifyCheck, VerifyReport,
};
