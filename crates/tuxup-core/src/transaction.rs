use serde::Serialize;

use crate::action::{IdempotencyCheck, Step, StepReversibility};
use crate::error::{CoreError, ExecutorError};
use crate::executor::SystemExecutor;
use crate::os::ExecutionGate;
use crate::plan::{ChangePreview, Plan, StepPreview};

/// Result of an apply/rollback transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyStatus {
    Applied,
    DryRun,
    RolledBack,
    PartiallyRolledBack,
    RollbackFailed,
    Failed,
}

/// Result of an explicit rollback operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackStatus {
    Complete,
    Partial,
    Failed,
    DryRun,
}

/// Error attributed to a specific step (rollback/probe failures).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepFailure {
    pub step_id: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplyReport {
    pub plan_id: String,
    pub app_id: String,
    pub dry_run: bool,
    pub status: ApplyStatus,
    pub executed: Vec<String>,
    pub skipped: Vec<String>,
    pub rolled_back: Vec<String>,
    pub rollback_errors: Vec<StepFailure>,
    pub error: Option<String>,
    pub verify: Option<VerifyReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifyCheck {
    pub step_id: String,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifyReport {
    pub plan_id: String,
    pub ok: bool,
    pub checks: Vec<VerifyCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RollbackReport {
    pub plan_id: String,
    pub app_id: String,
    pub dry_run: bool,
    pub status: RollbackStatus,
    pub rolled_back: Vec<String>,
    pub skipped: Vec<String>,
    pub errors: Vec<StepFailure>,
}

/// Build a side-effect-free preview of what a plan would do.
///
/// Uses only [`SystemExecutor::statically_satisfied`]; never spawns subprocesses.
pub fn preview(plan: &Plan, executor: &mut dyn SystemExecutor) -> Result<ChangePreview, CoreError> {
    let mut steps = Vec::with_capacity(plan.steps.len());
    for step in &plan.steps {
        let satisfied = executor.statically_satisfied(step);
        steps.push(StepPreview::from_step(step, satisfied));
    }
    let already_satisfied = steps.iter().all(|step| step.satisfied);
    Ok(ChangePreview {
        plan_id: plan.id.clone(),
        app_id: plan.app_id.clone(),
        app_name: plan.app_name.clone(),
        requires_sudo: plan.requires_sudo(),
        already_satisfied,
        steps,
    })
}

/// Apply a plan deterministically.
///
/// The execution gate is enforced before any executor method is called, for
/// both real and dry-run execution. Dry-runs use only static idempotency
/// checks and never spawn subprocesses. Any failure after the first mutation
/// compensates exactly the steps executed in this run, in reverse order.
pub fn apply(
    plan: &Plan,
    executor: &mut dyn SystemExecutor,
    gate: &ExecutionGate,
) -> Result<ApplyReport, CoreError> {
    gate.check()?;
    let dry_run = executor.dry_run();

    let mut executed = Vec::new();
    let mut skipped = Vec::new();

    if dry_run {
        for step in &plan.steps {
            if executor.statically_satisfied(step) {
                skipped.push(step.id.clone());
            } else {
                executed.push(step.id.clone());
            }
        }
        return Ok(ApplyReport {
            plan_id: plan.id.clone(),
            app_id: plan.app_id.clone(),
            dry_run: true,
            status: ApplyStatus::DryRun,
            executed,
            skipped,
            rolled_back: Vec::new(),
            rollback_errors: Vec::new(),
            error: None,
            verify: None,
        });
    }

    let mut applied: Vec<&Step> = Vec::new();

    for step in &plan.steps {
        // Verification-only probes are evaluated after all mutations, with
        // their bounded retry policy, instead of rolling back mid-apply.
        // Post-verify cleanup steps run only after verification succeeds.
        if (step.read_only && step.retry.is_some()) || step.post_verify_cleanup {
            continue;
        }
        match executor.is_satisfied(step) {
            Ok(true) => {
                skipped.push(step.id.clone());
                continue;
            }
            Ok(false) => {}
            Err(source) => {
                let original = CoreError::StepFailed {
                    step: step.id.clone(),
                    source,
                }
                .to_string();
                return Ok(compensate(
                    plan, executor, executed, skipped, &applied, original, None,
                ));
            }
        }

        match executor.run(step) {
            Ok(()) => {
                executed.push(step.id.clone());
                applied.push(step);
            }
            Err(source) => {
                let manual_recovery = source.requires_manual_recovery();
                let failure_message = source.to_string();
                let original = CoreError::StepFailed {
                    step: step.id.clone(),
                    source,
                }
                .to_string();
                if manual_recovery {
                    // The command itself ran but its postcondition/identity
                    // could not be verified. Record it as executed, do not
                    // attempt an unsafe rollback of an unverified resource,
                    // and force a non-success report requiring manual action.
                    executed.push(step.id.clone());
                    let mut report =
                        compensate(plan, executor, executed, skipped, &applied, original, None);
                    report.rollback_errors.push(StepFailure {
                        step_id: step.id.clone(),
                        message: format!("{failure_message}; manual recovery is required"),
                    });
                    report.status = if report.rolled_back.is_empty() {
                        ApplyStatus::RollbackFailed
                    } else {
                        ApplyStatus::PartiallyRolledBack
                    };
                    return Ok(report);
                }
                return Ok(compensate(
                    plan, executor, executed, skipped, &applied, original, None,
                ));
            }
        }
    }

    match verify(plan, executor) {
        Ok(verify_report) if verify_report.ok => {
            let mut cleanup_warnings = Vec::new();
            for step in plan.steps.iter().filter(|s| s.post_verify_cleanup) {
                match executor.is_satisfied(step) {
                    Ok(true) => {
                        skipped.push(step.id.clone());
                        continue;
                    }
                    Ok(false) => {}
                    Err(source) => {
                        cleanup_warnings.push(StepFailure {
                            step_id: step.id.clone(),
                            message: source.to_string(),
                        });
                        continue;
                    }
                }
                match executor.run(step) {
                    Ok(()) => executed.push(step.id.clone()),
                    Err(source) => {
                        cleanup_warnings.push(StepFailure {
                            step_id: step.id.clone(),
                            message: source.to_string(),
                        });
                    }
                }
            }
            Ok(ApplyReport {
                plan_id: plan.id.clone(),
                app_id: plan.app_id.clone(),
                dry_run: false,
                status: ApplyStatus::Applied,
                executed,
                skipped,
                rolled_back: Vec::new(),
                rollback_errors: cleanup_warnings,
                error: None,
                verify: Some(verify_report),
            })
        }
        Ok(verify_report) => {
            let failed: Vec<String> = verify_report
                .checks
                .iter()
                .filter(|check| !check.ok)
                .map(|check| check.step_id.clone())
                .collect();
            let original = format!("verification failed for steps: {}", failed.join(", "));
            Ok(compensate(
                plan,
                executor,
                executed,
                skipped,
                &applied,
                original,
                Some(verify_report),
            ))
        }
        Err(err) => Ok(compensate(
            plan,
            executor,
            executed,
            skipped,
            &applied,
            err.to_string(),
            None,
        )),
    }
}

/// Reverse-compensate only the steps executed in this run.
fn compensate(
    plan: &Plan,
    executor: &mut dyn SystemExecutor,
    executed: Vec<String>,
    skipped: Vec<String>,
    applied: &[&Step],
    original_error: String,
    verify_report: Option<VerifyReport>,
) -> ApplyReport {
    let mut rolled_back = Vec::new();
    let mut rollback_errors = Vec::new();

    for step in applied.iter().rev() {
        match step.reversibility() {
            StepReversibility::ReadOnly => continue,
            StepReversibility::Irreversible => {
                rollback_errors.push(StepFailure {
                    step_id: step.id.clone(),
                    message: ExecutorError::IrreversibleStep(step.id.clone()).to_string(),
                });
                continue;
            }
            StepReversibility::Reversible => {}
        }
        match executor.rollback(step) {
            Ok(()) => rolled_back.push(step.id.clone()),
            Err(source) => rollback_errors.push(StepFailure {
                step_id: step.id.clone(),
                message: source.to_string(),
            }),
        }
    }

    let has_mutations = applied
        .iter()
        .any(|step| step.reversibility() != StepReversibility::ReadOnly);
    let status = if !has_mutations {
        ApplyStatus::Failed
    } else if rollback_errors.is_empty() {
        ApplyStatus::RolledBack
    } else if rolled_back.is_empty() {
        ApplyStatus::RollbackFailed
    } else {
        ApplyStatus::PartiallyRolledBack
    };

    ApplyReport {
        plan_id: plan.id.clone(),
        app_id: plan.app_id.clone(),
        dry_run: false,
        status,
        executed,
        skipped,
        rolled_back,
        rollback_errors,
        error: Some(original_error),
        verify: verify_report,
    }
}

/// Re-evaluate every idempotency probe after apply.
pub fn verify(plan: &Plan, executor: &mut dyn SystemExecutor) -> Result<VerifyReport, CoreError> {
    let mut checks = Vec::with_capacity(plan.steps.len());
    for step in &plan.steps {
        // `Always` steps have no probe; a successful apply is the postcondition.
        let ok = if matches!(step.idempotency, IdempotencyCheck::Always) {
            true
        } else {
            verify_step(step, executor)?
        };
        checks.push(VerifyCheck {
            step_id: step.id.clone(),
            ok,
        });
    }
    let ok = checks.iter().all(|check| check.ok);
    Ok(VerifyReport {
        plan_id: plan.id.clone(),
        ok,
        checks,
    })
}

fn verify_step(step: &Step, executor: &mut dyn SystemExecutor) -> Result<bool, CoreError> {
    let attempts = step.retry.map(|retry| retry.attempts()).unwrap_or(1);
    let interval_ms = step.retry.map(|retry| retry.interval_ms).unwrap_or(0);

    for attempt in 1..=attempts {
        match executor.is_satisfied(step) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(source) => {
                if attempt == attempts {
                    return Err(CoreError::StepFailed {
                        step: step.id.clone(),
                        source,
                    });
                }
            }
        }
        if attempt < attempts {
            executor.wait_for_retry(interval_ms);
        }
    }
    Ok(false)
}

/// Roll back steps in reverse order.
///
/// Dry-runs use only static idempotency checks and never spawn subprocesses.
pub fn rollback(
    plan: &Plan,
    executor: &mut dyn SystemExecutor,
    gate: &ExecutionGate,
) -> Result<RollbackReport, CoreError> {
    gate.check()?;
    let dry_run = executor.dry_run();
    let mut rolled_back = Vec::new();
    let mut skipped = Vec::new();
    let mut errors = Vec::new();

    for step in plan.steps.iter().rev() {
        if step.reversibility() == StepReversibility::ReadOnly {
            skipped.push(step.id.clone());
            continue;
        }
        let needs_rollback = if matches!(step.idempotency, IdempotencyCheck::Always) {
            true
        } else if dry_run {
            executor.statically_satisfied(step)
        } else {
            match executor.is_satisfied(step) {
                Ok(value) => value,
                Err(source) => {
                    errors.push(StepFailure {
                        step_id: step.id.clone(),
                        message: format!("probe failed: {source}"),
                    });
                    continue;
                }
            }
        };

        if !needs_rollback {
            skipped.push(step.id.clone());
            continue;
        }
        if dry_run {
            rolled_back.push(step.id.clone());
            continue;
        }
        if step.reversibility() == StepReversibility::Irreversible {
            errors.push(StepFailure {
                step_id: step.id.clone(),
                message: ExecutorError::IrreversibleStep(step.id.clone()).to_string(),
            });
            continue;
        }
        match executor.rollback(step) {
            Ok(()) => rolled_back.push(step.id.clone()),
            Err(source) => errors.push(StepFailure {
                step_id: step.id.clone(),
                message: source.to_string(),
            }),
        }
    }

    let status = if dry_run {
        RollbackStatus::DryRun
    } else if errors.is_empty() {
        RollbackStatus::Complete
    } else if rolled_back.is_empty() {
        RollbackStatus::Failed
    } else {
        RollbackStatus::Partial
    };

    Ok(RollbackReport {
        plan_id: plan.id.clone(),
        app_id: plan.app_id.clone(),
        dry_run,
        status,
        rolled_back,
        skipped,
        errors,
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::action::{Action, IdempotencyCheck, Step, VerifyRetry};
    use crate::executor::{LocalExecutor, MockExecutor};
    use crate::os::OsInfo;

    const STARTED_ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const REPLACEMENT_ID: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    fn step(id: &str) -> Step {
        Step::new(
            id,
            format!("description for {id}"),
            Action::Command {
                program: "true".to_string(),
                args: vec![],
                sudo: false,
            },
            IdempotencyCheck::FileExists {
                path: PathBuf::from(format!("/nonexistent/{id}")),
            },
        )
        .with_rollback(Action::Command {
            program: "false".to_string(),
            args: vec![],
            sudo: false,
        })
    }

    fn plan() -> Plan {
        Plan::new("demo", "Demo", vec![step("one"), step("two")])
    }

    fn supported_gate() -> ExecutionGate {
        ExecutionGate::new(
            OsInfo {
                id: "debian".to_string(),
                version_id: "12".to_string(),
                pretty_name: "Debian 12".to_string(),
            },
            vec!["debian-12".to_string(), "ubuntu-24.04".to_string()],
        )
    }

    fn unsupported_host_gate() -> ExecutionGate {
        ExecutionGate::new(
            OsInfo {
                id: "ubuntu".to_string(),
                version_id: "20.04".to_string(),
                pretty_name: "Ubuntu 20.04".to_string(),
            },
            vec!["debian-12".to_string(), "ubuntu-24.04".to_string()],
        )
    }

    fn app_mismatch_gate() -> ExecutionGate {
        ExecutionGate::new(
            OsInfo {
                id: "debian".to_string(),
                version_id: "12".to_string(),
                pretty_name: "Debian 12".to_string(),
            },
            vec!["ubuntu-24.04".to_string()],
        )
    }

    fn temp_marker(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "tuxup-tx-test-{}-{nanos}-{name}",
            std::process::id()
        ))
    }

    fn side_effect_plan(probe_marker: &Path, action_marker: &Path, rollback_marker: &Path) -> Plan {
        let step = Step::new(
            "side-effect",
            "side effect",
            Action::Command {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    format!("touch '{}'", action_marker.display()),
                ],
                sudo: false,
            },
            IdempotencyCheck::CommandSucceeds {
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    format!("touch '{}'", probe_marker.display()),
                ],
            },
        )
        .with_rollback(Action::Command {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                format!("touch '{}'", rollback_marker.display()),
            ],
            sudo: false,
        });
        Plan::new("side-effect", "Side Effect", vec![step])
    }

    #[test]
    fn preview_lists_pending_steps_without_live_calls() {
        let plan = plan();
        let mut executor = MockExecutor::new();
        let preview = preview(&plan, &mut executor).unwrap();
        assert_eq!(preview.steps.len(), 2);
        assert!(!preview.already_satisfied);
        assert!(preview.steps.iter().all(|step| !step.satisfied));
        assert!(preview.steps[0].rollback.is_some());
        assert_eq!(executor.call_count(), 0);
    }

    #[test]
    fn preview_never_spawns_subprocesses_with_local_executor() {
        let probe = temp_marker("preview-probe");
        let action = temp_marker("preview-action");
        let rollback = temp_marker("preview-rollback");
        let plan = side_effect_plan(&probe, &action, &rollback);

        let mut executor = LocalExecutor::new(false);
        let preview = preview(&plan, &mut executor).unwrap();
        assert!(!preview.already_satisfied);
        assert!(!probe.exists());
        assert!(!action.exists());
        assert!(!rollback.exists());
    }

    #[test]
    fn apply_then_reapply_is_idempotent() {
        let plan = plan();
        let mut executor = MockExecutor::new();
        let gate = supported_gate();

        let first = apply(&plan, &mut executor, &gate).unwrap();
        assert_eq!(first.status, ApplyStatus::Applied);
        assert_eq!(first.executed, vec!["one", "two"]);
        assert!(first.verify.as_ref().unwrap().ok);

        let second = apply(&plan, &mut executor, &gate).unwrap();
        assert_eq!(second.status, ApplyStatus::Applied);
        assert!(second.executed.is_empty());
        assert_eq!(second.skipped, vec!["one", "two"]);
    }

    #[test]
    fn dry_run_does_not_satisfy_steps_or_call_executor() {
        let plan = plan();
        let mut executor = MockExecutor::dry_run();
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::DryRun);
        assert!(report.dry_run);
        assert_eq!(report.executed, vec!["one", "two"]);
        assert!(!executor.is_marked_satisfied("one"));
        assert!(report.verify.is_none());
        assert_eq!(executor.call_count(), 0);
    }

    #[test]
    fn dry_run_apply_is_side_effect_free_with_local_executor() {
        let probe = temp_marker("dryrun-probe");
        let action = temp_marker("dryrun-action");
        let rollback = temp_marker("dryrun-rollback");
        let plan = side_effect_plan(&probe, &action, &rollback);

        let mut executor = LocalExecutor::new(true);
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::DryRun);
        assert!(!probe.exists());
        assert!(!action.exists());
        assert!(!rollback.exists());
    }

    #[test]
    fn rollback_dry_run_is_side_effect_free_with_local_executor() {
        let probe = temp_marker("rb-probe");
        let action = temp_marker("rb-action");
        let rollback_marker = temp_marker("rb-rollback");
        let plan = side_effect_plan(&probe, &action, &rollback_marker);

        let mut executor = LocalExecutor::new(true);
        let report = rollback(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, RollbackStatus::DryRun);
        assert!(report.errors.is_empty());
        assert!(!probe.exists());
        assert!(!action.exists());
        assert!(!rollback_marker.exists());
    }

    #[test]
    fn failure_rolls_back_applied_steps() {
        let plan = plan();
        let mut executor = MockExecutor::new().fail_on("two");
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert_eq!(report.executed, vec!["one"]);
        assert_eq!(report.rolled_back, vec!["one"]);
        assert!(report.rollback_errors.is_empty());
        assert!(report.error.is_some());
        assert!(!executor.is_marked_satisfied("one"));
    }

    #[test]
    fn probe_failure_compensates_applied_steps() {
        let plan = plan();
        let mut executor = MockExecutor::new().fail_probe_on("two");
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert_eq!(report.executed, vec!["one"]);
        assert_eq!(report.rolled_back, vec!["one"]);
        assert!(report.error.unwrap().contains("two"));
        assert!(!executor.is_marked_satisfied("one"));
    }

    #[test]
    fn verify_error_compensates_applied_steps() {
        let plan = plan();
        let mut executor = MockExecutor::new().fail_probe_after_run("one");
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert_eq!(report.executed, vec!["one", "two"]);
        assert_eq!(report.rolled_back, vec!["two", "one"]);
        assert!(report.error.is_some());
        assert!(report.rollback_errors.is_empty());
    }

    #[test]
    fn verify_mismatch_compensates_applied_steps() {
        let plan = plan();
        let mut executor = MockExecutor::new().without_satisfying("two");
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert_eq!(report.rolled_back, vec!["two", "one"]);
        let verify = report.verify.as_ref().unwrap();
        assert!(!verify.ok);
        assert!(report.error.unwrap().contains("verification failed"));
    }

    #[test]
    fn rollback_failure_never_reports_rolled_back() {
        let plan = plan();
        let mut executor = MockExecutor::new().fail_on("two").fail_rollback_on("one");
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::RollbackFailed);
        assert_eq!(report.executed, vec!["one"]);
        assert!(report.rolled_back.is_empty());
        assert_eq!(report.rollback_errors.len(), 1);
        assert_eq!(report.rollback_errors[0].step_id, "one");
        assert!(report.error.is_some());
    }

    #[test]
    fn partial_rollback_failure_reports_partially_rolled_back() {
        let plan = Plan::new(
            "demo",
            "Demo",
            vec![step("one"), step("two"), step("three")],
        );
        let mut executor = MockExecutor::new().fail_on("three").fail_rollback_on("two");
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::PartiallyRolledBack);
        assert_eq!(report.rolled_back, vec!["one"]);
        assert_eq!(report.rollback_errors.len(), 1);
        assert_eq!(report.rollback_errors[0].step_id, "two");
        assert!(report.error.is_some());
    }

    #[test]
    fn compensation_only_targets_steps_executed_in_this_run() {
        let plan = Plan::new(
            "demo",
            "Demo",
            vec![step("existing"), step("one"), step("failing")],
        );
        let mut executor = MockExecutor::with_satisfied(["existing"]).fail_on("failing");
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert_eq!(report.skipped, vec!["existing"]);
        assert_eq!(report.rolled_back, vec!["one"]);
        assert!(executor.is_marked_satisfied("existing"));
        assert!(!executor.is_marked_satisfied("one"));
    }

    #[test]
    fn apply_rejects_unsupported_host_before_executor_calls() {
        let mut executor = MockExecutor::new();
        let err = apply(&plan(), &mut executor, &unsupported_host_gate()).unwrap_err();
        assert!(matches!(err, CoreError::UnsupportedOs(_)));
        assert_eq!(executor.call_count(), 0);
        assert!(!executor.is_marked_satisfied("one"));
    }

    #[test]
    fn apply_dry_run_rejects_unsupported_host_before_executor_calls() {
        let mut executor = MockExecutor::dry_run();
        let err = apply(&plan(), &mut executor, &unsupported_host_gate()).unwrap_err();
        assert!(matches!(err, CoreError::UnsupportedOs(_)));
        assert_eq!(executor.call_count(), 0);
    }

    #[test]
    fn apply_rejects_app_os_mismatch_before_executor_calls() {
        let mut executor = MockExecutor::new();
        let err = apply(&plan(), &mut executor, &app_mismatch_gate()).unwrap_err();
        assert!(matches!(err, CoreError::UnsupportedAppOs { .. }));
        assert_eq!(executor.call_count(), 0);
    }

    #[test]
    fn rollback_rejects_unsupported_host_before_executor_calls() {
        let mut executor = MockExecutor::new();
        let err = rollback(&plan(), &mut executor, &unsupported_host_gate()).unwrap_err();
        assert!(matches!(err, CoreError::UnsupportedOs(_)));
        assert_eq!(executor.call_count(), 0);
        assert!(executor.rolled_back.is_empty());
    }

    #[test]
    fn rollback_rejects_app_os_mismatch_before_executor_calls() {
        let mut executor = MockExecutor::new();
        let err = rollback(&plan(), &mut executor, &app_mismatch_gate()).unwrap_err();
        assert!(matches!(err, CoreError::UnsupportedAppOs { .. }));
        assert_eq!(executor.call_count(), 0);
    }

    #[test]
    fn always_steps_run_on_every_apply_and_verify_ok() {
        let plan = Plan::new(
            "always",
            "Always",
            vec![Step::new(
                "run",
                "always runs",
                Action::Command {
                    program: "true".to_string(),
                    args: vec![],
                    sudo: false,
                },
                IdempotencyCheck::Always,
            )],
        );
        let mut executor = MockExecutor::new();
        let first = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(first.executed, vec!["run"]);
        assert!(first.verify.as_ref().unwrap().ok);
        let second = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(second.executed, vec!["run"]);
    }

    #[test]
    fn rollback_undoes_satisfied_steps() {
        let plan = plan();
        let mut executor = MockExecutor::new();
        let gate = supported_gate();
        apply(&plan, &mut executor, &gate).unwrap();
        let report = rollback(&plan, &mut executor, &gate).unwrap();
        assert_eq!(report.status, RollbackStatus::Complete);
        assert_eq!(report.rolled_back, vec!["two", "one"]);
        assert!(report.errors.is_empty());
        assert!(!executor.is_marked_satisfied("one"));
    }

    #[test]
    fn rollback_reports_partial_and_failed_errors() {
        let plan = plan();
        let mut executor = MockExecutor::new();
        let gate = supported_gate();
        apply(&plan, &mut executor, &gate).unwrap();
        executor = MockExecutor::with_satisfied(["one", "two"]).fail_rollback_on("two");
        let report = rollback(&plan, &mut executor, &gate).unwrap();
        assert_eq!(report.status, RollbackStatus::Partial);
        assert_eq!(report.rolled_back, vec!["one"]);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.errors[0].step_id, "two");

        let mut failing = MockExecutor::with_satisfied(["one", "two"])
            .fail_rollback_on("two")
            .fail_rollback_on("one");
        let report = rollback(&plan, &mut failing, &gate).unwrap();
        assert_eq!(report.status, RollbackStatus::Failed);
        assert!(report.rolled_back.is_empty());
        assert_eq!(report.errors.len(), 2);
    }

    #[test]
    fn verify_reports_missing_steps() {
        let plan = plan();
        let mut executor = MockExecutor::new();
        let report = verify(&plan, &mut executor).unwrap();
        assert!(!report.ok);
        assert_eq!(report.checks.len(), 2);
    }
    fn health_step(id: &str, interval_seconds: u32) -> Step {
        Step::new(
            id,
            "healthcheck",
            Action::Command {
                program: "true".to_string(),
                args: vec![],
                sudo: false,
            },
            IdempotencyCheck::CommandSucceeds {
                program: "true".to_string(),
                args: vec![],
            },
        )
        .with_read_only()
        .with_verify_retry(VerifyRetry::from_interval_seconds(interval_seconds))
    }

    #[test]
    fn verify_retries_transient_probe_failures_then_succeeds() {
        let plan = Plan::new("retry", "Retry", vec![health_step("health", 30)]);
        let mut executor = MockExecutor::new().satisfy_on_probe("health", 3);
        let report = verify(&plan, &mut executor).unwrap();
        assert!(report.ok);
        let probes = executor
            .calls
            .iter()
            .filter(|call| call.as_str() == "probe:health")
            .count();
        assert_eq!(probes, 3);
        assert_eq!(executor.waits_ms, vec![30_000, 30_000]);
    }

    #[test]
    fn verify_retry_attempts_are_bounded() {
        let plan = Plan::new("retry", "Retry", vec![health_step("health", 5)]);
        let mut executor = MockExecutor::new();
        let report = verify(&plan, &mut executor).unwrap();
        assert!(!report.ok);
        let probes = executor
            .calls
            .iter()
            .filter(|call| call.as_str() == "probe:health")
            .count();
        assert_eq!(probes, 5);
        assert_eq!(executor.waits_ms, vec![5_000, 5_000, 5_000, 5_000]);
    }

    #[test]
    fn apply_defers_verification_only_steps_until_verify() {
        let plan = Plan::new(
            "retry",
            "Retry",
            vec![step("install"), health_step("health", 30)],
        );
        let mut executor = MockExecutor::new().satisfy_on_probe("health", 2);
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::Applied);
        assert_eq!(report.executed, vec!["install"]);
        assert!(report.verify.as_ref().unwrap().ok);
        assert!(!executor.calls.iter().any(|call| call == "run:health"));
        assert_eq!(executor.waits_ms, vec![30_000]);
    }

    #[test]
    fn irreversible_step_never_reports_rolled_back() {
        let plan = Plan::new(
            "irreversible",
            "Irreversible",
            vec![
                Step::new(
                    "irreversible",
                    "irreversible",
                    Action::Command {
                        program: "true".to_string(),
                        args: vec![],
                        sudo: false,
                    },
                    IdempotencyCheck::Always,
                ),
                step("boom"),
            ],
        );
        let mut executor = MockExecutor::new().fail_on("boom");
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::RollbackFailed);
        assert_eq!(report.executed, vec!["irreversible"]);
        assert!(report.rolled_back.is_empty());
        assert_eq!(report.rollback_errors.len(), 1);
        assert_eq!(report.rollback_errors[0].step_id, "irreversible");
        assert!(report.rollback_errors[0].message.contains("irreversible"));
    }

    #[test]
    fn local_executor_keeps_irreversible_mutation_on_compensation() {
        let path = temp_marker("irreversible-file");
        let plan = Plan::new(
            "local-irreversible",
            "Local Irreversible",
            vec![
                Step::new(
                    "write",
                    "write file",
                    Action::WriteFile {
                        path: path.clone(),
                        contents: "keep".to_string(),
                    },
                    IdempotencyCheck::FileExists { path: path.clone() },
                ),
                Step::new(
                    "fail",
                    "failing command",
                    Action::Command {
                        program: "sh".to_string(),
                        args: vec!["-c".to_string(), "exit 1".to_string()],
                        sudo: false,
                    },
                    IdempotencyCheck::FileExists {
                        path: temp_marker("never"),
                    },
                ),
            ],
        );
        let mut executor = LocalExecutor::new(false);
        let report = apply(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, ApplyStatus::RollbackFailed);
        assert!(report.rolled_back.is_empty());
        assert_eq!(report.rollback_errors.len(), 1);
        assert!(path.exists(), "irreversible write must not be undone");
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn explicit_rollback_reports_irreversible_steps() {
        let plan = Plan::new(
            "uninstall",
            "Uninstall",
            vec![Step::new(
                "delete",
                "delete",
                Action::RemoveDir {
                    path: PathBuf::from("/tmp/unused"),
                },
                IdempotencyCheck::Always,
            )],
        );
        let mut executor = MockExecutor::new();
        let report = rollback(&plan, &mut executor, &supported_gate()).unwrap();
        assert_eq!(report.status, RollbackStatus::Failed);
        assert!(report.rolled_back.is_empty());
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].message.contains("irreversible"));
    }

    #[cfg(unix)]
    fn fake_docker_compensation(
        dir: &Path,
        run_stdout: &str,
        inspect_output: &str,
        rm_log: &Path,
    ) -> String {
        use std::os::unix::fs::PermissionsExt;

        let script = dir.join("docker");
        let body = format!(
            r#"#!/bin/sh
if [ "$1" = "run" ]; then
  printf '%s\n' '{run_stdout}'
  exit 0
fi
if [ "$1" = "inspect" ]; then
  printf '%s\n' '{inspect_output}'
  exit 0
fi
if [ "$1" = "rm" ]; then
  printf '%s\n' "$@" > "{log}"
  exit 0
fi
exit 1
"#,
            log = rm_log.display(),
            run_stdout = run_stdout,
            inspect_output = inspect_output,
        );
        std::fs::write(&script, body).unwrap();
        let mut permissions = std::fs::metadata(&script).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).unwrap();
        script.display().to_string()
    }

    #[cfg(unix)]
    fn managed_install_compensation_plan() -> Plan {
        let install = Step::new(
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
        });
        let fail = Step::new(
            "fail-after-install",
            "fail after install",
            Action::Command {
                program: "false".to_string(),
                args: vec![],
                sudo: false,
            },
            IdempotencyCheck::Always,
        );
        Plan::new("managed-demo", "Managed Demo", vec![install, fail])
    }

    #[cfg(unix)]
    #[test]
    fn compensation_removes_managed_container_by_bound_immutable_id() {
        let dir = temp_marker("compensate-ok");
        std::fs::create_dir_all(&dir).unwrap();
        let rm_log = dir.join("rm.log");
        let docker = fake_docker_compensation(
            &dir,
            STARTED_ID,
            &format!("{STARTED_ID}|tuxup|demo"),
            &rm_log,
        );
        let mut executor = LocalExecutor::with_docker_program(false, docker);
        let report = apply(
            &managed_install_compensation_plan(),
            &mut executor,
            &supported_gate(),
        )
        .unwrap();

        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert_eq!(report.rolled_back, vec!["install-demo"]);
        assert!(report.rollback_errors.is_empty());
        let recorded = std::fs::read_to_string(&rm_log).unwrap();
        assert_eq!(
            recorded.lines().collect::<Vec<_>>(),
            vec!["rm", "-f", STARTED_ID]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn empty_docker_run_stdout_reports_unverified_identity_and_manual_recovery() {
        let dir = temp_marker("compensate-empty-id");
        std::fs::create_dir_all(&dir).unwrap();
        let rm_log = dir.join("rm.log");
        let docker = fake_docker_compensation(&dir, "", "", &rm_log);
        let mut executor = LocalExecutor::with_docker_program(false, docker);
        let report = apply(
            &managed_install_compensation_plan(),
            &mut executor,
            &supported_gate(),
        )
        .unwrap();

        assert_eq!(report.status, ApplyStatus::RollbackFailed);
        assert_eq!(report.executed, vec!["install-demo"]);
        assert!(report.rolled_back.is_empty());
        assert_eq!(report.rollback_errors.len(), 1);
        assert!(
            report.rollback_errors[0]
                .message
                .contains("unverified immutable id"),
            "{:?}",
            report.rollback_errors
        );
        assert!(
            report.rollback_errors[0]
                .message
                .contains("manual recovery is required"),
            "{:?}",
            report.rollback_errors
        );
        assert!(
            report
                .error
                .as_deref()
                .is_some_and(|message| message.contains("manual recovery is required")),
            "{:?}",
            report.error
        );
        assert!(executor.bound_container_id("demo").is_none());
        assert!(
            !rm_log.exists(),
            "unverified container identity must not trigger removal"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn compensation_refuses_removal_when_container_id_drifts() {
        let dir = temp_marker("compensate-id-drift");
        std::fs::create_dir_all(&dir).unwrap();
        let rm_log = dir.join("rm.log");
        let docker = fake_docker_compensation(
            &dir,
            STARTED_ID,
            &format!("{REPLACEMENT_ID}|tuxup|demo"),
            &rm_log,
        );
        let mut executor = LocalExecutor::with_docker_program(false, docker);
        let report = apply(
            &managed_install_compensation_plan(),
            &mut executor,
            &supported_gate(),
        )
        .unwrap();

        assert_eq!(report.status, ApplyStatus::RollbackFailed);
        assert!(report.rolled_back.is_empty());
        assert_eq!(report.rollback_errors.len(), 1);
        assert!(
            report.rollback_errors[0].message.contains("identity drift"),
            "{:?}",
            report.rollback_errors
        );
        assert!(
            !rm_log.exists(),
            "drifted container must never be removed by compensation"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn compensation_refuses_removal_when_ownership_labels_drift() {
        let dir = temp_marker("compensate-owner-drift");
        std::fs::create_dir_all(&dir).unwrap();
        let rm_log = dir.join("rm.log");
        let docker = fake_docker_compensation(
            &dir,
            STARTED_ID,
            &format!("{STARTED_ID}|tuxup|other"),
            &rm_log,
        );
        let mut executor = LocalExecutor::with_docker_program(false, docker);
        let report = apply(
            &managed_install_compensation_plan(),
            &mut executor,
            &supported_gate(),
        )
        .unwrap();

        assert_eq!(report.status, ApplyStatus::RollbackFailed);
        assert!(report.rolled_back.is_empty());
        assert_eq!(report.rollback_errors.len(), 1);
        assert!(
            report.rollback_errors[0]
                .message
                .contains("not managed by tuxup"),
            "{:?}",
            report.rollback_errors
        );
        assert!(
            !rm_log.exists(),
            "ownership-drifted container must never be removed by compensation"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn post_verify_cleanup_runs_only_after_verification_passes_and_skips_on_verify_failure() {
        let plan = Plan::new(
            "cleanup-lifecycle",
            "Cleanup Lifecycle",
            vec![
                Step::new(
                    "mutate",
                    "Mutate state",
                    Action::Command {
                        program: "true".to_string(),
                        args: vec![],
                        sudo: false,
                    },
                    IdempotencyCheck::Always,
                )
                .with_rollback(Action::Command {
                    program: "true".to_string(),
                    args: vec![],
                    sudo: false,
                }),
                Step::new(
                    "verify-probe",
                    "Deferred probe",
                    Action::Command {
                        program: "true".to_string(),
                        args: vec![],
                        sudo: false,
                    },
                    IdempotencyCheck::CommandSucceeds {
                        program: "true".to_string(),
                        args: vec![],
                    },
                )
                .with_read_only()
                .with_verify_retry(crate::action::VerifyRetry::new(1, 1)),
                Step::new(
                    "cleanup-backup",
                    "Post-verify cleanup",
                    Action::Command {
                        program: "true".to_string(),
                        args: vec![],
                        sudo: false,
                    },
                    IdempotencyCheck::Always,
                )
                .with_post_verify_cleanup(),
            ],
        );

        let mut fail_exec = MockExecutor::new().fail_probe_on("verify-probe");
        let r_fail = apply(&plan, &mut fail_exec, &supported_gate()).unwrap();
        assert_eq!(r_fail.status, ApplyStatus::RolledBack);
        assert!(!r_fail.executed.contains(&"cleanup-backup".to_string()));
        assert!(r_fail.rolled_back.contains(&"mutate".to_string()));

        let mut ok_exec = MockExecutor::new();
        ok_exec.mark_satisfied("verify-probe");
        let r_ok = apply(&plan, &mut ok_exec, &supported_gate()).unwrap();
        assert_eq!(r_ok.status, ApplyStatus::Applied);
        assert!(r_ok.executed.contains(&"cleanup-backup".to_string()));

        let mut cleanup_fail_exec = MockExecutor::new().fail_on("cleanup-backup");
        cleanup_fail_exec.mark_satisfied("verify-probe");
        let r_cleanup_fail = apply(&plan, &mut cleanup_fail_exec, &supported_gate()).unwrap();
        assert_eq!(r_cleanup_fail.status, ApplyStatus::Applied);
        assert_eq!(r_cleanup_fail.rollback_errors.len(), 1);
        assert_eq!(r_cleanup_fail.rollback_errors[0].step_id, "cleanup-backup");
    }
}
