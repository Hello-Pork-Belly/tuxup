use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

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
}

impl Action {
    /// Whether this action requires elevated privileges.
    pub fn requires_sudo(&self) -> bool {
        matches!(self, Action::Command { sudo: true, .. })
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

/// A deterministic unit of work in a [`crate::Plan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    pub description: String,
    #[serde(default)]
    pub sudo: bool,
    pub action: Action,
    pub idempotency: IdempotencyCheck,
    #[serde(default)]
    pub rollback: Option<Action>,
}

impl Step {
    pub fn new(
        id: impl Into<String>,
        description: impl Into<String>,
        action: Action,
        idempotency: IdempotencyCheck,
    ) -> Self {
        let sudo = action.requires_sudo();
        Self {
            id: id.into(),
            description: description.into(),
            sudo,
            action,
            idempotency,
            rollback: None,
        }
    }

    pub fn with_rollback(mut self, rollback: Action) -> Self {
        self.rollback = Some(rollback);
        self
    }
}
