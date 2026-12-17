use std::io::stdout;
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
use tuxup_catalog::{build_plan, App, Catalog};
use tuxup_core::{
    apply, preview, rollback, ExecutionGate, LocalExecutor, MockExecutor, SystemExecutor,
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
            executor: Box::new(LocalExecutor::new(false)),
        }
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
            KeyCode::Enter => {
                self.workflow = if self.workflow == Workflow::Browse {
                    Workflow::Confirm
                } else {
                    Workflow::Browse
                };
                self.result = None;
            }
            KeyCode::Char('n') | KeyCode::Esc if self.workflow == Workflow::Confirm => {
                self.workflow = Workflow::Result;
                self.result = Some("Cancelled; no changes made.".to_string());
            }
            KeyCode::Char('y') if self.workflow == Workflow::Confirm => self.execute(false, false),
            KeyCode::Char('d') if self.workflow == Workflow::Confirm => self.execute(true, false),
            KeyCode::Char('r') if self.workflow == Workflow::Confirm => self.execute(false, true),
            KeyCode::Left | KeyCode::BackTab => {
                let len = self.catalog.categories.len() + CORE_VIEWS.len();
                if len > 0 {
                    self.category_index = (self.category_index + len - 1) % len;
                    self.app_index = 0;
                    self.workflow = Workflow::Browse;
                }
            }
            KeyCode::Right | KeyCode::Tab => {
                let len = self.catalog.categories.len() + CORE_VIEWS.len();
                if len > 0 {
                    self.category_index = (self.category_index + 1) % len;
                    self.app_index = 0;
                    self.workflow = Workflow::Browse;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = self.current_apps().len();
                if len > 0 {
                    self.app_index = (self.app_index + 1) % len;
                    self.workflow = Workflow::Browse;
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                let len = self.current_apps().len();
                if len > 0 {
                    self.app_index = (self.app_index + len - 1) % len;
                    self.workflow = Workflow::Browse;
                }
            }
            _ => {}
        }
        false
    }

    fn execute(&mut self, dry_run: bool, do_rollback: bool) {
        let Some(app) = self.current_app() else {
            self.result = Some("No application is selected for this action.".to_string());
            self.workflow = Workflow::Result;
            return;
        };
        let plan = build_plan(app);
        let os = match tuxup_core::detect_current().or_else(|_| {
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
        let gate = ExecutionGate::allow(os);
        let gate = ExecutionGate::new(gate.os_info, app.supported_os.clone());
        let report = if dry_run {
            let mut executor = MockExecutor::dry_run();
            if do_rollback {
                rollback(&plan, &mut executor, &gate)
                    .map(|value| format!("Dry-run rollback: {value:?}"))
            } else {
                apply(&plan, &mut executor, &gate).map(|value| format!("Dry-run apply: {value:?}"))
            }
        } else if do_rollback {
            rollback(&plan, self.executor.as_mut(), &gate)
                .map(|value| format!("Rollback: {value:?}"))
        } else {
            apply(&plan, self.executor.as_mut(), &gate).map(|value| format!("Apply: {value:?}"))
        };
        self.result = Some(report.unwrap_or_else(|error| format!("Execution failed: {error}")));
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
                    || CORE_VIEWS[index - self.catalog.categories.len()],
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
            let content = match CORE_VIEWS.get(view).copied() {
                Some("Hardening") => "Hardening · SSH · firewall · fail2ban · unattended upgrades",
                Some("Docker") => "Docker Engine · Compose plugin · shared proxy network",
                Some("Web / Proxy") => "Web / Proxy · Caddy · Nginx · OpenLiteSpeed",
                Some("SSL") => "SSL · ACME · Cloudflare 15-Year Origin SSL",
                Some("Backup / Restore") => "Backup / Restore · verified snapshots",
                _ => self.i18n.t("tui.preview_placeholder"),
            };
            let paragraph = Paragraph::new(content)
                .block(block)
                .wrap(Wrap { trim: true });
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
            let plan = build_plan(app);
            let mut executor = MockExecutor::dry_run();
            match preview(&plan, &mut executor) {
                Ok(preview) => {
                    lines.push(Line::from(""));
                    for step in preview.steps {
                        let badge = if step.satisfied {
                            self.i18n.t("cli.satisfied")
                        } else {
                            self.i18n.t("cli.pending")
                        };
                        let sudo = if step.sudo {
                            format!("[{}] ", self.i18n.t("cli.sudo"))
                        } else {
                            String::new()
                        };
                        lines.push(Line::from(format!(
                            "• {} — {badge} {sudo}{}",
                            step.id, step.action
                        )));
                    }
                }
                Err(err) => {
                    lines.push(Line::from(Span::styled(
                        err.to_string(),
                        Style::default().fg(Color::Red),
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
            lines.push(Line::from(
                "Confirm action: y=Apply, d=Dry-Run, r=Rollback, n=Cancel",
            ));
        }
        if let Some(result) = &self.result {
            lines.push(Line::from(""));
            lines.push(Line::from(result.clone()));
        }
        let paragraph = Paragraph::new(lines).block(block).wrap(Wrap { trim: true });
        frame.render_widget(paragraph, area);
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

    #[test]
    fn language_switch_keeps_all_catalog_apps_visible() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        let count = visible_apps(&catalog, Lang::En).len();
        app.handle_key(KeyCode::Char('l'));
        assert_eq!(app.i18n.lang(), Lang::Zh);
        assert_eq!(visible_apps(&catalog, Lang::Zh).len(), count);
        assert!(render(&app).contains("zh"));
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
        assert!(render(&app).contains("Confirm action"));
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
    fn detail_renders_ram_deployment_and_optional_guide() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        let index = catalog
            .apps
            .iter()
            .position(|item| item.guide_url.is_some())
            .unwrap();
        let selected = &catalog.apps[index];
        app.category_index = catalog
            .categories
            .iter()
            .position(|category| category.id == selected.category)
            .unwrap();
        app.app_index = catalog
            .apps
            .iter()
            .filter(|item| item.category == selected.category)
            .position(|item| item.id == selected.id)
            .unwrap();
        let screen = render(&app);
        assert!(screen.contains(&selected.name));
        if let Some(note) = &selected.ram_note {
            assert!(screen.contains(note));
        }
        let guide = selected.guide_url.as_deref().unwrap();
        assert!(screen.contains(&guide[..guide.len().min(18)]));
        if !selected.deployment_options.is_empty() {
            assert!(screen.contains(&selected.deployment_options[0]));
        }
    }
}
