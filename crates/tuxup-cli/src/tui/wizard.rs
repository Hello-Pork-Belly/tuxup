use super::*;
use ratatui::widgets::ListState;

const MAX_OPTIONS: usize = 7;
const COPY: [(&str, &str, &str); 15] = [
    ("language", "Choose a language", "选择语言"),
    ("english", "English", "English"),
    ("chinese", "中文", "中文"),
    ("home", "What would you like to do?", "你想做什么？"),
    ("install", "Install an app", "安装一个应用"),
    ("manage", "Manage installed apps", "管理已安装的应用"),
    ("setup", "Set up this server", "新手安全准备"),
    (
        "settings",
        "Settings (Language / 中文)",
        "设置 (语言 / English)",
    ),
    ("goal", "What kind of app?", "你想用它做什么？"),
    ("private", "Private access to my server", "远程安全访问"),
    ("website", "Website or blog", "网站或博客"),
    ("files", "Files and photos", "文件和照片"),
    ("media", "Media streaming", "媒体播放"),
    ("automation", "Automation", "自动化"),
    ("all", "Show all apps", "显示所有应用"),
];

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
            Screen::Language => vec![t("english"), t("chinese")],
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
                t("install"),
                if self.lang == Lang::En {
                    "Details (ports, Docker, files)".into()
                } else {
                    "详情（端口、Docker、文件）".into()
                },
                if self.lang == Lang::En {
                    "Back".into()
                } else {
                    "返回".into()
                },
            ],
            Screen::Details => vec![
                if self.lang == Lang::En {
                    "Preview / Dry-run".into()
                } else {
                    "预览 / 演练".into()
                },
                if self.lang == Lang::En {
                    "Back".into()
                } else {
                    "返回".into()
                },
            ],
            Screen::Doctor => vec![self.app.i18n.t("tui.doctor.back").to_owned()],
            Screen::Settings => vec![
                self.app.i18n.t("tui.settings.language").to_owned(),
                self.app.i18n.t("tui.settings.check_updates").to_owned(),
            ],
            Screen::UpdateCheck => vec![self.app.i18n.t("tui.update.back").to_owned()],
            Screen::Result => vec![
                if self.lang == Lang::En {
                    "Return home".into()
                } else {
                    "返回首页".into()
                },
                if self.lang == Lang::En {
                    "Install another app".into()
                } else {
                    "继续安装应用".into()
                },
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
                    self.lang = if self.selected == 0 {
                        Lang::En
                    } else {
                        Lang::Zh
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
                    _ => self.navigate(Screen::Apps),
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
            4 => &["automation", "ops"],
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
                if self.lang == Lang::En {
                    format!("Install {}?", app.name)
                } else {
                    format!("安装{}？", app.name)
                }
            } else if self.lang == Lang::En {
                "Set up this server?".into()
            } else {
                "准备此服务器？".into()
            }
        } else {
            match self.screen {
                Screen::Language => copy(self.lang, "language"),
                Screen::Home => copy(self.lang, "home"),
                Screen::Goal => copy(self.lang, "goal"),
                Screen::Apps => {
                    if self.lang == Lang::En {
                        "Choose an app"
                    } else {
                        "选择应用"
                    }
                }
                Screen::Confirm => {
                    if self.lang == Lang::En {
                        "Install this app?"
                    } else {
                        "安装这个应用？"
                    }
                }
                Screen::Details => {
                    if self.lang == Lang::En {
                        "Details"
                    } else {
                        "详情"
                    }
                }
                Screen::Doctor => self.app.i18n.t("doctor.overall"),
                Screen::Settings => self.app.i18n.t("tui.settings.title"),
                Screen::UpdateCheck => self.app.i18n.t("tui.settings.check_updates"),
                Screen::Result => {
                    if self.lang == Lang::En {
                        "Done"
                    } else {
                        "完成"
                    }
                }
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
                            if self.lang == Lang::En {
                                "Linux server setup"
                            } else {
                                "Linux 服务器向导"
                            },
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
                .app
                .current_app()
                .map(|a| {
                    format!(
                        "{}\n{}\n{} {} MB\n{}\n{}",
                        a.name,
                        summary(self.lang, &a.category),
                        if self.lang == Lang::En {
                            "Uses about"
                        } else {
                            "预计占用约"
                        },
                        a.ram_mib,
                        if self.lang == Lang::En {
                            "Nothing else on this server will change."
                        } else {
                            "服务器上的其他内容不会改变。"
                        },
                        if self.lang == Lang::En {
                            "You can remove it later from Manage installed apps."
                        } else {
                            "之后可在“管理已安装的应用”中移除。"
                        }
                    )
                })
                .unwrap_or_else(|| {
                    if self.lang == Lang::En {
                        "Server preparation will check safety before making changes.".into()
                    } else {
                        "服务器准备操作会先检查安全条件。".into()
                    }
                }),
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
                    if self.lang == Lang::En {
                        "Showing lighter choices first.".into()
                    } else {
                        "轻量选项优先显示。".into()
                    }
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
            Paragraph::new(if self.back_stack.is_empty() {
                if self.lang == Lang::En {
                    "↑↓ move · Enter choose · Esc quit"
                } else {
                    "↑↓ 移动 · Enter 确认 · Esc 退出"
                }
            } else if self.lang == Lang::En {
                "↑↓ move · Enter choose · Esc back"
            } else {
                "↑↓ 移动 · Enter 确认 · Esc 返回"
            })
            .style(Style::default().add_modifier(Modifier::DIM)),
            footer_row,
        );
    }
}

fn summary(lang: Lang, category: &str) -> &'static str {
    let zh = lang == Lang::Zh;
    match category {
        "networking-access" => {
            if zh {
                "从其他设备安全连接到服务器。"
            } else {
                "Connect to your server from your other devices."
            }
        }
        "web-sites" | "web-publishing" => {
            if zh {
                "轻松搭建网站或博客。"
            } else {
                "A simple way to run a website or blog."
            }
        }
        "media-cloud" => {
            if zh {
                "在自己的设备上保存并播放内容。"
            } else {
                "Keep and enjoy your files on your own devices."
            }
        }
        "automation" | "ops-automation" => {
            if zh {
                "让日常任务自动完成。"
            } else {
                "Make everyday tasks happen automatically."
            }
        }
        _ => {
            if zh {
                "帮助管理你的服务器。"
            } else {
                "A helpful addition to your server."
            }
        }
    }
}

fn copy(lang: Lang, key: &str) -> &'static str {
    COPY.iter()
        .find(|r| r.0 == key)
        .map(|r| if lang == Lang::En { r.1 } else { r.2 })
        .expect("wizard translation key missing")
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
    fn bilingual_keys_match_and_options_are_bounded() {
        let english_keys = COPY.iter().map(|x| x.0).collect::<Vec<_>>();
        let chinese_keys = COPY.iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(english_keys, chinese_keys);
        assert_eq!(COPY.iter().filter(|row| row.1.is_empty()).count(), 0);
        assert_eq!(COPY.iter().filter(|row| row.2.is_empty()).count(), 0);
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
        assert!(compact.contains("通过") && compact.contains("操作系统受支持"));
        assert!(!w.key(KeyCode::Esc));
        assert_eq!(w.screen, Screen::Home);
    }

    #[test]
    fn doctor_home_entry_is_bilingual() {
        let c = tuxup_catalog::builtin();
        for (lang, expected) in [
            (Lang::En, "Check this server (Doctor)"),
            (Lang::Zh, "主机自检 (Doctor)"),
        ] {
            let w = Wizard::new(&c, lang, false);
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
        let mut copy = COPY
            .iter()
            .flat_map(|row| [row.1, row.2])
            .collect::<Vec<_>>();
        for category in [
            "networking-access",
            "web-sites",
            "media-cloud",
            "automation",
            "ops-security",
        ] {
            copy.push(summary(Lang::En, category));
            copy.push(summary(Lang::Zh, category));
        }
        for s in copy {
            let lower = s.to_lowercase();
            for term in ["fits", "udp", "requires:", "mib", "41641:41641"] {
                assert!(!lower.contains(term), "forbidden term {term}: {s}");
            }
        }
    }
}
