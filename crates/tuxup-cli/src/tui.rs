use std::io::stdout;
use std::path::PathBuf;
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use tuxup_catalog::{build_compose_plan_with_deployment_option, uninstall_plan_for, App, Catalog};
use tuxup_core::{
    apply, build_backup_plan, build_docker_install_plan, build_harden_plan,
    build_proxy_engine_plan_with_installed, build_restore_plan, preview, rollback, ApplyStatus,
    BackupConfig, ChangePreview, DockerConfig, ExecutionGate, HardenConfig, LocalExecutor,
    MockExecutor, ProxyEngine, ProxyEngineConfig, SslMode, StateFile, StateLock, StepReversibility,
    SystemExecutor,
};
use tuxup_i18n::{visible_apps, I18n, Lang};

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
    }
}

const CORE_VIEWS: [&str; 5] = [
    "Hardening",
    "Docker",
    "Web / Proxy",
    "SSL",
    "Backup / Restore",
];

struct TuiApp<'a> {
    catalog: &'a Catalog,
    i18n: I18n,
    category_index: usize,
    app_index: usize,
    workflow: Workflow,
    result: Option<String>,
    cached_preview: Option<ChangePreview>,
    deployment_option: Option<String>,
    uninstall_selected: bool,
    os_override: Option<tuxup_core::SupportedOs>,
    state_path: PathBuf,
    #[cfg(test)]
    test_state_dir: Option<PathBuf>,
    executor: Box<dyn SystemExecutor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Workflow {
    Browse,
    Confirm,
    Result,
}

impl<'a> TuiApp<'a> {
    fn new(catalog: &'a Catalog, lang: Lang) -> Self {
        Self {
            catalog,
            i18n: I18n::new(lang),
            category_index: 0,
            app_index: 0,
            workflow: Workflow::Browse,
            result: None,
            cached_preview: None,
            deployment_option: None,
            uninstall_selected: false,
            os_override: None,
            state_path: StateFile::default_path(),
            #[cfg(test)]
            test_state_dir: None,
            executor: Box::new(LocalExecutor::new(false)),
        }
    }

    #[cfg(test)]
    fn with_test_executor(mut self, executor: impl SystemExecutor + 'static) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT_TEST_STATE: AtomicUsize = AtomicUsize::new(0);
        let test_dir = std::env::temp_dir().join(format!(
            "tuxup-tui-test-{}-{}",
            std::process::id(),
            NEXT_TEST_STATE.fetch_add(1, Ordering::Relaxed)
        ));
        self.state_path = test_dir.join("state.json");
        self.test_state_dir = Some(test_dir);
        self.executor = Box::new(executor);
        self.os_override = Some(tuxup_core::SupportedOs::DebianBookworm);
        self
    }

    #[cfg(test)]
    fn with_state_path(mut self, path: PathBuf) -> Self {
        self.state_path = path;
        self
    }

    fn current_category(&self) -> Option<&'a tuxup_catalog::Category> {
        self.catalog.categories.get(self.category_index)
    }

    fn current_apps(&self) -> Vec<&'a App> {
        let Some(category) = self.current_category() else {
            return Vec::new();
        };
        visible_apps(self.catalog, self.i18n.lang())
            .into_iter()
            .filter(|app| app.category == category.id)
            .collect()
    }

    fn current_app(&self) -> Option<&'a App> {
        self.current_apps().get(self.app_index).copied()
    }

    fn handle_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('q') => return true,
            KeyCode::Esc if self.workflow == Workflow::Browse => return true,
            KeyCode::Char('l') => {
                self.i18n.toggle();
            }
            KeyCode::Enter if self.workflow == Workflow::Browse => {
                self.result = None;
                self.cached_preview = None;
                match self.selected_plan().and_then(|plan| {
                    let mut executor = MockExecutor::dry_run();
                    preview(&plan, &mut executor).map_err(|error| error.to_string())
                }) {
                    Ok(change_preview) => {
                        self.cached_preview = Some(change_preview);
                        self.workflow = Workflow::Confirm;
                    }
                    Err(error) => self.result = Some(format!("Preview failed: {error}")),
                }
            }
            KeyCode::Enter => {
                self.workflow = Workflow::Browse;
                self.cached_preview = None;
            }
            KeyCode::Char('o') if self.current_app().is_some() => {
                self.deployment_option = Some(
                    if self.deployment_option.as_deref() == Some("openlitespeed-lscache") {
                        "lightweight-caddy-nginx"
                    } else {
                        "openlitespeed-lscache"
                    }
                    .to_string(),
                );
                self.cached_preview = None;
                self.workflow = Workflow::Browse;
            }
            KeyCode::Char('u') if self.current_app().is_some() => {
                self.uninstall_selected = !self.uninstall_selected;
                self.cached_preview = None;
                self.workflow = Workflow::Browse;
            }
            KeyCode::Char('n') | KeyCode::Esc if self.workflow == Workflow::Confirm => {
                self.workflow = Workflow::Result;
                self.result = Some(self.i18n.t("tui.cancelled").to_string());
            }
            KeyCode::Char('y') if self.workflow == Workflow::Confirm => self.execute(false, false),
            KeyCode::Char('d') if self.workflow == Workflow::Confirm => self.execute(true, false),
            KeyCode::Char('r') if self.workflow == Workflow::Confirm => self.execute(false, true),
            KeyCode::Left | KeyCode::BackTab => {
                let len = self.catalog.categories.len() + CORE_VIEWS.len();
                if len > 0 {
                    self.category_index = (self.category_index + len - 1) % len;
                    self.app_index = 0;
                    self.uninstall_selected = false;
                    self.cached_preview = None;
                    self.workflow = Workflow::Browse;
                }
            }
            KeyCode::Right | KeyCode::Tab => {
                let len = self.catalog.categories.len() + CORE_VIEWS.len();
                if len > 0 {
                    self.category_index = (self.category_index + 1) % len;
                    self.app_index = 0;
                    self.uninstall_selected = false;
                    self.cached_preview = None;
                    self.workflow = Workflow::Browse;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = self.current_apps().len();
                if len == 0 && self.category_index >= self.catalog.categories.len() {
                    let options = match self.category_index - self.catalog.categories.len() {
                        2 => 3,
                        3 | 4 => 2,
                        _ => 1,
                    };
                    self.app_index = (self.app_index + 1) % options;
                }
                if len > 0 {
                    self.app_index = (self.app_index + 1) % len;
                    self.cached_preview = None;
                }
                self.uninstall_selected = false;
                self.cached_preview = None;
                self.workflow = Workflow::Browse;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                let len = self.current_apps().len();
                if len == 0 && self.category_index >= self.catalog.categories.len() {
                    let options = match self.category_index - self.catalog.categories.len() {
                        2 => 3,
                        3 | 4 => 2,
                        _ => 1,
                    };
                    self.app_index = (self.app_index + options - 1) % options;
                }
                if len > 0 {
                    self.app_index = (self.app_index + len - 1) % len;
                    self.cached_preview = None;
                }
                self.uninstall_selected = false;
                self.cached_preview = None;
                self.workflow = Workflow::Browse;
            }
            _ => {}
        }
        false
    }

    fn selected_plan(&self) -> Result<tuxup_core::Plan, String> {
        if let Some(app) = self.current_app() {
            if self.uninstall_selected {
                return uninstall_plan_for(self.catalog, &app.id)
                    .map_err(|error| error.to_string());
            }
            return build_compose_plan_with_deployment_option(
                app,
                &[],
                &[],
                None,
                self.deployment_option.as_deref(),
            )
            .map_err(|error| error.to_string());
        }
        let view = self
            .category_index
            .saturating_sub(self.catalog.categories.len());
        let os = tuxup_core::SupportedOs::DebianBookworm;
        match view {
            0 => build_harden_plan(&HardenConfig::new(22, "/root/.ssh/authorized_keys"), os)
                .map_err(|error| error.to_string()),
            1 => build_docker_install_plan(&DockerConfig::default(), os)
                .map_err(|error| error.to_string()),
            2 => {
                let engine =
                    [ProxyEngine::Caddy, ProxyEngine::Nginx, ProxyEngine::Ols][self.app_index % 3];
                let ssl = SslMode::Acme;
                build_proxy_engine_plan_with_installed(
                    &ProxyEngineConfig {
                        engine,
                        ssl,
                        domain: Some("site.example.invalid".to_string()),
                        email: Some("operator@example.invalid".to_string()),
                        upstream: Some("localhost:8080".to_string()),
                        ..ProxyEngineConfig::default()
                    },
                    None,
                )
                .map_err(|error| error.to_string())
            }
            3 => {
                let ssl = if self.app_index % 2 == 0 {
                    SslMode::Acme
                } else {
                    SslMode::CloudflareOrigin
                };
                build_proxy_engine_plan_with_installed(
                    &ProxyEngineConfig {
                        engine: ProxyEngine::Caddy,
                        ssl,
                        certificate_path: (ssl == SslMode::CloudflareOrigin)
                            .then(|| "/etc/tuxup/origin.crt".into()),
                        private_key_path: (ssl == SslMode::CloudflareOrigin)
                            .then(|| "/etc/tuxup/origin.key".into()),
                        domain: Some("site.example.invalid".to_string()),
                        email: Some("operator@example.invalid".to_string()),
                        upstream: Some("localhost:8080".to_string()),
                        ..ProxyEngineConfig::default()
                    },
                    None,
                )
                .map_err(|error| error.to_string())
            }
            4 => {
                if self.app_index % 2 == 0 {
                    build_backup_plan(&BackupConfig {
                        state_dir: "/var/lib/tuxup".into(),
                        proxy_dir: "/etc/caddy".into(),
                        apps_dir: "/opt/tuxup".into(),
                        output_archive: "/var/backups/tuxup-snapshot.tar.gz".into(),
                    })
                    .map_err(|error| error.to_string())
                } else {
                    build_restore_plan(
                        "/var/backups/tuxup-snapshot.tar.gz".as_ref(),
                        &"0".repeat(64),
                        "/".as_ref(),
                    )
                    .map_err(|error| error.to_string())
                }
            }
            _ => Err("unknown infrastructure view".to_string()),
        }
    }

    fn execute(&mut self, dry_run: bool, do_rollback: bool) {
        let plan = match self.selected_plan() {
            Ok(plan) => plan,
            Err(error) => {
                self.result = Some(format!("Plan failed: {error}"));
                self.workflow = Workflow::Result;
                return;
            }
        };
        let supported_os = self
            .current_app()
            .map(|app| app.supported_os.clone())
            .unwrap_or_else(|| vec!["debian-12".to_string(), "ubuntu-24.04".to_string()]);
        let os = match self
            .os_override
            .map(Ok)
            .unwrap_or_else(tuxup_core::detect_current)
            .or_else(|_| {
                if dry_run {
                    Ok(tuxup_core::SupportedOs::DebianBookworm)
                } else {
                    Err(tuxup_core::CoreError::UnsupportedOs(
                        "unable to detect host OS".to_string(),
                    ))
                }
            }) {
            Ok(os) => os,
            Err(error) => {
                self.result = Some(format!("Execution failed: {error}"));
                self.workflow = Workflow::Result;
                return;
            }
        };
        let gate = ExecutionGate::new(ExecutionGate::allow(os).os_info, supported_os);
        let uninstall_selected = self.uninstall_selected && self.current_app().is_some();
        let live_lock = if dry_run {
            None
        } else {
            match StateLock::acquire(&self.state_path) {
                Ok(lock) => Some(lock),
                Err(error) => {
                    self.result = Some(format!("Execution failed: {error}"));
                    self.workflow = Workflow::Result;
                    return;
                }
            }
        };
        let mut state = if dry_run {
            None
        } else {
            match StateFile::load(&self.state_path) {
                Ok(state) => Some(state),
                Err(error) => {
                    self.result = Some(format!("Execution failed: {error}"));
                    self.workflow = Workflow::Result;
                    return;
                }
            }
        };
        if uninstall_selected {
            if let Some(state) = state.as_ref() {
                if let Err(error) = ensure_managed(state, &plan.app_id) {
                    self.result = Some(format!("Execution failed: {error}"));
                    self.workflow = Workflow::Result;
                    return;
                }
            }
        }
        let result = if dry_run {
            let mut executor = MockExecutor::dry_run();
            if do_rollback {
                rollback(&plan, &mut executor, &gate).map(|report| {
                    (
                        "Dry-run rollback",
                        serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_string()),
                    )
                })
            } else {
                apply(&plan, &mut executor, &gate).map(|report| {
                    (
                        "Dry-run apply",
                        serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_string()),
                    )
                })
            }
        } else if do_rollback {
            rollback(&plan, self.executor.as_mut(), &gate).map(|report| {
                (
                    "Rollback",
                    serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_string()),
                )
            })
        } else {
            apply(&plan, self.executor.as_mut(), &gate).map(|report| {
                if report.status == ApplyStatus::Applied {
                    if let Some(state) = state.as_mut() {
                        if uninstall_selected {
                            state.remove_app(&plan.app_id);
                        } else {
                            let executed: std::collections::BTreeSet<&str> =
                                report.executed.iter().map(String::as_str).collect();
                            let mut steps: Vec<String> = plan
                                .steps
                                .iter()
                                .filter(|step| {
                                    step.reversibility() != StepReversibility::ReadOnly
                                        && executed.contains(step.id.as_str())
                                })
                                .map(|step| step.id.clone())
                                .collect();
                            if steps.is_empty() && !state.is_installed(&plan.app_id) {
                                steps = plan
                                    .steps
                                    .iter()
                                    .filter(|step| {
                                        step.reversibility() != StepReversibility::ReadOnly
                                    })
                                    .map(|step| step.id.clone())
                                    .collect();
                            }
                            if !steps.is_empty() {
                                if let Err(error) =
                                    state.record_app(plan.app_id.clone(), plan.id.clone(), steps)
                                {
                                    return ("Apply", format!("state recording failed: {error}"));
                                }
                            }
                            if let Some(engine) = plan.app_id.strip_prefix("proxy-engine-") {
                                state.proxy_engine = match engine {
                                    "caddy" => Some(ProxyEngine::Caddy),
                                    "nginx" => Some(ProxyEngine::Nginx),
                                    "ols" => Some(ProxyEngine::Ols),
                                    _ => state.proxy_engine,
                                };
                            }
                        }
                        if let Err(error) = state.save(&self.state_path) {
                            return ("Apply", format!("state save failed: {error}"));
                        }
                    }
                }
                (
                    "Apply",
                    serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_string()),
                )
            })
        };
        drop(live_lock);
        self.result = Some(match result {
            Ok((label, report)) => format!("{label}: {report}"),
            Err(error) => format!("Execution failed: {error}"),
        });
        self.workflow = Workflow::Result;
    }

    fn render(&self, frame: &mut Frame) {
        let area = frame.area();
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(5),
                Constraint::Length(3),
            ])
            .split(area);

        let title = Paragraph::new(Line::from(vec![
            Span::styled(
                self.i18n.t("tui.title"),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                format!("[{}]", self.i18n.lang().code()),
                Style::default().fg(Color::Cyan),
            ),
        ]))
        .block(Block::default().borders(Borders::ALL));
        frame.render_widget(title, rows[0]);

        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(24),
                Constraint::Percentage(38),
                Constraint::Min(20),
            ])
            .split(rows[1]);

        self.render_categories(frame, columns[0]);
        self.render_apps(frame, columns[1]);
        self.render_preview(frame, columns[2]);

        let help = Paragraph::new(self.i18n.t("tui.help"))
            .block(Block::default().borders(Borders::ALL))
            .wrap(Wrap { trim: true });
        frame.render_widget(help, rows[2]);
    }

    fn render_categories(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let items: Vec<ListItem> = (0..self.catalog.categories.len() + CORE_VIEWS.len())
            .map(|index| {
                let label = self.catalog.categories.get(index).map_or_else(
                    || {
                        let view = index - self.catalog.categories.len();
                        self.i18n.t(match view {
                            0 => "tui.core.hardening",
                            1 => "tui.core.docker",
                            2 => "tui.core.proxy",
                            3 => "tui.core.ssl",
                            _ => "tui.core.backup",
                        })
                    },
                    |category| self.i18n.category_name(&category.id),
                );
                let style = if index == self.category_index {
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                ListItem::new(Line::from(Span::styled(format!(" {label}"), style)))
            })
            .collect();
        let list = List::new(items).block(
            Block::default()
                .borders(Borders::ALL)
                .title(self.i18n.t("tui.categories")),
        );
        frame.render_widget(list, area);
    }

    fn render_apps(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let apps = self.current_apps();
        let items: Vec<ListItem> = apps
            .iter()
            .enumerate()
            .map(|(index, app)| {
                let optional = if app.optional {
                    format!(" ({})", self.i18n.t("cli.optional"))
                } else {
                    String::new()
                };
                let label = format!(" {} · {} MiB{optional}", app.name, app.ram_mib);
                let style = if index == self.app_index {
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                ListItem::new(Line::from(Span::styled(label, style)))
            })
            .collect();
        let title = match self.current_category() {
            Some(category) => format!(
                " {} · {} ",
                self.i18n.t("tui.apps"),
                self.i18n.category_name(&category.id)
            ),
            None => format!(" {} ", self.i18n.t("tui.apps")),
        };
        let list = List::new(items).block(Block::default().borders(Borders::ALL).title(title));
        frame.render_widget(list, area);
    }

    fn render_preview(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" {} ", self.i18n.t("tui.preview")));

        let Some(app) = self.current_app() else {
            let view = self
                .category_index
                .saturating_sub(self.catalog.categories.len());
            let content = match view {
                0 => self.i18n.t("tui.core.hardening.detail"),
                1 => self.i18n.t("tui.core.docker.detail"),
                2 => self.i18n.t("tui.core.proxy.detail"),
                3 => self.i18n.t("tui.core.ssl.detail"),
                4 => self.i18n.t("tui.core.backup.detail"),
                _ => self.i18n.t("tui.preview_placeholder"),
            };
            let mut lines = vec![Line::from(content)];
            if view == 2 {
                let engine = ["proxy.caddy", "proxy.nginx", "proxy.ols"][self.app_index % 3];
                lines.push(Line::from(format!(
                    "{}: {}",
                    self.i18n.t("tui.core.selection"),
                    self.i18n.t(engine)
                )));
            } else if view == 3 {
                let ssl = if self.app_index % 2 == 0 {
                    "ssl.acme"
                } else {
                    "ssl.cloudflare-origin"
                };
                lines.push(Line::from(format!(
                    "{}: {}",
                    self.i18n.t("tui.core.selection"),
                    self.i18n.t(ssl)
                )));
            } else if view == 4 {
                let action = if self.app_index % 2 == 0 {
                    "tui.core.backup.action"
                } else {
                    "tui.core.restore.action"
                };
                lines.push(Line::from(format!(
                    "{}: {}",
                    self.i18n.t("tui.core.selection"),
                    self.i18n.t(action)
                )));
            }
            if let Some(preview) = &self.cached_preview {
                lines.push(Line::from(format!(
                    "Plan: {} · sudo: {}",
                    preview.plan_id, preview.requires_sudo
                )));
                for step in &preview.steps {
                    lines.push(Line::from(format!("• {} — {}", step.id, step.action)));
                }
            }
            if self.workflow == Workflow::Confirm {
                lines.push(Line::from(self.i18n.t("tui.confirm_actions")));
            }
            if let Some(result) = &self.result {
                lines.push(Line::from(result.clone()));
            }
            let paragraph = Paragraph::new(lines).block(block).wrap(Wrap { trim: true });
            frame.render_widget(paragraph, area);
            return;
        };

        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(Span::styled(
            format!("{} ({})", app.name, app.id),
            Style::default().add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(format!(
            "{}: {} MiB",
            self.i18n.t("tui.ram"),
            app.ram_mib
        )));
        if let Some(note) = &app.ram_note {
            lines.push(Line::from(Span::styled(
                note.clone(),
                Style::default().fg(Color::Yellow),
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(app.description.clone()));
        if !app.deployment_options.is_empty() {
            lines.push(Line::from(format!(
                "{}: {}",
                self.i18n.t("cli.deployment_options"),
                app.deployment_options.join(" · ")
            )));
        }
        if let Some(url) = &app.guide_url {
            lines.push(Line::from(format!(
                "{}: {url}",
                self.i18n.t("cli.guide_url")
            )));
        }

        if self.workflow != Workflow::Browse {
            if let Some(preview) = &self.cached_preview {
                lines.push(Line::from(format!(
                    "Plan: {} · sudo: {}",
                    preview.plan_id, preview.requires_sudo
                )));
                for step in &preview.steps {
                    let badge = if step.satisfied {
                        self.i18n.t("cli.satisfied")
                    } else {
                        self.i18n.t("cli.pending")
                    };
                    lines.push(Line::from(format!(
                        "• {} — {badge} {}",
                        step.id, step.action
                    )));
                }
            }
        } else {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                self.i18n.t("tui.preview_placeholder"),
                Style::default().fg(Color::DarkGray),
            )));
        }

        if self.workflow == Workflow::Confirm {
            lines.push(Line::from(""));
            lines.push(Line::from(self.i18n.t("tui.confirm_actions")));
        }
        if let Some(result) = &self.result {
            lines.push(Line::from(""));
            lines.push(Line::from(result.clone()));
        }
        let paragraph = Paragraph::new(lines).block(block).wrap(Wrap { trim: true });
        frame.render_widget(paragraph, area);
    }
}

#[cfg(test)]
impl Drop for TuiApp<'_> {
    fn drop(&mut self) {
        if let Some(path) = &self.test_state_dir {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

fn ensure_managed(state: &StateFile, app_id: &str) -> Result<(), String> {
    match state.apps.get(app_id) {
        Some(record) if !record.steps.is_empty() => Ok(()),
        Some(_) => Err(format!(
            "refusing to uninstall `{app_id}`: installed record has no applied steps"
        )),
        None => Err(format!(
            "refusing to uninstall `{app_id}`: not managed by tuxup (no installed record)"
        )),
    }
}

/// Run the interactive TUI and restore the terminal on exit.
pub fn run(catalog: &Catalog, lang: Lang) -> Result<(), String> {
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
        previous_hook(info);
    }));

    enable_raw_mode().map_err(|err| format!("enable raw mode: {err}"))?;
    // Install the guard before entering the alternate screen so raw mode is
    // always restored even if entering the alternate screen fails.
    let guard = TerminalGuard;
    let mut out = stdout();
    execute!(out, EnterAlternateScreen).map_err(|err| format!("enter alternate screen: {err}"))?;

    let backend = CrosstermBackend::new(out);
    let mut terminal = Terminal::new(backend).map_err(|err| format!("create terminal: {err}"))?;
    let mut app = TuiApp::new(catalog, lang);

    let result = loop {
        if let Err(err) = terminal.draw(|frame| app.render(frame)) {
            break Err(format!("draw frame: {err}"));
        }
        match event::poll(Duration::from_millis(200)) {
            Ok(true) => match event::read() {
                Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                    if app.handle_key(key.code) {
                        break Ok(());
                    }
                }
                Ok(_) => {}
                Err(err) => break Err(format!("read event: {err}")),
            },
            Ok(false) => {}
            Err(err) => break Err(format!("poll event: {err}")),
        }
    };

    drop(terminal);
    drop(guard);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn render(app: &TuiApp<'_>) -> String {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("")
    }

    fn compact(text: &str) -> String {
        text.chars()
            .filter(|character| !character.is_whitespace())
            .collect()
    }

    #[test]
    fn language_switch_keeps_all_catalog_apps_visible() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        let count = visible_apps(&catalog, Lang::En).len();
        app.category_index = catalog.categories.len();
        app.handle_key(KeyCode::Char('l'));
        assert_eq!(app.i18n.lang(), Lang::Zh);
        assert_eq!(visible_apps(&catalog, Lang::Zh).len(), count);
        assert!(render(&app).contains("zh"));
        assert!(compact(&render(&app)).contains("系统加固"));
        app.handle_key(KeyCode::Char('l'));
        assert_eq!(app.i18n.lang(), Lang::En);
        assert_eq!(visible_apps(&catalog, Lang::En).len(), count);
    }

    #[test]
    fn category_switch_changes_selection() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        app.handle_key(KeyCode::Right);
        assert_eq!(app.category_index, 1);
        assert_eq!(app.app_index, 0);
    }

    #[test]
    fn infrastructure_views_render_proxy_and_ssl_options() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        app.category_index = catalog.categories.len() + 2;
        assert!(render(&app).contains("Caddy"));
        app.category_index = catalog.categories.len() + 3;
        let screen = render(&app);
        assert!(screen.contains("ACME"));
        assert!(screen.contains("Cloudflare 15-Year Origin SSL"));
        for (offset, view) in CORE_VIEWS.iter().enumerate() {
            app.category_index = catalog.categories.len() + offset;
            assert!(render(&app).contains(view));
        }
    }

    #[test]
    fn preview_cancel_and_dry_run_are_explicit_key_transitions() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.workflow, Workflow::Confirm);
        assert!(render(&app).contains("Confirm:"));
        app.handle_key(KeyCode::Char('n'));
        assert_eq!(app.workflow, Workflow::Result);
        assert!(app.result.as_deref().unwrap().contains("Cancelled"));
        app.handle_key(KeyCode::Enter);
        app.handle_key(KeyCode::Enter);
        app.handle_key(KeyCode::Char('d'));
        assert_eq!(app.workflow, Workflow::Result);
        assert!(app.result.as_deref().unwrap().contains("Dry-run apply"));
    }

    #[test]
    fn infrastructure_preview_confirm_dry_run_apply_and_rollback() {
        let catalog = tuxup_catalog::builtin();
        for view in 0..CORE_VIEWS.len() {
            let mut app = TuiApp::new(&catalog, Lang::En).with_test_executor(MockExecutor::new());
            app.category_index = catalog.categories.len() + view;
            if view == 4 {
                app.app_index = 0;
            }
            app.handle_key(KeyCode::Enter);
            assert_eq!(
                app.workflow,
                Workflow::Confirm,
                "view {view}: {:?}",
                app.result
            );
            assert!(app.cached_preview.is_some(), "view {view}");
            app.handle_key(KeyCode::Char('d'));
            assert!(
                app.result.as_deref().unwrap().contains("Dry-run apply"),
                "view {view}: {:?}",
                app.result
            );
        }
        for key in [KeyCode::Char('y'), KeyCode::Char('r')] {
            let mut app = TuiApp::new(&catalog, Lang::En).with_test_executor(MockExecutor::new());
            app.category_index = catalog.categories.len() + 1;
            app.handle_key(KeyCode::Enter);
            app.handle_key(key);
            let result = app.result.as_deref().unwrap();
            assert!(result.contains(if key == KeyCode::Char('y') {
                "Apply:"
            } else {
                "Rollback:"
            }));
            assert!(result.contains("plan_id"));
        }
    }

    fn select_app<'a>(app: &mut TuiApp<'a>, id: &str) -> &'a App {
        let selected = app.catalog.app(id).unwrap();
        app.category_index = app
            .catalog
            .categories
            .iter()
            .position(|category| category.id == selected.category)
            .unwrap();
        app.app_index = app
            .catalog
            .apps
            .iter()
            .filter(|candidate| candidate.category == selected.category)
            .position(|candidate| candidate.id == id)
            .unwrap();
        selected
    }

    #[test]
    fn confirm_preview_is_invalidated_by_selection_and_option_changes() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        select_app(&mut app, "wordpress");
        for key in [
            KeyCode::Char('j'),
            KeyCode::Char('k'),
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::Char('o'),
            KeyCode::Char('u'),
        ] {
            app.handle_key(KeyCode::Enter);
            assert_eq!(app.workflow, Workflow::Confirm);
            assert!(app.cached_preview.is_some());
            app.handle_key(key);
            assert_eq!(app.workflow, Workflow::Browse, "key {key:?}");
            assert!(app.cached_preview.is_none(), "key {key:?}");
        }
        app.category_index = catalog.categories.len() + 2;
        app.handle_key(KeyCode::Enter);
        app.handle_key(KeyCode::Char('j'));
        assert_eq!(app.workflow, Workflow::Browse);
        assert!(app.cached_preview.is_none());
    }

    #[test]
    fn switching_from_app_uninstall_to_infrastructure_resets_uninstall_mode() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En).with_test_executor(MockExecutor::new());
        select_app(&mut app, "wordpress");
        app.handle_key(KeyCode::Char('u'));
        assert!(app.uninstall_selected);
        assert!(render(&app).contains("wordpress"));
        while app.category_index < catalog.categories.len() {
            app.handle_key(KeyCode::Right);
        }
        assert!(!app.uninstall_selected);
        assert!(render(&app).contains("Hardening"));
        app.handle_key(KeyCode::Enter);
        app.handle_key(KeyCode::Char('y'));
        assert!(app.result.as_deref().unwrap().starts_with("Apply:"));
        assert!(!app.result.as_deref().unwrap().contains("not managed"));
    }

    #[test]
    fn live_apply_persists_and_uninstall_rejects_unmanaged_app() {
        let catalog = tuxup_catalog::builtin();
        let temp = std::env::temp_dir().join(format!("tuxup-tui-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let state_path = temp.join("state.json");
        let plan = tuxup_catalog::build_compose_plan_with_deployment_option(
            catalog.app("navidrome").unwrap(),
            &[],
            &[],
            None,
            None,
        )
        .unwrap();
        let checks = plan
            .steps
            .iter()
            .filter(|step| step.read_only && step.retry.is_some())
            .map(|step| step.id.clone());
        let mut app = TuiApp::new(&catalog, Lang::En)
            .with_test_executor(MockExecutor::with_satisfied(checks))
            .with_state_path(state_path.clone());
        select_app(&mut app, "navidrome");
        app.handle_key(KeyCode::Enter);
        app.handle_key(KeyCode::Char('y'));
        assert!(
            app.result.as_deref().unwrap().starts_with("Apply:"),
            "{:?}",
            app.result
        );
        let state = StateFile::load(&state_path).unwrap();
        assert!(
            state.apps.contains_key("navidrome"),
            "result={:?}",
            app.result
        );

        let mut uninstall = TuiApp::new(&catalog, Lang::En)
            .with_test_executor(MockExecutor::new())
            .with_state_path(state_path.clone());
        select_app(&mut uninstall, "wordpress");
        uninstall.handle_key(KeyCode::Char('u'));
        uninstall.handle_key(KeyCode::Enter);
        uninstall.handle_key(KeyCode::Char('y'));
        assert!(uninstall.result.as_deref().unwrap().contains("not managed"));
        assert!(!StateFile::load(&state_path)
            .unwrap()
            .apps
            .contains_key("wordpress"));
        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn detail_panel_renders_ram_note_deployment_guide_and_absence() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        let halo = select_app(&mut app, "halo");
        let note = halo.ram_note.as_deref().expect("Halo RAM note");
        assert!(compact(&render(&app))
            .contains(&compact(&note[..note.find(';').unwrap_or(note.len())])));
        let wordpress = select_app(&mut app, "wordpress");
        assert!(render(&app).contains(&wordpress.deployment_options[0]));
        let cloudflared = select_app(&mut app, "cloudflared");
        let guide = cloudflared.guide_url.as_deref().expect("guide URL");
        assert!(render(&app).contains(&guide[..guide.len().min(16)]));
        let without_guide = catalog
            .apps
            .iter()
            .find(|candidate| candidate.guide_url.is_none())
            .unwrap();
        select_app(&mut app, &without_guide.id);
        assert!(!render(&app).contains("Guide:"));
    }
}
