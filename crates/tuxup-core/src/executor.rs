use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::action::{Action, IdempotencyCheck, Step, StepReversibility};
use crate::error::ExecutorError;

const OWNERSHIP_TEMPLATE: &str =
    "{{index .Config.Labels \"managed-by\"}}|{{index .Config.Labels \"tuxup.app\"}}";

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

    /// Wait between bounded verification retries. Dry/mock executors may no-op.
    fn wait_for_retry(&mut self, _interval_ms: u64) {}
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
            Action::CheckContainerOwnership {
                container,
                app_id,
                sudo,
                require_exists,
            } => check_container_ownership(container, app_id, *sudo, *require_exists),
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
                let status = build_command(program, args, step.sudo)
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
                let output = build_command(program, args, step.sudo)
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
        match step.reversibility() {
            StepReversibility::ReadOnly => Ok(()),
            StepReversibility::Irreversible => {
                Err(ExecutorError::IrreversibleStep(step.id.clone()))
            }
            StepReversibility::Reversible => match &step.rollback {
                Some(action) => self.perform(action),
                None => Err(ExecutorError::IrreversibleStep(step.id.clone())),
            },
        }
    }

    fn wait_for_retry(&mut self, interval_ms: u64) {
        if interval_ms > 0 {
            std::thread::sleep(Duration::from_millis(interval_ms));
        }
    }
}

fn build_command(program: &str, args: &[String], sudo: bool) -> Command {
    let (program, args) = command_parts(program, args, sudo);
    let mut command = Command::new(program);
    command.args(args);
    command
}

fn command_parts(program: &str, args: &[String], sudo: bool) -> (String, Vec<String>) {
    if sudo {
        let mut prefixed = Vec::with_capacity(args.len() + 1);
        prefixed.push(program.to_string());
        prefixed.extend(args.iter().cloned());
        ("sudo".to_string(), prefixed)
    } else {
        (program.to_string(), args.to_vec())
    }
}

fn run_command(program: &str, args: &[String], sudo: bool) -> Result<(), ExecutorError> {
    let (program, args) = command_parts(program, args, sudo);
    let status = Command::new(&program)
        .args(&args)
        .status()
        .map_err(|source| ExecutorError::Spawn {
            program: program.clone(),
            source,
        })?;

    if status.success() {
        Ok(())
    } else {
        Err(ExecutorError::CommandFailed {
            program,
            status: status.code().unwrap_or(-1),
        })
    }
}

fn check_container_ownership(
    container: &str,
    expected_app: &str,
    sudo: bool,
    require_exists: bool,
) -> Result<(), ExecutorError> {
    let args = vec![
        "inspect".to_string(),
        "-f".to_string(),
        OWNERSHIP_TEMPLATE.to_string(),
        container.to_string(),
    ];
    let output = build_command("docker", &args, sudo)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|source| ExecutorError::OwnershipCheckFailed {
            container: container.to_string(),
            message: format!("could not spawn docker inspect: {source}"),
        })?;

    if output.status.success() {
        let labels = String::from_utf8_lossy(&output.stdout).trim().to_string();
        validate_ownership_labels(container, expected_app, &labels)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        handle_inspect_failure(
            container,
            require_exists,
            &stderr,
            output.status.code().unwrap_or(-1),
        )
    }
}

fn validate_ownership_labels(
    container: &str,
    expected_app: &str,
    labels: &str,
) -> Result<(), ExecutorError> {
    let expected = format!("tuxup|{expected_app}");
    if labels == expected {
        Ok(())
    } else {
        Err(ExecutorError::ContainerNotManaged {
            container: container.to_string(),
            expected_app: expected_app.to_string(),
            labels: labels.to_string(),
        })
    }
}

fn handle_inspect_failure(
    container: &str,
    require_exists: bool,
    stderr: &str,
    status: i32,
) -> Result<(), ExecutorError> {
    let missing = stderr.to_ascii_lowercase().contains("no such");
    if missing && !require_exists {
        return Ok(());
    }
    if missing {
        return Err(ExecutorError::ContainerMissing {
            container: container.to_string(),
        });
    }
    Err(ExecutorError::OwnershipCheckFailed {
        container: container.to_string(),
        message: if stderr.is_empty() {
            format!("docker inspect exited with status {status}")
        } else {
            stderr.to_string()
        },
    })
}

/// Offline executor used by unit tests and dry-run previews.
#[derive(Debug, Clone, Default)]
pub struct MockExecutor {
    dry_run: bool,
    satisfied: BTreeSet<String>,
    fail_on: BTreeSet<String>,
    fail_probe_on: BTreeSet<String>,
    fail_probe_times: BTreeMap<String, usize>,
    fail_probe_after_run: BTreeSet<String>,
    forget_runs: BTreeSet<String>,
    fail_rollback_on: BTreeSet<String>,
    probe_counts: BTreeMap<String, usize>,
    satisfy_on_probe: BTreeMap<String, usize>,
    pub executed: Vec<String>,
    pub rolled_back: Vec<String>,
    pub failed: Vec<String>,
    /// Ordered log of live executor operations (`probe:*`, `run:*`, `rollback:*`).
    pub calls: Vec<String>,
    /// Requested retry delays in milliseconds.
    pub waits_ms: Vec<u64>,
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

    pub fn fail_probe_times(mut self, id: impl Into<String>, times: usize) -> Self {
        self.fail_probe_times.insert(id.into(), times);
        self
    }

    pub fn satisfy_on_probe(mut self, id: impl Into<String>, attempt: usize) -> Self {
        self.satisfy_on_probe.insert(id.into(), attempt);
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
        let count = {
            let count = self.probe_counts.entry(step.id.clone()).or_insert(0);
            *count += 1;
            *count
        };
        if self.fail_probe_on.contains(&step.id) {
            return Err(ExecutorError::Simulated(format!("probe {}", step.id)));
        }
        if self
            .fail_probe_times
            .get(&step.id)
            .is_some_and(|limit| count <= *limit)
        {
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
        if let Some(attempt) = self.satisfy_on_probe.get(&step.id) {
            return Ok(count >= *attempt);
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
        match step.reversibility() {
            StepReversibility::ReadOnly => return Ok(()),
            StepReversibility::Irreversible => {
                return Err(ExecutorError::IrreversibleStep(step.id.clone()));
            }
            StepReversibility::Reversible => {}
        }
        if self.fail_rollback_on.contains(&step.id) {
            return Err(ExecutorError::Simulated(format!("rollback {}", step.id)));
        }
        self.rolled_back.push(step.id.clone());
        self.satisfied.remove(&step.id);
        Ok(())
    }

    fn wait_for_retry(&mut self, interval_ms: u64) {
        self.waits_ms.push(interval_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sudo_command_prefixes_program_and_args() {
        let args = vec!["inspect".to_string(), "app".to_string()];
        let (program, prefixed) = command_parts("docker", &args, true);
        assert_eq!(program, "sudo");
        assert_eq!(prefixed, vec!["docker", "inspect", "app"]);

        let (program, plain) = command_parts("docker", &args, false);
        assert_eq!(program, "docker");
        assert_eq!(plain, args);
    }

    #[test]
    fn ownership_labels_must_match_managed_app() {
        assert!(validate_ownership_labels("caddy", "caddy", "tuxup|caddy").is_ok());
        assert!(matches!(
            validate_ownership_labels("caddy", "caddy", "tuxup|other"),
            Err(ExecutorError::ContainerNotManaged { .. })
        ));
        assert!(matches!(
            validate_ownership_labels("caddy", "caddy", "<no value>|<no value>"),
            Err(ExecutorError::ContainerNotManaged { .. })
        ));
    }

    #[test]
    fn inspect_failure_distinguishes_missing_from_other_errors() {
        assert!(handle_inspect_failure("caddy", false, "Error: No such object: caddy", 1).is_ok());
        assert!(matches!(
            handle_inspect_failure("caddy", true, "Error: No such object: caddy", 1),
            Err(ExecutorError::ContainerMissing { .. })
        ));
        assert!(matches!(
            handle_inspect_failure("caddy", false, "Cannot connect to the Docker daemon", 1),
            Err(ExecutorError::OwnershipCheckFailed { .. })
        ));
    }

    #[test]
    fn local_rollback_rejects_irreversible_steps() {
        let step = Step::new(
            "delete",
            "delete",
            Action::RemoveFile {
                path: "/tmp/unused".into(),
            },
            IdempotencyCheck::Always,
        );
        let mut executor = LocalExecutor::new(true);
        assert!(matches!(
            executor.rollback(&step),
            Err(ExecutorError::IrreversibleStep(_))
        ));
    }
}
