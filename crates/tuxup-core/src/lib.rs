#![forbid(unsafe_code)]
//! Core primitives for tuxup: OS gating, the deterministic transaction engine,
//! replaceable system execution and persisted state.

pub mod action;
pub mod error;
pub mod executor;
pub mod os;
pub mod plan;
pub mod state;
pub mod transaction;

pub use action::{
    Action, IdempotencyCheck, Step, StepReversibility, VerifyRetry, VERIFY_RETRY_MAX_ATTEMPTS,
};
pub use error::{CoreError, ExecutorError};
pub use executor::{LocalExecutor, MockExecutor, SystemExecutor};
pub use os::{detect_current, ExecutionGate, OsInfo, SupportedOs};
pub use plan::{ChangePreview, Plan, StepPreview};
pub use state::{InstalledApp, StateFile, StateLock};
pub use transaction::{
    apply, preview, rollback, verify, ApplyReport, ApplyStatus, RollbackReport, RollbackStatus,
    StepFailure, VerifyCheck, VerifyReport,
};
