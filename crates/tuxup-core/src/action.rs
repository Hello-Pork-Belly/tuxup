use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Upper bound on re-evaluation probes for one verified step.
pub const VERIFY_RETRY_MAX_ATTEMPTS: u32 = 5;

/// A single executable action performed by a [`crate::SystemExecutor`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Command {
        program: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        sudo: bool,
    },
    WriteFile {
        path: PathBuf,
        contents: String,
    },
    RemoveFile {
        path: PathBuf,
    },
    RemoveDir {
        path: PathBuf,
    },
    CheckContainerOwnership {
        container: String,
        app_id: String,
        #[serde(default)]
        sudo: bool,
        #[serde(default)]
        require_exists: bool,
    },
    RemoveManagedContainer {
        name: String,
        app_id: String,
    },
}

impl Action {
    /// Whether this command starts a detached Docker container.
    ///
    /// `docker run -d` prints the new container's immutable ID on stdout; the
    /// executor captures that output instead of re-querying by mutable name.
    pub fn starts_detached_docker_container(&self) -> bool {
        let Action::Command { program, args, .. } = self else {
            return false;
        };
        if program != "docker" {
            return false;
        }
        let tokens: Vec<&str> = args.iter().map(String::as_str).collect();
        let rest = match tokens.as_slice() {
            ["run", rest @ ..] => rest,
            ["container", "run", rest @ ..] => rest,
            _ => return false,
        };
        rest.iter()
            .any(|token| *token == "-d" || *token == "--detach" || token.starts_with("--detach="))
    }

    /// Whether this action requires elevated privileges.
    pub fn requires_sudo(&self) -> bool {
        match self {
            Action::Command { sudo, .. } | Action::CheckContainerOwnership { sudo, .. } => *sudo,
            Action::WriteFile { .. }
            | Action::RemoveFile { .. }
            | Action::RemoveDir { .. }
            | Action::RemoveManagedContainer { .. } => false,
        }
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Command {
                program,
                args,
                sudo,
            } => {
                if *sudo {
                    write!(f, "sudo ")?;
                }
                write!(f, "{program}")?;
                for arg in args {
                    write!(f, " {arg}")?;
                }
                Ok(())
            }
            Action::WriteFile { path, .. } => write!(f, "write {}", path.display()),
            Action::RemoveFile { path } => write!(f, "remove file {}", path.display()),
            Action::RemoveDir { path } => write!(f, "remove dir {}", path.display()),
            Action::CheckContainerOwnership {
                container, app_id, ..
            } => write!(
                f,
                "verify container `{container}` is managed by tuxup for `{app_id}`"
            ),
            Action::RemoveManagedContainer { name, app_id } => write!(
                f,
                "remove verified container `{name}` for `{app_id}` by immutable id"
            ),
        }
    }
}

/// A cheap idempotency probe evaluated before running a step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IdempotencyCheck {
    /// The step is never considered satisfied and always runs.
    Always,
    /// The step is satisfied when the path exists.
    FileExists { path: PathBuf },
    /// The step is satisfied when the command exits successfully.
    CommandSucceeds {
        program: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// The step is satisfied when the command exits successfully and its
    /// trimmed standard output equals `expected`.
    CommandOutputEquals {
        program: String,
        #[serde(default)]
        args: Vec<String>,
        expected: String,
    },
}

/// Bounded retry policy for post-apply verification probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyRetry {
    pub interval_ms: u64,
    pub max_attempts: u32,
}

impl VerifyRetry {
    pub fn new(interval_ms: u64, max_attempts: u32) -> Self {
        Self {
            interval_ms,
            max_attempts: max_attempts.clamp(1, VERIFY_RETRY_MAX_ATTEMPTS),
        }
    }

    /// Derive a bounded retry policy from a catalog healthcheck interval.
    pub fn from_interval_seconds(interval_seconds: u32) -> Self {
        Self::new(
            u64::from(interval_seconds).saturating_mul(1000),
            VERIFY_RETRY_MAX_ATTEMPTS,
        )
    }

    pub fn attempts(&self) -> u32 {
        self.max_attempts.clamp(1, VERIFY_RETRY_MAX_ATTEMPTS)
    }
}

/// How a step may be reversed during compensation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepReversibility {
    /// The step only inspects state and has nothing to undo.
    ReadOnly,
    /// The step declares an explicit rollback action.
    Reversible,
    /// The step mutates state and cannot be safely undone automatically.
    Irreversible,
}

/// A deterministic unit of work in a [`crate::Plan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    pub description: String,
    #[serde(default)]
    pub sudo: bool,
    #[serde(default)]
    pub read_only: bool,
    pub action: Action,
    pub idempotency: IdempotencyCheck,
    #[serde(default)]
    pub rollback: Option<Action>,
    #[serde(default)]
    pub retry: Option<VerifyRetry>,
    #[serde(default)]
    pub post_verify_cleanup: bool,
}

impl Step {
    pub fn new(
        id: impl Into<String>,
        description: impl Into<String>,
        action: Action,
        idempotency: IdempotencyCheck,
    ) -> Self {
        let sudo = action.requires_sudo();
        let read_only = matches!(action, Action::CheckContainerOwnership { .. });
        Self {
            id: id.into(),
            description: description.into(),
            sudo,
            read_only,
            action,
            idempotency,
            rollback: None,
            retry: None,
            post_verify_cleanup: false,
        }
    }

    pub fn with_post_verify_cleanup(mut self) -> Self {
        self.post_verify_cleanup = true;
        self
    }

    pub fn with_rollback(mut self, rollback: Action) -> Self {
        self.rollback = Some(rollback);
        self
    }

    pub fn with_read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    pub fn with_sudo(mut self, sudo: bool) -> Self {
        self.sudo = sudo;
        self
    }

    pub fn with_verify_retry(mut self, retry: VerifyRetry) -> Self {
        self.retry = Some(retry);
        self
    }

    pub fn reversibility(&self) -> StepReversibility {
        if self.read_only || matches!(self.action, Action::CheckContainerOwnership { .. }) {
            StepReversibility::ReadOnly
        } else if self.rollback.is_some() {
            StepReversibility::Reversible
        } else {
            StepReversibility::Irreversible
        }
    }
}
