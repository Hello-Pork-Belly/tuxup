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
use tuxup_core::{preview, MockExecutor};
use tuxup_i18n::{visible_apps, I18n, Lang};

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
    }
}

struct TuiApp<'a> {
    catalog: &'a Catalog,
    i18n: I18n,
    category_index: usize,
    app_index: usize,
    show_preview: bool,
}

impl<'a> TuiApp<'a> {
    fn new(catalog: &'a Catalog, lang: Lang) -> Self {
        Self {
            catalog,
            i18n: I18n::new(lang),
            category_index: 0,
            app_index: 0,
            show_preview: false,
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
            KeyCode::Char('q') | KeyCode::Esc => return true,
            KeyCode::Char('l') => {
                self.i18n.toggle();
            }
            KeyCode::Enter => {
                self.show_preview = !self.show_preview;
            }
            KeyCode::Left | KeyCode::BackTab => {
                let len = self.catalog.categories.len();
                if len > 0 {
                    self.category_index = (self.category_index + len - 1) % len;
                    self.app_index = 0;
                    self.show_preview = false;
                }
            }
            KeyCode::Right | KeyCode::Tab => {
                let len = self.catalog.categories.len();
                if len > 0 {
                    self.category_index = (self.category_index + 1) % len;
                    self.app_index = 0;
                    self.show_preview = false;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = self.current_apps().len();
                if len > 0 {
                    self.app_index = (self.app_index + 1) % len;
                    self.show_preview = false;
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                let len = self.current_apps().len();
                if len > 0 {
                    self.app_index = (self.app_index + len - 1) % len;
                    self.show_preview = false;
                }
            }
            _ => {}
        }
        false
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
        let items: Vec<ListItem> = self
            .catalog
            .categories
            .iter()
            .enumerate()
            .map(|(index, category)| {
                let label = self.i18n.category_name(&category.id);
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
            let paragraph = Paragraph::new(self.i18n.t("tui.preview_placeholder"))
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

        if self.show_preview {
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
