use std::collections::BTreeSet;
use std::fs;
use std::process::{Command, Stdio};

use crate::action::{Action, IdempotencyCheck, Step};
use crate::error::ExecutorError;

/// Replaceable boundary between the transaction engine and the host.
///
/// Implementations must be deterministic with respect to the step ids they
/// receive so that apply/verify/rollback can be reasoned about in tests.
pub trait SystemExecutor {
    /// Whether this executor only previews actions.
    fn dry_run(&self) -> bool {
        false
    }

    /// Side-effect-free idempotency probe used by previews and dry-runs.
    ///
    /// Implementations must never spawn subprocesses or mutate host state.
    fn statically_satisfied(&self, _step: &Step) -> bool {
        false
    }

    /// Evaluate the step's live idempotency probe without performing the action.
    fn is_satisfied(&mut self, step: &Step) -> Result<bool, ExecutorError>;

    /// Perform the step's action. Implementations must be a no-op in dry-run.
    fn run(&mut self, step: &Step) -> Result<(), ExecutorError>;

    /// Undo a previously applied step.
    fn rollback(&mut self, step: &Step) -> Result<(), ExecutorError>;
}

/// Executor that talks to the real host through `std::process` and `std::fs`.
#[derive(Debug, Clone)]
pub struct LocalExecutor {
    dry_run: bool,
}

impl LocalExecutor {
    pub fn new(dry_run: bool) -> Self {
        Self { dry_run }
    }

    fn perform(&self, action: &Action) -> Result<(), ExecutorError> {
        if self.dry_run {
            return Ok(());
        }
        match action {
            Action::Command {
                program,
                args,
                sudo,
            } => run_command(program, args, *sudo),
            Action::WriteFile { path, contents } => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|source| ExecutorError::Io {
                            path: parent.display().to_string(),
                            source,
                        })?;
                    }
                }
                fs::write(path, contents).map_err(|source| ExecutorError::Io {
                    path: path.display().to_string(),
                    source,
                })
            }
            Action::RemoveFile { path } => {
                if path.exists() {
                    fs::remove_file(path).map_err(|source| ExecutorError::Io {
                        path: path.display().to_string(),
                        source,
                    })?;
                }
                Ok(())
            }
            Action::RemoveDir { path } => {
                if path.exists() {
                    fs::remove_dir_all(path).map_err(|source| ExecutorError::Io {
                        path: path.display().to_string(),
                        source,
                    })?;
                }
                Ok(())
            }
        }
    }
}

impl SystemExecutor for LocalExecutor {
    fn dry_run(&self) -> bool {
        self.dry_run
    }

    fn statically_satisfied(&self, step: &Step) -> bool {
        match &step.idempotency {
            IdempotencyCheck::FileExists { path } => path.exists(),
            IdempotencyCheck::Always
            | IdempotencyCheck::CommandSucceeds { .. }
            | IdempotencyCheck::CommandOutputEquals { .. } => false,
        }
    }

    fn is_satisfied(&mut self, step: &Step) -> Result<bool, ExecutorError> {
        if self.dry_run {
            return Ok(self.statically_satisfied(step));
        }
        match &step.idempotency {
            IdempotencyCheck::Always => Ok(false),
            IdempotencyCheck::FileExists { path } => Ok(path.exists()),
            IdempotencyCheck::CommandSucceeds { program, args } => {
                let status = Command::new(program)
                    .args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                match status {
                    Ok(status) => Ok(status.success()),
                    Err(_) => Ok(false),
                }
            }
            IdempotencyCheck::CommandOutputEquals {
                program,
                args,
                expected,
            } => {
                let output = Command::new(program)
                    .args(args)
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output();
                match output {
                    Ok(output) => Ok(output.status.success()
                        && String::from_utf8_lossy(&output.stdout).trim() == expected),
                    Err(_) => Ok(false),
                }
            }
        }
    }

    fn run(&mut self, step: &Step) -> Result<(), ExecutorError> {
        self.perform(&step.action)
    }

    fn rollback(&mut self, step: &Step) -> Result<(), ExecutorError> {
        match &step.rollback {
            Some(action) => self.perform(action),
            None => Ok(()),
        }
    }
}

fn run_command(program: &str, args: &[String], sudo: bool) -> Result<(), ExecutorError> {
    let (program, args): (&str, Vec<&str>) = if sudo {
        let mut prefixed = Vec::with_capacity(args.len() + 1);
        prefixed.push(program);
        prefixed.extend(args.iter().map(String::as_str));
        ("sudo", prefixed)
    } else {
        (program, args.iter().map(String::as_str).collect())
    };

    let status = Command::new(program)
        .args(&args)
        .status()
        .map_err(|source| ExecutorError::Spawn {
            program: program.to_string(),
            source,
        })?;

    if status.success() {
        Ok(())
    } else {
        Err(ExecutorError::CommandFailed {
            program: program.to_string(),
            status: status.code().unwrap_or(-1),
        })
    }
}

/// Offline executor used by unit tests and dry-run previews.
#[derive(Debug, Clone, Default)]
pub struct MockExecutor {
    dry_run: bool,
    satisfied: BTreeSet<String>,
    fail_on: BTreeSet<String>,
    fail_probe_on: BTreeSet<String>,
    fail_probe_after_run: BTreeSet<String>,
    forget_runs: BTreeSet<String>,
    fail_rollback_on: BTreeSet<String>,
    pub executed: Vec<String>,
    pub rolled_back: Vec<String>,
    pub failed: Vec<String>,
    /// Ordered log of live executor operations (`probe:*`, `run:*`, `rollback:*`).
    pub calls: Vec<String>,
}

impl MockExecutor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn dry_run() -> Self {
        Self {
            dry_run: true,
            ..Self::default()
        }
    }

    pub fn with_satisfied<I, S>(ids: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            satisfied: ids.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    pub fn fail_on(mut self, id: impl Into<String>) -> Self {
        self.fail_on.insert(id.into());
        self
    }

    pub fn fail_probe_on(mut self, id: impl Into<String>) -> Self {
        self.fail_probe_on.insert(id.into());
        self
    }

    pub fn fail_probe_after_run(mut self, id: impl Into<String>) -> Self {
        self.fail_probe_after_run.insert(id.into());
        self
    }

    pub fn without_satisfying(mut self, id: impl Into<String>) -> Self {
        self.forget_runs.insert(id.into());
        self
    }

    pub fn fail_rollback_on(mut self, id: impl Into<String>) -> Self {
        self.fail_rollback_on.insert(id.into());
        self
    }

    pub fn mark_satisfied(&mut self, id: impl Into<String>) {
        self.satisfied.insert(id.into());
    }

    pub fn is_marked_satisfied(&self, id: &str) -> bool {
        self.satisfied.contains(id)
    }

    /// Number of live executor operations (probes, runs and rollbacks).
    pub fn call_count(&self) -> usize {
        self.calls.len()
    }
}

impl SystemExecutor for MockExecutor {
    fn dry_run(&self) -> bool {
        self.dry_run
    }

    fn statically_satisfied(&self, step: &Step) -> bool {
        if matches!(step.idempotency, IdempotencyCheck::Always) {
            false
        } else {
            self.satisfied.contains(&step.id)
        }
    }

    fn is_satisfied(&mut self, step: &Step) -> Result<bool, ExecutorError> {
        self.calls.push(format!("probe:{}", step.id));
        if self.fail_probe_on.contains(&step.id) {
            return Err(ExecutorError::Simulated(format!("probe {}", step.id)));
        }
        if self.fail_probe_after_run.contains(&step.id) && self.satisfied.contains(&step.id) {
            return Err(ExecutorError::Simulated(format!(
                "probe-after-run {}",
                step.id
            )));
        }
        if matches!(step.idempotency, IdempotencyCheck::Always) {
            return Ok(false);
        }
        Ok(self.satisfied.contains(&step.id))
    }

    fn run(&mut self, step: &Step) -> Result<(), ExecutorError> {
        self.calls.push(format!("run:{}", step.id));
        if self.dry_run {
            self.executed.push(step.id.clone());
            return Ok(());
        }
        if self.fail_on.contains(&step.id) {
            self.failed.push(step.id.clone());
            return Err(ExecutorError::Simulated(step.id.clone()));
        }
        self.executed.push(step.id.clone());
        if !self.forget_runs.contains(&step.id) {
            self.satisfied.insert(step.id.clone());
        }
        Ok(())
    }

    fn rollback(&mut self, step: &Step) -> Result<(), ExecutorError> {
        self.calls.push(format!("rollback:{}", step.id));
        if self.fail_rollback_on.contains(&step.id) {
            return Err(ExecutorError::Simulated(format!("rollback {}", step.id)));
        }
        self.rolled_back.push(step.id.clone());
        self.satisfied.remove(&step.id);
        Ok(())
    }
}
