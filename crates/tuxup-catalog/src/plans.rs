use tuxup_core::{Action, IdempotencyCheck, Plan, Step, VerifyRetry};

use crate::error::CatalogError;
use crate::schema::{App, Catalog, UninstallStep};

/// Build the deterministic install plan for a catalog application.
pub fn build_plan(app: &App) -> Plan {
    let mut steps = Vec::new();
    steps.push(Step::new(
        format!("guard-{}", app.id),
        format!("Verify {} is not an unmanaged container", app.name),
        Action::CheckContainerOwnership {
            container: app.id.clone(),
            app_id: app.id.clone(),
            sudo: app.sudo,
            require_exists: false,
        },
        IdempotencyCheck::Always,
    ));

    let mut args = vec![
        "run".to_string(),
        "-d".to_string(),
        "--name".to_string(),
        app.id.clone(),
        "--restart".to_string(),
        "unless-stopped".to_string(),
        "--label".to_string(),
        "managed-by=tuxup".to_string(),
        "--label".to_string(),
        format!("tuxup.app={}", app.id),
    ];
    for port in &app.ports {
        args.push("-p".to_string());
        args.push(port.to_string());
    }
    for volume in &app.volumes {
        args.push("-v".to_string());
        args.push(volume.clone());
    }
    args.push(app.image.clone());

    let running = IdempotencyCheck::CommandOutputEquals {
        program: "docker".to_string(),
        args: vec![
            "inspect".to_string(),
            "-f".to_string(),
            "{{.State.Running}}|{{index .Config.Labels \"managed-by\"}}|{{index .Config.Labels \"tuxup.app\"}}".to_string(),
            app.id.clone(),
        ],
        expected: format!("true|tuxup|{}", app.id),
    };

    let install = Step::new(
        format!("install-{}", app.id),
        format!("Start {} container", app.name),
        Action::Command {
            program: "docker".to_string(),
            args,
            sudo: app.sudo,
        },
        running,
    )
    .with_rollback(Action::RemoveManagedContainer {
        name: app.id.clone(),
        app_id: app.id.clone(),
    });
    steps.push(install);

    if let Some(healthcheck) = &app.healthcheck {
        let probe = IdempotencyCheck::CommandSucceeds {
            program: "sh".to_string(),
            args: vec!["-c".to_string(), healthcheck.command.clone()],
        };
        steps.push(
            Step::new(
                format!("healthcheck-{}", app.id),
                format!("Verify {} healthcheck", app.name),
                Action::Command {
                    program: "sh".to_string(),
                    args: vec!["-c".to_string(), healthcheck.command.clone()],
                    sudo: app.sudo,
                },
                probe,
            )
            .with_read_only()
            .with_verify_retry(VerifyRetry::from_interval_seconds(
                healthcheck.interval_seconds,
            )),
        );
    }

    Plan::new(app.id.clone(), app.name.clone(), steps)
}

/// Build the clean uninstall plan declared by a catalog application.
pub fn build_uninstall_plan(app: &App) -> Result<Plan, CatalogError> {
    if app.uninstall.is_empty() {
        return Err(CatalogError::EmptyUninstallPlan(app.id.clone()));
    }

    let mut errors = Vec::new();
    for step in &app.uninstall {
        if let Err(reason) = step.validate_for_app(&app.id) {
            errors.push(reason);
        }
    }
    if !errors.is_empty() {
        return Err(CatalogError::Validation(errors));
    }

    let mut steps = Vec::with_capacity(app.uninstall.len() + 1);
    steps.push(Step::new(
        format!("guard-uninstall-{}", app.id),
        format!("Verify {} container ownership before uninstall", app.name),
        Action::CheckContainerOwnership {
            container: app.id.clone(),
            app_id: app.id.clone(),
            sudo: app.sudo,
            require_exists: true,
        },
        IdempotencyCheck::Always,
    ));
    for (index, uninstall) in app.uninstall.iter().enumerate() {
        let command = uninstall.canonical_command(&app.id);
        steps.push(
            Step::new(
                format!("uninstall-{}-{index}", app.id),
                format!("Uninstall {}: {command}", app.name),
                uninstall_action(app, uninstall),
                IdempotencyCheck::Always,
            )
            .with_sudo(app.sudo),
        );
    }
    Ok(Plan::new(
        format!("{}-uninstall", app.id),
        app.name.clone(),
        steps,
    ))
}

fn uninstall_action(app: &App, step: &UninstallStep) -> Action {
    match step {
        UninstallStep::RemoveManagedContainer
        | UninstallStep::DockerRmForce { .. }
        | UninstallStep::DockerRmForceLong { .. } => Action::RemoveManagedContainer {
            name: app.id.clone(),
            app_id: app.id.clone(),
        },
        UninstallStep::RmRf { path } => command_action(app, "rm", ["-rf", path]),
        UninstallStep::RmF { path } => command_action(app, "rm", ["-f", path]),
        UninstallStep::SystemctlDisableNow { unit } => {
            command_action(app, "systemctl", ["disable", "--now", unit])
        }
        UninstallStep::SystemctlDisable { unit } => {
            command_action(app, "systemctl", ["disable", unit])
        }
        UninstallStep::SystemctlStop { unit } => command_action(app, "systemctl", ["stop", unit]),
        UninstallStep::Unsupported { .. } => {
            unreachable!("uninstall steps are validated before actions are built")
        }
    }
}

fn command_action<const N: usize>(app: &App, program: &str, args: [&str; N]) -> Action {
    Action::Command {
        program: program.to_string(),
        args: args.into_iter().map(ToString::to_string).collect(),
        sudo: app.sudo,
    }
}

/// Resolve an app id to a plan, failing clearly when unknown.
pub fn plan_for(catalog: &Catalog, app_id: &str) -> Result<Plan, CatalogError> {
    let app = catalog
        .app(app_id)
        .ok_or_else(|| CatalogError::UnknownApp(app_id.to_string()))?;
    Ok(build_plan(app))
}

/// Resolve an app id to its clean uninstall plan.
pub fn uninstall_plan_for(catalog: &Catalog, app_id: &str) -> Result<Plan, CatalogError> {
    let app = catalog
        .app(app_id)
        .ok_or_else(|| CatalogError::UnknownApp(app_id.to_string()))?;
    build_uninstall_plan(app)
}
