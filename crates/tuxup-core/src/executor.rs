use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::action::{Action, IdempotencyCheck, Step, StepReversibility};
use crate::error::ExecutorError;

const CONTAINER_IDENTITY_TEMPLATE: &str =
    "{{.Id}}|{{index .Config.Labels \"managed-by\"}}|{{index .Config.Labels \"tuxup.app\"}}";

#[derive(Debug, Clone, PartialEq, Eq)]
struct ContainerBinding {
    app_id: String,
    id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ContainerIdentity {
    id: String,
}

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

    /// Capture output from a read-only argv command without invoking a shell.
    fn capture_output(
        &mut self,
        _program: &str,
        _args: &[String],
    ) -> Result<Vec<u8>, ExecutorError> {
        Err(ExecutorError::Simulated(
            "read-only command output capture is unavailable".into(),
        ))
    }

    /// Wait between bounded verification retries. Dry/mock executors may no-op.
    fn wait_for_retry(&mut self, _interval_ms: u64) {}
}

/// Executor that talks to the real host through `std::process` and `std::fs`.
#[derive(Debug, Clone)]
pub struct LocalExecutor {
    dry_run: bool,
    docker_program: String,
    bound_containers: BTreeMap<String, ContainerBinding>,
}

impl LocalExecutor {
    pub fn new(dry_run: bool) -> Self {
        Self {
            dry_run,
            docker_program: "docker".to_string(),
            bound_containers: BTreeMap::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_docker_program(dry_run: bool, docker_program: impl Into<String>) -> Self {
        Self {
            dry_run,
            docker_program: docker_program.into(),
            bound_containers: BTreeMap::new(),
        }
    }

    pub fn bound_container_id(&self, name: &str) -> Option<&str> {
        self.bound_containers
            .get(name)
            .map(|binding| binding.id.as_str())
    }

    fn perform(&mut self, action: &Action, step_sudo: bool) -> Result<(), ExecutorError> {
        if self.dry_run {
            return Ok(());
        }
        match action {
            Action::Command {
                program,
                args,
                sudo,
            } => run_command(resolve_program(program, &self.docker_program), args, *sudo),
            Action::WriteFile { path, contents } => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        if let Err(source) = fs::create_dir_all(parent) {
                            if step_sudo && source.kind() == std::io::ErrorKind::PermissionDenied {
                                run_command(
                                    "mkdir",
                                    &["-p".to_string(), parent.display().to_string()],
                                    true,
                                )?;
                            } else {
                                return Err(ExecutorError::Io {
                                    path: parent.display().to_string(),
                                    source,
                                });
                            }
                        }
                    }
                }
                if let Err(source) = fs::write(path, contents) {
                    if step_sudo && source.kind() == std::io::ErrorKind::PermissionDenied {
                        use std::io::Write;
                        let (program, args) =
                            command_parts("tee", &[path.display().to_string()], true);
                        let mut child = Command::new(&program)
                            .args(&args)
                            .stdin(std::process::Stdio::piped())
                            .stdout(std::process::Stdio::null())
                            .spawn()
                            .map_err(|err| ExecutorError::Spawn {
                                program: program.clone(),
                                source: err,
                            })?;
                        if let Some(mut stdin) = child.stdin.take() {
                            stdin.write_all(contents.as_bytes()).map_err(|err| {
                                ExecutorError::Io {
                                    path: path.display().to_string(),
                                    source: err,
                                }
                            })?;
                        }
                        let status = child.wait().map_err(|err| ExecutorError::Spawn {
                            program: program.clone(),
                            source: err,
                        })?;
                        if status.success() {
                            Ok(())
                        } else {
                            Err(ExecutorError::CommandFailed {
                                program,
                                status: status.code().unwrap_or(-1),
                            })
                        }
                    } else {
                        Err(ExecutorError::Io {
                            path: path.display().to_string(),
                            source,
                        })
                    }
                } else {
                    Ok(())
                }
            }
            Action::RemoveFile { path } => {
                if path.exists() {
                    if let Err(source) = fs::remove_file(path) {
                        if step_sudo && source.kind() == std::io::ErrorKind::PermissionDenied {
                            return run_command(
                                "rm",
                                &["-f".to_string(), path.display().to_string()],
                                true,
                            );
                        }
                        return Err(ExecutorError::Io {
                            path: path.display().to_string(),
                            source,
                        });
                    }
                }
                Ok(())
            }
            Action::RemoveDir { path } => {
                if path.exists() {
                    if let Err(source) = fs::remove_dir_all(path) {
                        if step_sudo && source.kind() == std::io::ErrorKind::PermissionDenied {
                            return run_command(
                                "rm",
                                &["-rf".to_string(), path.display().to_string()],
                                true,
                            );
                        }
                        return Err(ExecutorError::Io {
                            path: path.display().to_string(),
                            source,
                        });
                    }
                }
                Ok(())
            }
            Action::CheckContainerOwnership {
                container,
                app_id,
                sudo,
                require_exists,
            } => check_container_ownership(
                &self.docker_program,
                container,
                app_id,
                *sudo,
                *require_exists,
                &mut self.bound_containers,
            ),
            Action::RemoveManagedContainer { name, app_id } => remove_managed_container(
                &self.docker_program,
                name,
                app_id,
                step_sudo,
                &mut self.bound_containers,
            ),
        }
    }
}

impl SystemExecutor for LocalExecutor {
    fn capture_output(&mut self, program: &str, args: &[String]) -> Result<Vec<u8>, ExecutorError> {
        run_command_capture_stdout(resolve_program(program, &self.docker_program), args, false)
    }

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
                let status = build_command(
                    resolve_program(program, &self.docker_program),
                    args,
                    step.sudo,
                )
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
                let output = build_command(
                    resolve_program(program, &self.docker_program),
                    args,
                    step.sudo,
                )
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
        if self.dry_run {
            return Ok(());
        }
        if step.action.starts_detached_docker_container() {
            let Action::Command {
                program,
                args,
                sudo,
            } = &step.action
            else {
                unreachable!("detached docker start must be a Command action");
            };
            let managed = match &step.rollback {
                Some(Action::RemoveManagedContainer { name, app_id }) => Some((name, app_id)),
                _ => None,
            };
            let stdout = run_command_capture_stdout(
                resolve_program(program, &self.docker_program),
                args,
                *sudo,
            )?;
            let container = managed
                .map(|(name, _)| name.clone())
                .or_else(|| docker_run_name(args))
                .unwrap_or_else(|| "container".to_string());
            let output = String::from_utf8_lossy(&stdout);
            match validate_started_container_id(&container, &output) {
                Ok(id) => {
                    if let Some((name, app_id)) = managed {
                        self.bound_containers.insert(
                            name.clone(),
                            ContainerBinding {
                                app_id: app_id.clone(),
                                id,
                            },
                        );
                    }
                    return Ok(());
                }
                Err(err) => {
                    if let Some((name, _)) = managed {
                        self.bound_containers.remove(name);
                    }
                    return Err(err);
                }
            }
        }

        self.perform(&step.action, step.sudo)?;
        if let Some(Action::RemoveManagedContainer { name, app_id }) = &step.rollback {
            bind_verified_container(
                &self.docker_program,
                name,
                app_id,
                step.sudo,
                &mut self.bound_containers,
            )?;
        }
        Ok(())
    }

    fn rollback(&mut self, step: &Step) -> Result<(), ExecutorError> {
        match step.reversibility() {
            StepReversibility::ReadOnly => Ok(()),
            StepReversibility::Irreversible => {
                Err(ExecutorError::IrreversibleStep(step.id.clone()))
            }
            StepReversibility::Reversible => match &step.rollback {
                Some(action) => self.perform(action, step.sudo),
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

fn resolve_program<'a>(program: &'a str, docker_program: &'a str) -> &'a str {
    if program == "docker" {
        docker_program
    } else {
        program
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

fn run_command_capture_stdout(
    program: &str,
    args: &[String],
    sudo: bool,
) -> Result<Vec<u8>, ExecutorError> {
    let (program, args) = command_parts(program, args, sudo);
    let output = Command::new(&program)
        .args(&args)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|source| ExecutorError::Spawn {
            program: program.clone(),
            source,
        })?;

    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(ExecutorError::CommandFailed {
            program,
            status: output.status.code().unwrap_or(-1),
        })
    }
}

fn docker_run_name(args: &[String]) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == "--name")
        .map(|pair| pair[1].clone())
}

fn validate_container_id(raw: &str) -> bool {
    raw.len() == 64
        && raw
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_started_container_id(container: &str, output: &str) -> Result<String, ExecutorError> {
    let id = output.strip_suffix('\n').unwrap_or(output);
    let id = id.strip_suffix('\r').unwrap_or(id);
    if validate_container_id(id) {
        Ok(id.to_string())
    } else {
        Err(ExecutorError::UnverifiedContainerIdentity {
            container: container.to_string(),
            output: id.to_string(),
        })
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

fn inspect_container_output(
    docker_program: &str,
    container: &str,
    sudo: bool,
) -> Result<Option<String>, ExecutorError> {
    let args = vec![
        "inspect".to_string(),
        "-f".to_string(),
        CONTAINER_IDENTITY_TEMPLATE.to_string(),
        container.to_string(),
    ];
    let output = build_command(docker_program, &args, sudo)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|source| ExecutorError::OwnershipCheckFailed {
            container: container.to_string(),
            message: format!("could not spawn docker inspect: {source}"),
        })?;

    if output.status.success() {
        Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        ))
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        handle_inspect_failure(
            container,
            false,
            &stderr,
            output.status.code().unwrap_or(-1),
        )?;
        Ok(None)
    }
}

fn parse_container_identity(
    container: &str,
    expected_app: &str,
    output: &str,
) -> Result<ContainerIdentity, ExecutorError> {
    let trimmed = output.trim();
    let mut parts = trimmed.split('|');
    let id = parts.next().unwrap_or_default();
    if !validate_container_id(id) {
        return Err(ExecutorError::OwnershipCheckFailed {
            container: container.to_string(),
            message: format!(
                "docker inspect returned invalid container id `{id}`; expected exactly 64 lowercase hex characters"
            ),
        });
    }
    let managed_by = parts.next();
    let app_label = parts.next();
    if managed_by.is_none() || app_label.is_none() || parts.next().is_some() {
        return Err(ExecutorError::OwnershipCheckFailed {
            container: container.to_string(),
            message: format!("unexpected docker inspect output `{trimmed}`"),
        });
    }

    let labels = format!(
        "{}|{}",
        managed_by.unwrap_or_default(),
        app_label.unwrap_or_default()
    );
    if managed_by != Some("tuxup") || app_label != Some(expected_app) {
        return Err(ExecutorError::ContainerNotManaged {
            container: container.to_string(),
            expected_app: expected_app.to_string(),
            labels,
        });
    }
    Ok(ContainerIdentity { id: id.to_string() })
}

fn inspect_verified_container(
    docker_program: &str,
    container: &str,
    expected_app: &str,
    sudo: bool,
) -> Result<Option<ContainerIdentity>, ExecutorError> {
    match inspect_container_output(docker_program, container, sudo)? {
        Some(output) => Ok(Some(parse_container_identity(
            container,
            expected_app,
            &output,
        )?)),
        None => Ok(None),
    }
}

fn bind_verified_container(
    docker_program: &str,
    name: &str,
    app_id: &str,
    sudo: bool,
    bindings: &mut BTreeMap<String, ContainerBinding>,
) -> Result<(), ExecutorError> {
    let identity = match inspect_verified_container(docker_program, name, app_id, sudo)? {
        Some(identity) => identity,
        None => {
            return Err(ExecutorError::ContainerMissing {
                container: name.to_string(),
            });
        }
    };
    bindings.insert(
        name.to_string(),
        ContainerBinding {
            app_id: app_id.to_string(),
            id: identity.id,
        },
    );
    Ok(())
}

fn check_container_ownership(
    docker_program: &str,
    container: &str,
    expected_app: &str,
    sudo: bool,
    require_exists: bool,
    bindings: &mut BTreeMap<String, ContainerBinding>,
) -> Result<(), ExecutorError> {
    match inspect_verified_container(docker_program, container, expected_app, sudo)? {
        Some(identity) => {
            bindings.insert(
                container.to_string(),
                ContainerBinding {
                    app_id: expected_app.to_string(),
                    id: identity.id,
                },
            );
            Ok(())
        }
        None if require_exists => Err(ExecutorError::ContainerMissing {
            container: container.to_string(),
        }),
        None => {
            bindings.remove(container);
            Ok(())
        }
    }
}

fn remove_managed_container(
    docker_program: &str,
    name: &str,
    app_id: &str,
    sudo: bool,
    bindings: &mut BTreeMap<String, ContainerBinding>,
) -> Result<(), ExecutorError> {
    let Some(identity) = inspect_verified_container(docker_program, name, app_id, sudo)? else {
        return Err(ExecutorError::ContainerMissing {
            container: name.to_string(),
        });
    };

    if let Some(bound) = bindings.get(name) {
        if bound.app_id != app_id {
            return Err(ExecutorError::ContainerNotManaged {
                container: name.to_string(),
                expected_app: app_id.to_string(),
                labels: format!("bound|{}", bound.app_id),
            });
        }
        if bound.id != identity.id {
            return Err(ExecutorError::ContainerIdDrift {
                container: name.to_string(),
                expected_id: bound.id.clone(),
                actual_id: identity.id.clone(),
            });
        }
    }

    let args = vec!["rm".to_string(), "-f".to_string(), identity.id];
    run_command(docker_program, &args, sudo)?;
    bindings.remove(name);
    Ok(())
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
    capture_results: VecDeque<Result<Vec<u8>, String>>,
    pub captured_commands: Vec<(String, Vec<String>)>,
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

    pub fn with_capture_results(
        mut self,
        results: impl IntoIterator<Item = Result<Vec<u8>, String>>,
    ) -> Self {
        self.capture_results.extend(results);
        self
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
    fn capture_output(&mut self, program: &str, args: &[String]) -> Result<Vec<u8>, ExecutorError> {
        self.captured_commands
            .push((program.to_string(), args.to_vec()));
        match self.capture_results.pop_front() {
            Some(Ok(output)) => Ok(output),
            Some(Err(error)) => Err(ExecutorError::Simulated(error)),
            None => Err(ExecutorError::Simulated(
                "no mock command output configured".into(),
            )),
        }
    }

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
    use std::path::Path;

    use super::*;

    const STARTED_ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const OTHER_ID: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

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
    fn container_identity_requires_matching_owned_labels() {
        let inspect = format!("{STARTED_ID}|tuxup|caddy");
        let identity = parse_container_identity("caddy", "caddy", &inspect).unwrap();
        assert_eq!(identity.id, STARTED_ID);
        assert!(matches!(
            parse_container_identity("caddy", "caddy", &format!("{STARTED_ID}|tuxup|other")),
            Err(ExecutorError::ContainerNotManaged { .. })
        ));
        assert!(matches!(
            parse_container_identity(
                "caddy",
                "caddy",
                &format!("{STARTED_ID}|<no value>|<no value>")
            ),
            Err(ExecutorError::ContainerNotManaged { .. })
        ));
        assert!(matches!(
            parse_container_identity("caddy", "caddy", "not-an-identity"),
            Err(ExecutorError::OwnershipCheckFailed { .. })
        ));
    }

    #[test]
    fn inspect_container_identity_rejects_malformed_container_ids() {
        let uppercase = STARTED_ID.to_ascii_uppercase();
        let mut non_hex = STARTED_ID.to_string();
        non_hex.replace_range(63..64, "g");
        for bad in [
            uppercase,
            non_hex,
            STARTED_ID[..63].to_string(),
            "caddy".to_string(),
            format!("sha256:{}", &STARTED_ID[..57]),
        ] {
            let output = format!("{bad}|tuxup|caddy");
            let err = parse_container_identity("caddy", "caddy", &output).unwrap_err();
            assert!(
                matches!(err, ExecutorError::OwnershipCheckFailed { .. }),
                "malformed inspect id `{bad}` should fail ownership validation: {err:?}"
            );
            assert!(
                err.to_string().contains("invalid container id"),
                "application error should name the invalid container id: {err}"
            );
        }
    }

    #[test]
    fn started_container_id_validation_requires_exact_lowercase_sha256_hex() {
        assert_eq!(
            validate_started_container_id("demo", &format!("{STARTED_ID}\n")).unwrap(),
            STARTED_ID
        );
        assert_eq!(
            validate_started_container_id("demo", &format!("{STARTED_ID}\r\n")).unwrap(),
            STARTED_ID
        );
        let uppercase = STARTED_ID.to_ascii_uppercase();
        let mut non_hex = STARTED_ID.to_string();
        non_hex.replace_range(63..64, "g");
        for bad in [
            String::new(),
            "   ".to_string(),
            "demo".to_string(),
            "not a container id".to_string(),
            format!("{STARTED_ID}\nextra"),
            format!("{STARTED_ID}\n\n"),
            format!(" {STARTED_ID}\n"),
            format!("{STARTED_ID} \n"),
            format!("{STARTED_ID};rm"),
            STARTED_ID[..63].to_string(),
            format!("{STARTED_ID}0"),
            uppercase,
            non_hex,
            format!("sha256:{}", &STARTED_ID[..57]),
        ] {
            assert!(
                matches!(
                    validate_started_container_id("demo", &bad),
                    Err(ExecutorError::UnverifiedContainerIdentity { .. })
                ),
                "output `{bad}` should be rejected"
            );
        }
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

    #[cfg(unix)]
    fn fake_docker(dir: &Path, inspect_output: &str, log: &Path) -> String {
        use std::os::unix::fs::PermissionsExt;

        let script = dir.join("docker");
        let body = format!(
            "#!/bin/sh\nif [ \"$1\" = \"inspect\" ]; then printf '%s\\n' '{inspect_output}'; exit 0; fi\nif [ \"$1\" = \"rm\" ]; then printf '%s\\n' \"$@\" > '{log}'; exit 0; fi\nexit 1\n",
            log = log.display()
        );
        fs::write(&script, body).unwrap();
        let mut permissions = fs::metadata(&script).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&script, permissions).unwrap();
        script.display().to_string()
    }

    #[cfg(unix)]
    fn test_dir(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "tuxup-executor-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    fn fake_docker_start(
        dir: &Path,
        run_stdout: &str,
        inspect_output: &str,
        call_log: &Path,
        rm_log: &Path,
    ) -> String {
        use std::os::unix::fs::PermissionsExt;

        let script = dir.join("docker");
        let body = format!(
            r#"#!/bin/sh
if [ "$1" = "run" ]; then
  printf '%s\n' 'run' >> '{call_log}'
  printf '%s\n' '{run_stdout}'
  exit 0
fi
if [ "$1" = "inspect" ]; then
  printf '%s\n' 'inspect' >> '{call_log}'
  printf '%s\n' '{inspect_output}'
  exit 0
fi
if [ "$1" = "rm" ]; then
  printf '%s\n' 'rm' >> '{call_log}'
  printf '%s\n' "$@" > '{rm_log}'
  exit 0
fi
exit 1
"#,
            call_log = call_log.display(),
            rm_log = rm_log.display(),
            run_stdout = run_stdout,
            inspect_output = inspect_output,
        );
        fs::write(&script, body).unwrap();
        let mut permissions = fs::metadata(&script).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&script, permissions).unwrap();
        script.display().to_string()
    }

    #[cfg(unix)]
    fn managed_start_step() -> Step {
        Step::new(
            "install-demo",
            "start demo container",
            Action::Command {
                program: "docker".to_string(),
                args: vec![
                    "run".to_string(),
                    "-d".to_string(),
                    "--name".to_string(),
                    "demo".to_string(),
                    "demo:latest".to_string(),
                ],
                sudo: false,
            },
            IdempotencyCheck::Always,
        )
        .with_rollback(Action::RemoveManagedContainer {
            name: "demo".to_string(),
            app_id: "demo".to_string(),
        })
    }

    #[cfg(unix)]
    #[test]
    fn docker_run_stdout_binds_immutable_id_without_name_requery() {
        let dir = test_dir("captured-id");
        let call_log = dir.join("calls.log");
        let rm_log = dir.join("rm.log");
        let docker = fake_docker_start(
            &dir,
            STARTED_ID,
            &format!("{STARTED_ID}|tuxup|demo"),
            &call_log,
            &rm_log,
        );
        let step = managed_start_step();
        let mut executor = LocalExecutor::with_docker_program(false, docker);

        executor.run(&step).unwrap();
        assert_eq!(executor.bound_container_id("demo"), Some(STARTED_ID));
        assert_eq!(
            fs::read_to_string(&call_log).unwrap().trim(),
            "run",
            "initial identity must come from docker run stdout, not inspect by name"
        );

        executor.rollback(&step).unwrap();
        assert_eq!(
            fs::read_to_string(&call_log)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            vec!["run", "inspect", "rm"]
        );
        assert_eq!(
            fs::read_to_string(&rm_log)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            vec!["rm", "-f", STARTED_ID]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn docker_run_empty_stdout_returns_unverified_identity_error() {
        let dir = test_dir("empty-id");
        let call_log = dir.join("calls.log");
        let rm_log = dir.join("rm.log");
        let docker = fake_docker_start(&dir, "", "", &call_log, &rm_log);
        let step = managed_start_step();
        let mut executor = LocalExecutor::with_docker_program(false, docker);

        let err = executor.run(&step).unwrap_err();
        assert!(
            matches!(err, ExecutorError::UnverifiedContainerIdentity { .. }),
            "{err:?}"
        );
        assert!(err.requires_manual_recovery());
        assert!(executor.bound_container_id("demo").is_none());
        assert_eq!(fs::read_to_string(&call_log).unwrap().trim(), "run");
        assert!(!rm_log.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn docker_run_malformed_stdout_never_binds_or_inspects() {
        let uppercase = STARTED_ID.to_ascii_uppercase();
        let mut non_hex = STARTED_ID.to_string();
        non_hex.replace_range(63..64, "g");
        for (name, bad) in [
            ("uppercase", uppercase),
            ("non-hex", non_hex),
            ("short", STARTED_ID[..63].to_string()),
            ("long", format!("{STARTED_ID}0")),
            ("plain-name", "demo".to_string()),
            ("multi-line", format!("{STARTED_ID}\nextra")),
        ] {
            let dir = test_dir(name);
            let call_log = dir.join("calls.log");
            let rm_log = dir.join("rm.log");
            let docker = fake_docker_start(
                &dir,
                &bad,
                &format!("{STARTED_ID}|tuxup|demo"),
                &call_log,
                &rm_log,
            );
            let step = managed_start_step();
            let mut executor = LocalExecutor::with_docker_program(false, docker);

            let err = executor.run(&step).unwrap_err();
            assert!(
                matches!(err, ExecutorError::UnverifiedContainerIdentity { .. }),
                "{name}: {err:?}"
            );
            assert!(executor.bound_container_id("demo").is_none(), "{name}");
            assert_eq!(
                fs::read_to_string(&call_log).unwrap().trim(),
                "run",
                "{name}: malformed run output must not trigger inspect"
            );
            assert!(
                !rm_log.exists(),
                "{name}: malformed run output must not remove"
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[cfg(unix)]
    #[test]
    fn remove_managed_container_removes_by_bound_immutable_id() {
        let dir = test_dir("normal-remove");
        let log = dir.join("docker.log");
        let docker = fake_docker(&dir, &format!("{STARTED_ID}|tuxup|caddy"), &log);
        let mut bindings = BTreeMap::from([(
            "caddy".to_string(),
            ContainerBinding {
                app_id: "caddy".to_string(),
                id: STARTED_ID.to_string(),
            },
        )]);

        remove_managed_container(&docker, "caddy", "caddy", false, &mut bindings).unwrap();
        let recorded = fs::read_to_string(&log).unwrap();
        let args: Vec<&str> = recorded.lines().collect();
        assert_eq!(args, vec!["rm", "-f", STARTED_ID]);
        assert!(!bindings.contains_key("caddy"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn remove_managed_container_rejects_id_drift_before_deleting() {
        let dir = test_dir("id-drift");
        let log = dir.join("docker.log");
        let docker = fake_docker(&dir, &format!("{OTHER_ID}|tuxup|caddy"), &log);
        let mut bindings = BTreeMap::from([(
            "caddy".to_string(),
            ContainerBinding {
                app_id: "caddy".to_string(),
                id: STARTED_ID.to_string(),
            },
        )]);

        let err =
            remove_managed_container(&docker, "caddy", "caddy", false, &mut bindings).unwrap_err();
        assert!(matches!(err, ExecutorError::ContainerIdDrift { .. }));
        assert!(!log.exists(), "drifted container must not be removed");
        assert!(bindings.contains_key("caddy"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn remove_managed_container_rejects_ownership_drift_before_deleting() {
        let dir = test_dir("ownership-drift");
        let log = dir.join("docker.log");
        let docker = fake_docker(&dir, &format!("{STARTED_ID}|other|caddy"), &log);
        let mut bindings = BTreeMap::from([(
            "caddy".to_string(),
            ContainerBinding {
                app_id: "caddy".to_string(),
                id: STARTED_ID.to_string(),
            },
        )]);

        let err =
            remove_managed_container(&docker, "caddy", "caddy", false, &mut bindings).unwrap_err();
        assert!(matches!(err, ExecutorError::ContainerNotManaged { .. }));
        assert!(!log.exists(), "unmanaged container must not be removed");
        let _ = fs::remove_dir_all(&dir);
    }
}
