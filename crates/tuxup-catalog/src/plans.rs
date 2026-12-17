use tuxup_core::{Action, IdempotencyCheck, Plan, Step, VerifyRetry};

use crate::error::CatalogError;
use crate::schema::{invokes_docker_rm_command, is_managed_container_remove_command, App, Catalog};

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
    let commands: Vec<&String> = app
        .uninstall
        .iter()
        .filter(|command| !command.trim().is_empty())
        .collect();
    if commands.is_empty() {
        return Err(CatalogError::EmptyUninstallPlan(app.id.clone()));
    }

    for command in &commands {
        if invokes_docker_rm_command(command)
            && !is_managed_container_remove_command(&app.id, command)
        {
            return Err(CatalogError::Validation(vec![format!(
                "app `{}` uninstall command `{command}` must remove the managed container as `docker rm -f {}` or `docker rm --force {}`",
                app.id, app.id, app.id
            )]));
        }
    }

    let mut steps = Vec::with_capacity(commands.len() + 1);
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
    for (index, command) in commands.into_iter().enumerate() {
        let action = uninstall_action(app, command);
        steps.push(
            Step::new(
                format!("uninstall-{}-{index}", app.id),
                format!("Uninstall {}: {command}", app.name),
                action,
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

fn uninstall_action(app: &App, command: &str) -> Action {
    if is_managed_container_remove_command(&app.id, command) {
        return Action::RemoveManagedContainer {
            name: app.id.clone(),
            app_id: app.id.clone(),
        };
    }

    let mut parts = command.split_whitespace();
    let program = parts.next().unwrap_or_default().to_string();
    let args = parts.map(ToString::to_string).collect();
    Action::Command {
        program,
        args,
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
