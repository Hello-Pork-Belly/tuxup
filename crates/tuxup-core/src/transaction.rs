use serde::Serialize;

use crate::action::{IdempotencyCheck, Step};
use crate::error::CoreError;
use crate::executor::SystemExecutor;
use crate::plan::{ChangePreview, Plan, StepPreview};

/// Result of an apply/rollback transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyStatus {
    Applied,
    DryRun,
    RolledBack,
    Failed,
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
    pub rolled_back: Vec<String>,
    pub skipped: Vec<String>,
}

/// Build a side-effect-free preview, probing each step's idempotency check.
pub fn preview(plan: &Plan, executor: &mut dyn SystemExecutor) -> Result<ChangePreview, CoreError> {
    let mut steps = Vec::with_capacity(plan.steps.len());
    for step in &plan.steps {
        let satisfied = executor
            .is_satisfied(step)
            .map_err(|source| CoreError::StepFailed {
                step: step.id.clone(),
                source,
            })?;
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
/// When the executor reports dry-run, no action is performed and the report
/// status is [`ApplyStatus::DryRun`]. On failure, previously applied steps are
/// rolled back in reverse order.
pub fn apply(plan: &Plan, executor: &mut dyn SystemExecutor) -> Result<ApplyReport, CoreError> {
    let dry_run = executor.dry_run();
    let mut executed = Vec::new();
    let mut skipped = Vec::new();
    let mut applied_steps: Vec<&Step> = Vec::new();

    for step in &plan.steps {
        let satisfied = executor
            .is_satisfied(step)
            .map_err(|source| CoreError::StepFailed {
                step: step.id.clone(),
                source,
            })?;
        if satisfied {
            skipped.push(step.id.clone());
            continue;
        }

        match executor.run(step) {
            Ok(()) => {
                executed.push(step.id.clone());
                applied_steps.push(step);
            }
            Err(source) => {
                let mut rolled_back = Vec::new();
                for applied in applied_steps.iter().rev() {
                    if executor.rollback(applied).is_ok() {
                        rolled_back.push(applied.id.clone());
                    }
                }
                return Ok(ApplyReport {
                    plan_id: plan.id.clone(),
                    app_id: plan.app_id.clone(),
                    dry_run,
                    status: ApplyStatus::RolledBack,
                    executed,
                    skipped,
                    rolled_back,
                    error: Some(source.to_string()),
                    verify: None,
                });
            }
        }
    }

    if dry_run {
        return Ok(ApplyReport {
            plan_id: plan.id.clone(),
            app_id: plan.app_id.clone(),
            dry_run,
            status: ApplyStatus::DryRun,
            executed,
            skipped,
            rolled_back: Vec::new(),
            error: None,
            verify: None,
        });
    }

    let verify = verify(plan, executor)?;
    let status = if verify.ok {
        ApplyStatus::Applied
    } else {
        ApplyStatus::Failed
    };

    Ok(ApplyReport {
        plan_id: plan.id.clone(),
        app_id: plan.app_id.clone(),
        dry_run,
        status,
        executed,
        skipped,
        rolled_back: Vec::new(),
        error: None,
        verify: Some(verify),
    })
}

/// Re-evaluate every idempotency probe after apply.
pub fn verify(plan: &Plan, executor: &mut dyn SystemExecutor) -> Result<VerifyReport, CoreError> {
    let mut checks = Vec::with_capacity(plan.steps.len());
    for step in &plan.steps {
        // `Always` steps have no probe; a successful apply is the postcondition.
        let ok = if matches!(step.idempotency, IdempotencyCheck::Always) {
            true
        } else {
            executor
                .is_satisfied(step)
                .map_err(|source| CoreError::StepFailed {
                    step: step.id.clone(),
                    source,
                })?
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

/// Roll back steps in reverse order, skipping those already satisfied as absent.
pub fn rollback(
    plan: &Plan,
    executor: &mut dyn SystemExecutor,
) -> Result<RollbackReport, CoreError> {
    let dry_run = executor.dry_run();
    let mut rolled_back = Vec::new();
    let mut skipped = Vec::new();

    for step in plan.steps.iter().rev() {
        let satisfied = executor
            .is_satisfied(step)
            .map_err(|source| CoreError::StepFailed {
                step: step.id.clone(),
                source,
            })?;
        if !satisfied && !matches!(step.idempotency, IdempotencyCheck::Always) {
            skipped.push(step.id.clone());
            continue;
        }
        executor
            .rollback(step)
            .map_err(|source| CoreError::StepFailed {
                step: step.id.clone(),
                source,
            })?;
        rolled_back.push(step.id.clone());
    }

    Ok(RollbackReport {
        plan_id: plan.id.clone(),
        app_id: plan.app_id.clone(),
        dry_run,
        rolled_back,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::{Action, IdempotencyCheck, Step};
    use crate::executor::MockExecutor;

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
                path: std::path::PathBuf::from(format!("/nonexistent/{id}")),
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

    #[test]
    fn preview_lists_pending_steps() {
        let plan = plan();
        let mut executor = MockExecutor::new();
        let preview = preview(&plan, &mut executor).unwrap();
        assert_eq!(preview.steps.len(), 2);
        assert!(!preview.already_satisfied);
        assert!(preview.steps.iter().all(|step| !step.satisfied));
        assert!(preview.steps[0].rollback.is_some());
    }

    #[test]
    fn apply_then_reapply_is_idempotent() {
        let plan = plan();
        let mut executor = MockExecutor::new();

        let first = apply(&plan, &mut executor).unwrap();
        assert_eq!(first.status, ApplyStatus::Applied);
        assert_eq!(first.executed, vec!["one", "two"]);
        assert!(first.verify.as_ref().unwrap().ok);

        let second = apply(&plan, &mut executor).unwrap();
        assert_eq!(second.status, ApplyStatus::Applied);
        assert!(second.executed.is_empty());
        assert_eq!(second.skipped, vec!["one", "two"]);
    }

    #[test]
    fn dry_run_does_not_satisfy_steps() {
        let plan = plan();
        let mut executor = MockExecutor::dry_run();
        let report = apply(&plan, &mut executor).unwrap();
        assert_eq!(report.status, ApplyStatus::DryRun);
        assert!(report.dry_run);
        assert_eq!(report.executed, vec!["one", "two"]);
        assert!(!executor.is_marked_satisfied("one"));
        assert!(report.verify.is_none());
    }

    #[test]
    fn failure_rolls_back_applied_steps() {
        let plan = plan();
        let mut executor = MockExecutor::new().fail_on("two");
        let report = apply(&plan, &mut executor).unwrap();
        assert_eq!(report.status, ApplyStatus::RolledBack);
        assert_eq!(report.executed, vec!["one"]);
        assert_eq!(report.rolled_back, vec!["one"]);
        assert!(report.error.is_some());
        assert!(!executor.is_marked_satisfied("one"));
    }

    #[test]
    fn rollback_undoes_satisfied_steps() {
        let plan = plan();
        let mut executor = MockExecutor::new();
        apply(&plan, &mut executor).unwrap();
        let report = rollback(&plan, &mut executor).unwrap();
        assert_eq!(report.rolled_back, vec!["two", "one"]);
        assert!(!executor.is_marked_satisfied("one"));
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
        let first = apply(&plan, &mut executor).unwrap();
        assert_eq!(first.executed, vec!["run"]);
        assert!(first.verify.as_ref().unwrap().ok);
        let second = apply(&plan, &mut executor).unwrap();
        assert_eq!(second.executed, vec!["run"]);
    }

    #[test]
    fn verify_reports_missing_steps() {
        let plan = plan();
        let mut executor = MockExecutor::new();
        let report = verify(&plan, &mut executor).unwrap();
        assert!(!report.ok);
        assert_eq!(report.checks.len(), 2);
    }
}
