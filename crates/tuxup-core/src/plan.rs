use serde::Serialize;

use crate::action::{Action, Step};

/// A deterministic, ordered set of steps for one application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub id: String,
    pub app_id: String,
    pub app_name: String,
    pub steps: Vec<Step>,
}

impl Plan {
    pub fn new(app_id: impl Into<String>, app_name: impl Into<String>, steps: Vec<Step>) -> Self {
        let app_id = app_id.into();
        Self {
            id: format!("plan-{app_id}"),
            app_id,
            app_name: app_name.into(),
            steps,
        }
    }

    pub fn requires_sudo(&self) -> bool {
        self.steps.iter().any(|step| step.sudo)
    }
}

/// A human-readable, side-effect-free description of what a plan would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChangePreview {
    pub plan_id: String,
    pub app_id: String,
    pub app_name: String,
    pub requires_sudo: bool,
    pub already_satisfied: bool,
    pub steps: Vec<StepPreview>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepPreview {
    pub id: String,
    pub description: String,
    pub sudo: bool,
    pub action: String,
    pub rollback: Option<String>,
    pub satisfied: bool,
}

impl StepPreview {
    pub fn from_step(step: &Step, satisfied: bool) -> Self {
        Self {
            id: step.id.clone(),
            description: step.description.clone(),
            sudo: step.sudo,
            action: step.action.to_string(),
            rollback: step.rollback.as_ref().map(Action::to_string),
            satisfied,
        }
    }
}
