use super::*;
use ratatui::widgets::ListState;

const MAX_OPTIONS: usize = 7;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Language,
    Home,
    Goal,
    Apps,
    Confirm,
    Details,
    Result,
    Doctor,
    Settings,
    UpdateCheck,
}

type UpdateTaskResult = (
    Box<dyn tuxup_core::self_update::SelfUpdateBackend + Send>,
    Result<crate::self_update_backend::UpdateCheck, String>,
);

struct Wizard<'a> {
    catalog: &'a Catalog,
    app: TuiApp<'a>,
    screen: Screen,
    lang: Lang,
    selected: usize,
    candidates: Vec<String>,
    result: String,
    low_resource: bool,
    uninstall: bool,
    fit_warning: Option<String>,
    back_stack: Vec<Screen>,
    doctor: tuxup_core::doctor::DoctorReport,
    update_backend: Box<dyn tuxup_core::self_update::SelfUpdateBackend + Send>,
    update_task: Option<std::thread::JoinHandle<UpdateTaskResult>>,
    update_result: String,
}

impl<'a> Wizard<'a> {
    fn new(catalog: &'a Catalog, lang: Lang, first: bool) -> Self {
        let report = tuxup_core::doctor::diagnose(&tuxup_core::doctor::SystemDoctorProbes {
            state_path: StateFile::default_path(),
            authorized_keys: std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_default()
                .join(".ssh/authorized_keys"),
        });
        Self::from_report(catalog, lang, first, report)
    }

    fn from_report(
        catalog: &'a Catalog,
        lang: Lang,
        first: bool,
        doctor: tuxup_core::doctor::DoctorReport,
    ) -> Self {
        Self::from_report_with_backend(
            catalog,
            lang,
            first,
            doctor,
            Box::new(crate::self_update_backend::CurlUpdateBackend),
        )
    }

    fn from_report_with_backend(
        catalog: &'a Catalog,
        lang: Lang,
        first: bool,
        doctor: tuxup_core::doctor::DoctorReport,
        update_backend: Box<dyn tuxup_core::self_update::SelfUpdateBackend + Send>,
    ) -> Self {
        let saved = lang;
        let total = memory_values().map(|(total, _)| total);
        Self {
            catalog,
            app: TuiApp::new(catalog, saved),
            screen: if first {
                Screen::Language
            } else {
                Screen::Home
            },
            lang: saved,
            selected: 0,
            candidates: Vec::new(),
            result: String::new(),
            low_resource: total.is_some_and(is_low_resource),
            uninstall: false,
            fit_warning: None,
            back_stack: Vec::new(),
            doctor,
            update_backend,
            update_task: None,
            update_result: String::new(),
        }
    }

    #[cfg(test)]
    fn with_doctor_probes(
        catalog: &'a Catalog,
        lang: Lang,
        first: bool,
        probes: &impl tuxup_core::doctor::DoctorProbes,
    ) -> Self {
        Self::from_report(catalog, lang, first, tuxup_core::doctor::diagnose(probes))
    }

    fn navigate(&mut self, screen: Screen) {
        if screen == Screen::Home {
            self.back_stack.clear();
            self.screen = screen;
            self.selected = 0;
            return;
        }
        if self.screen != screen {
            self.back_stack.push(self.screen);
            self.screen = screen;
        }
        self.selected = 0;
    }

    fn options(&self) -> Vec<String> {
        let t = |key: &str| copy(self.lang, key).to_owned();
        match self.screen {
            Screen::Language => vec![
                t("english"),
                copy(self.lang, "japanese").to_owned(),
                t("chinese"),
            ],
            Screen::Home => vec![
                t("install"),
                t("manage"),
                self.app.i18n.t("tui.doctor.entry").to_owned(),
                t("setup"),
                t("settings"),
            ],
            Screen::Goal => vec![
                t("private"),
                t("website"),
                t("files"),
                t("media"),
                t("automation"),
                t("all"),
            ],
            Screen::Apps => self
                .candidates
                .iter()
                .skip((self.selected / 6) * 6)
                .take(6)
                .filter_map(|id| {
                    self.catalog.app(id).map(|a| {
                        format!(
                            "{}  {}  {}",
                            a.name,
                            summary(self.lang, &a.category),
                            if a.ram_mib >= 1024 { "Medium" } else { "Light" }
                        )
                    })
                })
                .collect(),
            Screen::Confirm => vec![
                if self.fit_warning.is_some() {
                    self.app.i18n.t("preflight.continue_back").to_owned()
                } else {
                    t("install")
                },
                copy(self.lang, "details").into(),
                copy(self.lang, "back").into(),
            ],
            Screen::Details => vec![
                copy(self.lang, "preview").into(),
                copy(self.lang, "back").into(),
            ],
            Screen::Doctor => vec![self.app.i18n.t("tui.doctor.back").to_owned()],
            Screen::Settings => vec![
                self.app.i18n.t("tui.settings.language").to_owned(),
                self.app.i18n.t("tui.settings.check_updates").to_owned(),
            ],
            Screen::UpdateCheck => vec![self.app.i18n.t("tui.update.back").to_owned()],
            Screen::Result => vec![
                copy(self.lang, "home-return").into(),
                copy(self.lang, "install-another").into(),
            ],
        }
    }

    fn poll_update_check(&mut self) {
        let finished = self
            .update_task
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished);
        if !finished {
            return;
        }
        if let Some(task) = self.update_task.take() {
            match task.join() {
                Ok((backend, result)) => {
                    self.update_backend = backend;
                    self.update_result = match result {
                        Ok(check) if check.update_available => format!(
                            "{}: {}\n{}: {}\n{}\ntuxup self-update",
                            self.app.i18n.t("tui.update.current"),
                            check.current_version,
                            self.app.i18n.t("tui.update.latest"),
                            check.latest_version,
                            self.app.i18n.t("tui.update.available")
                        ),
                        Ok(check) => format!(
                            "{}: {}\n{}: {}\n{}",
                            self.app.i18n.t("tui.update.current"),
                            check.current_version,
                            self.app.i18n.t("tui.update.latest"),
                            check.latest_version,
                            self.app.i18n.t("tui.update.current_status")
                        ),
                        Err(error) => format!("{}: {error}", self.app.i18n.t("tui.update.error")),
                    };
                }
                Err(_) => {
                    self.update_result = self.app.i18n.t("tui.update.error").to_owned();
                }
            }
        }
    }

    fn key(&mut self, key: KeyCode) -> bool {
        match key {
            KeyCode::Esc => {
                if let Some(previous) = self.back_stack.pop() {
                    self.screen = previous;
                    self.selected = 0;
                } else {
                    return true;
                }
            }
            KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
            }
            KeyCode::Down => {
                let n = if self.screen == Screen::Apps {
                    self.candidates.len()
                } else {
                    self.options().len()
                };
                if n > 0 {
                    self.selected = (self.selected + 1).min(n - 1);
                }
            }
            KeyCode::Enter => match self.screen {
                Screen::Language => {
                    self.lang = match self.selected {
                        0 => Lang::En,
                        1 => Lang::Ja,
                        _ => Lang::Zh,
                    };
                    self.app.i18n.set_lang(self.lang);
                    #[cfg(not(test))]
                    super::super::config::save_lang(self.lang);
                    self.navigate(Screen::Home);
                }
                Screen::Home => {
                    match self.selected {
                        0 => self.navigate(Screen::Goal),
                        1 => {
                            self.uninstall = true;
                            let state = StateFile::load(&self.app.state_path).unwrap_or_default();
                            self.candidates = state.apps.keys().cloned().collect();
                            self.navigate(Screen::Apps);
                        }
                        2 => self.navigate(Screen::Doctor),
                        3 => {
                            self.uninstall = false;
                            self.app.category_index = self.catalog.categories.len();
                            self.navigate(Screen::Confirm);
                        }
                        _ => self.navigate(Screen::Settings),
                    }
                    self.selected = 0;
                }
                Screen::Goal => {
                    self.uninstall = false;
                    self.candidates = self.for_goal(self.selected);
                    if self.low_resource {
                        self.candidates.sort_by_key(|id| {
                            self.catalog.app(id).map(|a| a.ram_mib).unwrap_or(u32::MAX)
                        });
                    }
                    self.navigate(Screen::Apps);
                    self.selected = 0;
                }
                Screen::Apps => {
                    if self.candidates.is_empty() {
                        return false;
                    }
                    if let Some(id) = self.candidates.get(self.selected).cloned() {
                        self.select(&id);
                        self.fit_warning = None;
                        if !self.uninstall {
                            if let Some(app) = self.app.current_app() {
                                match self.app.fit_check(app) {
                                    Ok((report, _host))
                                        if report.tier
                                            == tuxup_core::preflight::FitTier::Blocked =>
                                    {
                                        self.result = format!(
                                            "{}: {}",
                                            self.app.i18n.t("preflight.blocked"),
                                            self.app.i18n.t("preflight.blocked.advice")
                                        );
                                        self.navigate(Screen::Result);
                                        return false;
                                    }
                                    Ok((report, host))
                                        if report.tier
                                            == tuxup_core::preflight::FitTier::Warning =>
                                    {
                                        self.fit_warning = Some(format!(
                                            "{}: {} MiB RAM + {} MiB swap; {}: {} MiB.",
                                            self.app.i18n.t("preflight.warning"),
                                            host.ram_mib,
                                            host.swap_mib,
                                            self.app.i18n.t("preflight.free_disk"),
                                            host.disk_free_mib
                                        ));
                                    }
                                    Err(error) => {
                                        self.result = format!(
                                            "{}: {error}",
                                            self.app.i18n.t("preflight.blocked")
                                        );
                                        self.navigate(Screen::Result);
                                        return false;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        self.navigate(Screen::Confirm);
                        self.selected = 0;
                    }
                }
                Screen::Confirm => match self.selected {
                    0 => {
                        self.app.uninstall_selected = self.uninstall;
                        self.app.execute(false, false);
                        self.result = self.app.result.clone().unwrap_or_default();
                        self.navigate(Screen::Result);
                    }
                    1 => self.navigate(Screen::Details),
                    _ => {
                        self.fit_warning = None;
                        self.navigate(Screen::Apps);
                    }
                },
                Screen::Details => {
                    if self.selected == 0 {
                        self.app.execute(true, false);
                        self.result = self.app.result.clone().unwrap_or_default();
                        self.navigate(Screen::Result);
                    } else {
                        self.navigate(Screen::Confirm);
                    }
                    self.selected = 0;
                }
                Screen::Doctor => self.navigate(Screen::Home),
                Screen::Settings => {
                    if self.selected == 0 {
                        self.navigate(Screen::Language);
                    } else {
                        if self.update_task.is_none() {
                            self.update_result = self.app.i18n.t("tui.update.checking").to_owned();
                            let mut backend = std::mem::replace(
                                &mut self.update_backend,
                                Box::new(crate::self_update_backend::CurlUpdateBackend),
                            );
                            self.update_task = Some(std::thread::spawn(move || {
                                let result =
                                    crate::self_update_backend::check_latest(backend.as_mut());
                                (backend, result)
                            }));
                        }
                        self.navigate(Screen::UpdateCheck);
                    }
                }
                Screen::UpdateCheck => self.navigate(Screen::Settings),
                Screen::Result => {
                    self.navigate(if self.selected == 0 {
                        Screen::Home
                    } else {
                        Screen::Goal
                    });
                }
            },
            _ => {}
        }
        false
    }

    fn for_goal(&self, goal: usize) -> Vec<String> {
        let category_words: &[&str] = match goal {
            0 => &["network", "access"],
            1 => &["web", "publishing"],
            2 => &["cloud", "media"],
            3 => &["media", "cloud"],
            4 => &["self-hosting", "ops"],
            _ => &[],
        };
        self.catalog
            .apps
            .iter()
            .filter(|a| {
                category_words.is_empty() || category_words.iter().any(|w| a.category.contains(w))
            })
            .map(|a| a.id.clone())
            .collect()
    }

    fn select(&mut self, id: &str) {
        if let Some(app) = self.catalog.app(id) {
            self.app.category_index = self
                .catalog
                .categories
                .iter()
                .position(|c| c.id == app.category)
                .unwrap_or(0);
            self.app.app_index = self
                .catalog
                .apps
                .iter()
                .filter(|a| a.category == app.category)
                .position(|a| a.id == id)
                .unwrap_or(0);
            self.app.uninstall_selected = false;
            self.app.cached_preview = None;
        }
    }

    fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        let home_logo = self.screen == Screen::Home;
        let compact_logo = area.height < 20;
        let rows = if home_logo {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(if compact_logo { 1 } else { 4 }),
                    Constraint::Length(3),
                    Constraint::Length(2),
                    Constraint::Min(3),
                    Constraint::Length(2),
                ])
                .split(area)
        } else {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints(if self.screen == Screen::Doctor {
                    [
                        Constraint::Length(3),
                        Constraint::Min(10),
                        Constraint::Length(2),
                        Constraint::Length(2),
                    ]
                } else {
                    [
                        Constraint::Length(3),
                        Constraint::Length(4),
                        Constraint::Min(3),
                        Constraint::Length(2),
                    ]
                })
                .split(area)
        };
        let title = if self.screen == Screen::Confirm {
            if let Some(app) = self.app.current_app() {
                copy(self.lang, "install-question").replace("{}", &app.name)
            } else {
                copy(self.lang, "setup-question").into()
            }
        } else {
            match self.screen {
                Screen::Language => copy(self.lang, "language"),
                Screen::Home => copy(self.lang, "home"),
                Screen::Goal => copy(self.lang, "goal"),
                Screen::Apps => copy(self.lang, "choose-app"),
                Screen::Confirm => copy(self.lang, "install-question"),
                Screen::Details => copy(self.lang, "details-title"),
                Screen::Doctor => self.app.i18n.t("doctor.overall"),
                Screen::Settings => self.app.i18n.t("tui.settings.title"),
                Screen::UpdateCheck => self.app.i18n.t("tui.settings.check_updates"),
                Screen::Result => copy(self.lang, "done"),
            }
            .to_string()
        };
        let (title_row, content_row, options_row, footer_row) = if home_logo {
            let mark = if compact_logo {
                vec![Line::from(vec![
                    Span::styled(
                        ">",
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        "_",
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("  tuxup"),
                ])]
            } else {
                let chevron = Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD);
                vec![
                    Line::from(Span::styled("  ▀██▄", chevron)),
                    Line::from(vec![
                        Span::styled("     ▀██▄     ", chevron),
                        Span::styled("tuxup", Style::default().add_modifier(Modifier::BOLD)),
                    ]),
                    Line::from(vec![
                        Span::styled("     ▄██▀     ", chevron),
                        Span::styled(
                            copy(self.lang, "logo-subtitle"),
                            Style::default().add_modifier(Modifier::DIM),
                        ),
                    ]),
                    Line::from(vec![
                        Span::styled("  ▄██▀   ", chevron),
                        Span::styled(
                            "▄▄▄▄▄",
                            Style::default()
                                .fg(Color::Cyan)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]),
                ]
            };
            frame.render_widget(Paragraph::new(mark), rows[0]);
            (rows[1], rows[2], rows[3], rows[4])
        } else {
            (rows[0], rows[1], rows[2], rows[3])
        };
        frame.render_widget(
            Paragraph::new(title)
                .style(Style::default().add_modifier(Modifier::BOLD))
                .block(Block::default().borders(Borders::BOTTOM)),
            title_row,
        );
        let content = match self.screen {
            Screen::Confirm => self
                .fit_warning
                .as_ref()
                .map(|warning| {
                    format!(
                        "{}\n{}",
                        warning,
                        self.app
                            .current_app()
                            .map(|a| a.name.as_str())
                            .unwrap_or("")
                    )
                })
                .or_else(|| {
                    self.app.current_app().map(|a| {
                        format!(
                            "{}\n{}\n{} {} MB\n{}\n{}",
                            a.name,
                            summary(self.lang, &a.category),
                            copy(self.lang, "uses-about"),
                            a.ram_mib,
                            copy(self.lang, "unchanged"),
                            copy(self.lang, "remove-later")
                        )
                    })
                })
                .unwrap_or_else(|| copy(self.lang, "prep-safety").into()),
            Screen::Details => self
                .app
                .current_app()
                .map(|a| {
                    format!(
                        "{}\nPorts: {:?}\nDocker: {:?}\nFiles: {:?}",
                        a.name, a.ports, a.dependencies, a.volumes
                    )
                })
                .unwrap_or_default(),
            Screen::Result => self.result.clone(),
            Screen::UpdateCheck => self.update_result.clone(),
            Screen::Doctor => self
                .doctor
                .checks
                .iter()
                .map(|check| {
                    let key = match check.id.as_str() {
                        "architecture" => "arch",
                        other => other,
                    };
                    let status = match check.status {
                        tuxup_core::doctor::DoctorStatus::Pass => "pass",
                        tuxup_core::doctor::DoctorStatus::Warn => "warn",
                        tuxup_core::doctor::DoctorStatus::Fail => "fail",
                    };
                    let summary = self.app.i18n.t(&format!("doctor.{key}.{status}"));
                    let hint = if check.hint.is_some() {
                        self.app.i18n.t(&format!("doctor.{key}.hint"))
                    } else {
                        ""
                    };
                    let remediation = if check.remediation.is_some() {
                        self.app.i18n.t(&format!("doctor.{key}.remediation"))
                    } else {
                        ""
                    };
                    format!(
                        "[{}] {}{}{}",
                        self.app.i18n.t(&format!("doctor.status.{status}")),
                        if summary.starts_with("doctor.") {
                            check.summary.as_str()
                        } else {
                            summary
                        },
                        if hint.is_empty() {
                            String::new()
                        } else {
                            format!("\n  {hint}")
                        },
                        if remediation.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "\n  {}: {remediation}",
                                self.app.i18n.t("doctor.remediation.label")
                            )
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
            _ => {
                if self.low_resource && self.screen == Screen::Apps {
                    copy(self.lang, "light-first").into()
                } else {
                    String::new()
                }
            }
        };
        frame.render_widget(
            Paragraph::new(content).wrap(Wrap { trim: true }),
            content_row,
        );
        let options = self.options();
        debug_assert!(options.len() <= MAX_OPTIONS);
        let page = if self.screen == Screen::Apps {
            (self.selected / 6) * 6
        } else {
            0
        };
        let items = options
            .iter()
            .enumerate()
            .map(|(i, s)| {
                ListItem::new(if i == self.selected.saturating_sub(page) {
                    format!("> {s}")
                } else {
                    format!("  {s}")
                })
            })
            .collect::<Vec<_>>();
        let mut state =
            ListState::default().with_selected(Some(self.selected.saturating_sub(page)));
        frame.render_stateful_widget(
            List::new(items).highlight_style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            options_row,
            &mut state,
        );
        frame.render_widget(
            Paragraph::new(copy(
                self.lang,
                if self.back_stack.is_empty() {
                    "footer-quit"
                } else {
                    "footer-back"
                },
            ))
            .style(Style::default().add_modifier(Modifier::DIM)),
            footer_row,
        );
    }
}

fn summary(lang: Lang, category: &str) -> &'static str {
    I18n::new(lang).t(&format!("wizard.category.{category}"))
}

fn copy(lang: Lang, key: &str) -> &'static str {
    I18n::new(lang).t(&format!("wizard.{key}"))
}

fn is_low_resource(total_mib: u64) -> bool {
    total_mib < 2048
}
fn is_interactive(stdin: bool, stdout: bool) -> bool {
    stdin && stdout
}

pub(super) fn run(catalog: &Catalog, lang: Lang, show_language_screen: bool) -> Result<(), String> {
    if !is_interactive(std::io::stdin().is_terminal(), stdout().is_terminal()) {
        println!("tuxup guided setup: run in a terminal; use `tuxup list` or `tuxup plan <app>` for non-interactive use.");
        return Ok(());
    }
    let mut app = Wizard::new(catalog, lang, show_language_screen);
    enable_raw_mode().map_err(|e| e.to_string())?;
    let guard = TerminalGuard;
    let mut out = stdout();
    execute!(out, EnterAlternateScreen).map_err(|e| e.to_string())?;
    let mut terminal = Terminal::new(CrosstermBackend::new(out)).map_err(|e| e.to_string())?;
    loop {
        app.poll_update_check();
        terminal.draw(|f| app.draw(f)).map_err(|e| e.to_string())?;
        if event::poll(Duration::from_millis(200)).map_err(|e| e.to_string())? {
            if let Event::Key(k) = event::read().map_err(|e| e.to_string())? {
                if k.kind == KeyEventKind::Press && app.key(k.code) {
                    break;
                }
            }
        }
    }
    drop(terminal);
    drop(guard);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn rendered(w: &Wizard<'_>, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| w.draw(frame)).unwrap();
        terminal.backend().buffer().clone()
    }

    #[test]
    fn default_wizard_requires_explicit_warning_continue_or_back() {
        let catalog = tuxup_catalog::builtin();
        let mut wizard = Wizard::new(&catalog, Lang::En, false);
        wizard.app.test_host.ram_mib = 0;
        wizard.app.test_host.swap_mib = 0;
        wizard.candidates = vec!["tailscale".to_string()];
        wizard.screen = Screen::Apps;
        wizard.key(KeyCode::Enter);
        assert_eq!(wizard.screen, Screen::Confirm);
        assert!(wizard.fit_warning.is_some());
        assert!(wizard.options()[0].contains("Continue"));
        wizard.selected = 2;
        wizard.key(KeyCode::Enter);
        assert_eq!(wizard.screen, Screen::Apps);
        assert!(wizard.fit_warning.is_none());
    }

    #[test]
    fn wizard_navigation_footer_highlight_and_logo_render() {
        let c = tuxup_catalog::builtin();
        let mut w = Wizard::new(&c, Lang::En, true);
        w.screen = Screen::Home;
        w.back_stack.clear();
        let buffer = rendered(&w, 110, 40);
        let text = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<String>();
        assert!(text.contains("tuxup") && text.contains("Linux server setup"));
        assert!(text.contains("Esc quit"));
        let selected = &buffer[(0, 9)];
        assert_eq!(selected.bg, Color::Cyan);
        assert_eq!(selected.fg, Color::Black);
        w.screen = Screen::Home;
        w.selected = 4;
        w.key(KeyCode::Enter);
        assert_eq!(w.screen, Screen::Settings);
        assert!(rendered(&w, 80, 24)
            .content
            .iter()
            .any(|cell| cell.symbol() == "E"));
        assert!(w.back_stack.last() == Some(&Screen::Home));
        assert_eq!(w.options().len(), 2);
        assert_eq!(w.options()[0], "Choose language");
        assert!(!w.key(KeyCode::Esc));
        assert_eq!(w.screen, Screen::Home);
        w.screen = Screen::Home;
        w.back_stack.clear();
        w.key(KeyCode::Enter);
        assert_eq!(w.screen, Screen::Goal);
        let sub_text = rendered(&w, 80, 24)
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(sub_text.contains("Esc back"));
        assert!(!w.key(KeyCode::Esc));
        assert_eq!(w.screen, Screen::Home);
        w.screen = Screen::Home;
        w.back_stack.clear();
        w.key(KeyCode::Down);
        w.key(KeyCode::Enter);
        assert_eq!(w.screen, Screen::Apps);
        assert!(!w.key(KeyCode::Esc));
        assert_eq!(w.screen, Screen::Home);
        w.screen = Screen::Home;
        w.back_stack.clear();
        w.key(KeyCode::Down);
        w.key(KeyCode::Down);
        w.key(KeyCode::Down);
        w.key(KeyCode::Enter);
        assert_eq!(w.screen, Screen::Confirm);
        assert!(!w.key(KeyCode::Esc));
        assert_eq!(w.screen, Screen::Home);
        let compact = rendered(&w, 80, 19);
        assert!(compact.content.iter().any(|cell| cell.symbol() == ">"));
        assert!(compact.content.iter().any(|cell| cell.symbol() == "_"));
    }

    #[test]
    fn trilingual_keys_are_present_and_options_are_bounded() {
        let keys = [
            "language",
            "english",
            "japanese",
            "chinese",
            "home",
            "install",
            "manage",
            "setup",
            "settings",
            "goal",
            "private",
            "website",
            "files",
            "media",
            "automation",
            "all",
        ];
        for lang in [Lang::En, Lang::Ja, Lang::Zh] {
            for key in keys {
                assert_ne!(copy(lang, key), "???");
                assert!(!copy(lang, key).is_empty());
            }
        }
        let c = tuxup_catalog::builtin();
        let mut w = Wizard::new(&c, Lang::En, true);
        w.candidates = c.apps.iter().map(|app| app.id.clone()).collect();
        for screen in [
            Screen::Language,
            Screen::Home,
            Screen::Settings,
            Screen::UpdateCheck,
            Screen::Goal,
            Screen::Confirm,
            Screen::Details,
            Screen::Result,
            Screen::Doctor,
            Screen::Apps,
        ] {
            w.screen = screen;
            assert!(w.options().len() <= MAX_OPTIONS, "{screen:?}");
        }
        w.selected = 6;
        assert!(w.options().len() <= MAX_OPTIONS);
    }
    struct DoctorMock;
    impl tuxup_core::doctor::DoctorProbes for DoctorMock {
        fn os_info(&self) -> Result<tuxup_core::os::OsInfo, String> {
            Ok(tuxup_core::os::OsInfo {
                id: "debian".into(),
                version_id: "12".into(),
                pretty_name: "Debian 12".into(),
            })
        }
        fn architecture(&self) -> String {
            "x86_64".into()
        }
        fn memory_bytes(&self) -> Result<(u64, u64), String> {
            Ok((2 << 30, 2 << 30))
        }
        fn free_disk_bytes(&self) -> Result<u64, String> {
            Ok(10 << 30)
        }
        fn docker_ready(&self) -> Result<(), String> {
            Ok(())
        }
        fn authorized_keys_nonempty(&self) -> bool {
            true
        }
        fn state_readable(&self) -> Result<(), String> {
            Ok(())
        }
    }

    struct UpdateMock {
        response: Result<Vec<u8>, String>,
        fetches: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        writes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl tuxup_core::self_update::SelfUpdateBackend for UpdateMock {
        fn fetch(&mut self, _: &str) -> Result<Vec<u8>, String> {
            self.fetches
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.response.clone()
        }
        fn sha256(&mut self, _: &[u8]) -> Result<String, String> {
            self.writes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(String::new())
        }
        fn replace(&mut self, _: &std::path::Path, _: &[u8]) -> Result<(), String> {
            self.writes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    fn update_wizard(
        lang: Lang,
        response: Result<Vec<u8>, String>,
    ) -> (
        Wizard<'static>,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) {
        let fetches = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let writes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let backend = UpdateMock {
            response,
            fetches: fetches.clone(),
            writes: writes.clone(),
        };
        let catalog = Box::leak(Box::new(tuxup_catalog::builtin()));
        let doctor = tuxup_core::doctor::diagnose(&DoctorMock);
        let mut wizard =
            Wizard::from_report_with_backend(catalog, lang, false, doctor, Box::new(backend));
        wizard.screen = Screen::Home;
        (wizard, fetches, writes)
    }

    fn poll_until_update_finishes(wizard: &mut Wizard<'_>) {
        for _ in 0..10_000 {
            wizard.poll_update_check();
            if wizard.update_task.is_none() {
                return;
            }
            std::thread::yield_now();
        }
        panic!("mock update check did not finish");
    }

    #[test]
    fn update_check_settings_navigation_is_bilingual_read_only_and_escape_returns() {
        for lang in [Lang::En, Lang::Zh] {
            let expected_label = I18n::new(lang).t("tui.settings.check_updates");
            let response = if lang == Lang::En {
                br#"{"tag_name":"v9.9.9"}"#.to_vec()
            } else {
                br#"{"tag_name":"v1.2.3"}"#.to_vec()
            };
            let (mut wizard, fetches, writes) = update_wizard(lang, Ok(response));
            wizard.selected = 4;
            assert!(!wizard.key(KeyCode::Enter));
            assert_eq!(wizard.screen, Screen::Settings);
            assert!(wizard
                .options()
                .iter()
                .any(|option| option == expected_label));
            wizard.selected = 1;
            assert!(!wizard.key(KeyCode::Enter));
            assert_eq!(wizard.screen, Screen::UpdateCheck);
            poll_until_update_finishes(&mut wizard);
            let text = rendered(&wizard, 100, 30)
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            let compact = text
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>();
            let expected = expected_label
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>();
            assert!(compact.contains(&expected), "rendered text: {text}");
            if lang == Lang::En {
                assert!(text.contains("tuxup self-update"));
            } else {
                let current_status = I18n::new(lang).t("tui.update.current_status");
                let current_status = current_status
                    .chars()
                    .filter(|ch| !ch.is_whitespace())
                    .collect::<String>();
                assert!(compact.contains(&current_status));
            }
            assert_eq!(fetches.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 0);
            assert!(!wizard.key(KeyCode::Esc));
            assert_eq!(wizard.screen, Screen::Settings);
            assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 0);
        }
    }

    #[test]
    fn update_check_errors_render_and_escape_without_writes() {
        let (mut wizard, fetches, writes) = update_wizard(Lang::En, Err("offline".into()));
        wizard.selected = 4;
        wizard.key(KeyCode::Enter);
        wizard.selected = 1;
        wizard.key(KeyCode::Enter);
        poll_until_update_finishes(&mut wizard);
        let text = rendered(&wizard, 100, 30)
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        let compact = text
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>();
        assert!(compact.contains("Updatecheckfailed") && compact.contains("offline"));
        assert_eq!(fetches.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(!wizard.key(KeyCode::Esc));
        assert_eq!(wizard.screen, Screen::Settings);
    }

    #[test]
    fn doctor_view_localizes_remediation_and_esc_returns_home() {
        for lang in [Lang::En, Lang::Zh] {
            let catalog = tuxup_catalog::builtin();
            let mut report = tuxup_core::doctor::diagnose(&DoctorMock);
            let docker = &mut report.checks[4];
            docker.status = tuxup_core::doctor::DoctorStatus::Warn;
            docker.hint = Some("Docker is unavailable".into());
            docker.remediation = Some("Review docker install plan".into());
            let mut wizard = Wizard::from_report(&catalog, lang, false, report);
            wizard.screen = Screen::Home;
            wizard.selected = 2;
            assert!(!wizard.key(KeyCode::Enter));
            assert_eq!(wizard.screen, Screen::Doctor);
            let text = rendered(&wizard, 110, 32)
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            let compact = text
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>();
            let remediation = I18n::new(lang)
                .t("doctor.docker.remediation")
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>();
            assert!(compact.contains(&remediation));
            assert!(!wizard.key(KeyCode::Esc));
            assert_eq!(wizard.screen, Screen::Home);
        }
    }

    #[test]
    fn doctor_view_renders_seven_injected_checks_and_esc_returns_home() {
        let c = tuxup_catalog::builtin();
        let mut w = Wizard::with_doctor_probes(&c, Lang::Zh, false, &DoctorMock);
        w.screen = Screen::Home;
        w.selected = 2;
        assert!(!w.key(KeyCode::Enter));
        assert_eq!(w.screen, Screen::Doctor);
        assert_eq!(w.doctor.checks.len(), 7);
        let text = rendered(&w, 100, 30)
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        let compact = text
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>();
        assert!(compact.contains(I18n::new(Lang::Zh).t("doctor.status.pass")));
        assert!(compact.contains(I18n::new(Lang::Zh).t("doctor.os.pass")));
        assert!(!w.key(KeyCode::Esc));
        assert_eq!(w.screen, Screen::Home);
    }

    #[test]
    fn doctor_home_entry_is_trilingual() {
        let c = tuxup_catalog::builtin();
        for lang in [Lang::En, Lang::Ja, Lang::Zh] {
            let w = Wizard::new(&c, lang, false);
            let expected = I18n::new(lang).t("tui.doctor.entry");
            assert!(w.options().iter().any(|option| option == expected));
            assert_ne!(w.app.i18n.t("tui.doctor.entry"), "tui.doctor.entry");
        }
    }

    #[test]
    fn state_machine_escape_and_language_roundtrip() {
        let c = tuxup_catalog::builtin();
        let mut w = Wizard::new(&c, Lang::En, true);
        w.screen = Screen::Home;
        w.key(KeyCode::Enter);
        assert_eq!(w.screen, Screen::Goal);
        w.key(KeyCode::Esc);
        assert_eq!(w.screen, Screen::Home);
    }
    #[test]
    fn no_tty_path_is_safe_and_resources_have_profiles() {
        assert!(!is_interactive(false, true));
        assert!(!is_interactive(true, false));
        assert!(is_low_resource(1024));
        assert!(!is_low_resource(8192));
        let c = tuxup_catalog::builtin();
        let mut low = Wizard::new(&c, Lang::En, true);
        low.low_resource = true;
        low.candidates = low.for_goal(5);
        low.candidates.sort_by_key(|id| c.app(id).unwrap().ram_mib);
        assert!(
            c.app(low.candidates.first().unwrap()).unwrap().ram_mib
                <= c.app(low.candidates.last().unwrap()).unwrap().ram_mib
        );
        let standard = low.for_goal(5);
        assert_ne!(low.candidates, standard);
    }
    #[test]
    fn no_beginner_copy_exposes_forbidden_terms() {
        let keys = [
            "language",
            "english",
            "japanese",
            "chinese",
            "home",
            "install",
            "manage",
            "setup",
            "settings",
            "goal",
            "private",
            "website",
            "files",
            "media",
            "automation",
            "all",
        ];
        let mut copy = Vec::new();
        for lang in [Lang::En, Lang::Ja, Lang::Zh] {
            copy.extend(keys.iter().map(|key| super::copy(lang, key)));
            for category in ["self-hosting", "networking", "web", "ops"] {
                copy.push(super::summary(lang, category));
            }
        }
        for text in copy {
            let lower = text.to_lowercase();
            for term in ["fits", "udp", "requires:", "mib", "41641:41641"] {
                assert!(!lower.contains(term), "forbidden term {term}: {text}");
            }
        }
    }
}
