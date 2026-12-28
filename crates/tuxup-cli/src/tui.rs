use std::io::{stdout, IsTerminal};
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
use tuxup_catalog::{uninstall_plan_for, App, Catalog};
use tuxup_core::{
    apply, build_backup_plan, build_docker_install_plan, build_harden_plan,
    build_proxy_engine_plan_with_installed, build_restore_plan, preview, rollback, ApplyStatus,
    BackupConfig, ChangePreview, DockerConfig, ExecutionGate, HardenConfig, LocalExecutor,
    MockExecutor, ProxyEngine, ProxyEngineConfig, ProxyProfile, SslMode, StateFile, StateLock,
    StepReversibility, SystemExecutor,
};
use tuxup_i18n::{visible_apps, I18n, Lang};

mod wizard;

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
    focus: Focus,
    search: Option<String>,
    search_editing: bool,
    cf_cert_path: String,
    cf_key_path: String,
    cf_path_input: Option<CfPathField>,
    help_open: bool,
    workflow: Workflow,
    result: Option<String>,
    cached_preview: Option<ChangePreview>,
    fit_warning: Option<String>,
    deployment_option: Option<String>,
    multisite_enabled: bool,
    enable_machine_learning: bool,
    media_streaming_profile: bool,
    uninstall_selected: bool,
    os_override: Option<tuxup_core::SupportedOs>,
    host_os: String,
    memory_mib: Option<(u64, u64)>,
    docker_ready: bool,
    state_path: PathBuf,
    #[cfg(test)]
    test_state_dir: Option<PathBuf>,
    executor: Box<dyn SystemExecutor>,
    #[cfg(test)]
    test_host: tuxup_core::preflight::HostSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CfPathField {
    Certificate,
    PrivateKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Navigation,
    Apps,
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
            focus: Focus::Navigation,
            search: None,
            search_editing: false,
            cf_cert_path: String::new(),
            cf_key_path: String::new(),
            cf_path_input: None,
            help_open: false,
            workflow: Workflow::Browse,
            result: None,
            cached_preview: None,
            fit_warning: None,
            deployment_option: None,
            multisite_enabled: false,
            enable_machine_learning: false,
            media_streaming_profile: false,
            uninstall_selected: false,
            os_override: None,
            host_os: tuxup_core::detect_current()
                .map(|os| os.pretty_name().to_string())
                .unwrap_or_else(|_| "OS unknown".to_string()),
            memory_mib: memory_values(),
            docker_ready: docker_ready(),
            state_path: StateFile::default_path(),
            #[cfg(test)]
            test_state_dir: None,
            executor: Box::new(LocalExecutor::new(false)),
            #[cfg(test)]
            test_host: tuxup_core::preflight::HostSnapshot {
                ram_mib: 8192,
                swap_mib: 1024,
                disk_free_mib: 50000,
                architecture: "x86_64".to_string(),
                supported_os: true,
                listening_ports: std::collections::BTreeSet::new(),
            },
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
        let category_id = if self.search.is_some() {
            None
        } else {
            let Some(category) = self.current_category() else {
                return Vec::new();
            };
            Some(category.id.as_str())
        };
        visible_apps(self.catalog, self.i18n.lang())
            .into_iter()
            .filter(|app| category_id.map_or(true, |id| app.category == id))
            .filter(|app| {
                self.search.as_ref().map_or(true, |query| {
                    let query = query.to_lowercase();
                    app.name.to_lowercase().contains(&query)
                        || app.id.to_lowercase().contains(&query)
                        || app.description.to_lowercase().contains(&query)
                })
            })
            .collect()
    }

    fn current_app(&self) -> Option<&'a App> {
        self.current_apps().get(self.app_index).copied()
    }

    fn is_tls_view(&self) -> bool {
        self.category_index == self.catalog.categories.len() + 3
    }

    fn begin_cf_path_input(&mut self) {
        self.cf_path_input = Some(if self.cf_cert_path.is_empty() {
            CfPathField::Certificate
        } else if self.cf_key_path.is_empty() {
            CfPathField::PrivateKey
        } else {
            return;
        });
        self.cached_preview = None;
    }

    fn handle_key(&mut self, code: KeyCode) -> bool {
        if let Some(field) = self.cf_path_input {
            match code {
                KeyCode::Esc => self.cf_path_input = None,
                KeyCode::Enter => {
                    self.cf_path_input = match field {
                        CfPathField::Certificate => Some(CfPathField::PrivateKey),
                        CfPathField::PrivateKey => None,
                    };
                }
                KeyCode::Backspace => match field {
                    CfPathField::Certificate => {
                        self.cf_cert_path.pop();
                    }
                    CfPathField::PrivateKey => {
                        self.cf_key_path.pop();
                    }
                },
                KeyCode::Char(ch) if !ch.is_control() => match field {
                    CfPathField::Certificate => self.cf_cert_path.push(ch),
                    CfPathField::PrivateKey => self.cf_key_path.push(ch),
                },
                _ => {}
            }
            self.cached_preview = None;
            return false;
        }
        if self.help_open {
            if matches!(code, KeyCode::Esc | KeyCode::Char('?')) {
                self.help_open = false;
            }
            return false;
        }
        if self.search_editing {
            if let Some(query) = self.search.as_mut() {
                match code {
                    KeyCode::Esc => {
                        self.search = None;
                        self.search_editing = false;
                        self.app_index = 0;
                    }
                    KeyCode::Enter => {
                        self.search_editing = false;
                        self.focus = Focus::Apps;
                    }
                    KeyCode::Backspace => {
                        query.pop();
                        self.app_index = 0;
                    }
                    KeyCode::Char(ch) if !ch.is_control() => {
                        query.push(ch);
                        self.app_index = 0;
                    }
                    _ => {}
                }
                return false;
            }
        }
        if self.search.is_some() && code == KeyCode::Esc {
            self.search = None;
            self.app_index = 0;
            return false;
        }
        match code {
            KeyCode::Char('?') => self.help_open = true,
            KeyCode::Char('/') => {
                self.search = Some(String::new());
                self.search_editing = true;
                self.focus = Focus::Apps;
                self.app_index = 0;
            }
            KeyCode::Char('1' | '2' | '3' | '4') if self.is_tls_view() => {
                self.app_index = match code {
                    KeyCode::Char('1') => 0,
                    KeyCode::Char('2') => 1,
                    KeyCode::Char('3') => 2,
                    _ => 3,
                };
                self.cached_preview = None;
                if self.app_index == 1 {
                    self.begin_cf_path_input();
                }
            }
            KeyCode::Char('q') => return true,
            KeyCode::Esc if self.workflow == Workflow::Browse => return true,
            KeyCode::Char('l') => {
                self.i18n.toggle();
                #[cfg(not(test))]
                crate::config::save_lang(self.i18n.lang());
            }
            KeyCode::Enter if self.workflow == Workflow::Browse => {
                if self.is_tls_view()
                    && self.app_index == 1
                    && (self.cf_cert_path.is_empty() || self.cf_key_path.is_empty())
                {
                    self.begin_cf_path_input();
                    return false;
                }
                self.result = None;
                self.cached_preview = None;
                self.fit_warning = None;
                if let Some(app) = self.current_app().filter(|_| !self.uninstall_selected) {
                    match self.fit_check(app) {
                        Ok((report, _host))
                            if report.tier == tuxup_core::preflight::FitTier::Blocked =>
                        {
                            self.result = Some(format!(
                                "{}: {}",
                                self.i18n.t("preflight.blocked"),
                                self.i18n.t("preflight.blocked.advice")
                            ));
                            self.workflow = Workflow::Result;
                            return false;
                        }
                        Ok((report, host))
                            if report.tier == tuxup_core::preflight::FitTier::Warning =>
                        {
                            self.fit_warning = Some(format!("{}\n{}: {} MiB RAM + {} MiB swap; {}: {} MiB. {}: {} MiB RAM; {}: {} MiB. {}", self.i18n.t("preflight.warning"), self.i18n.t("preflight.machine"), host.ram_mib, host.swap_mib, self.i18n.t("preflight.free_disk"), host.disk_free_mib, self.i18n.t("preflight.recommended_specs"), app.ram_mib, self.i18n.t("preflight.minimum_disk"), app.min_disk_mib, self.i18n.t("preflight.risk")));
                        }
                        Ok(_) => {}
                        Err(_error) => {
                            self.result = Some(format!(
                                "{}: {}",
                                self.i18n.t("preflight.blocked"),
                                self.i18n.t("preflight.blocked.advice")
                            ));
                            self.workflow = Workflow::Result;
                            return false;
                        }
                    }
                }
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
                self.fit_warning = None;
            }
            KeyCode::Char('m') if self.current_app().is_some_and(|app| app.id == "wordpress") => {
                self.multisite_enabled = !self.multisite_enabled;
                self.cached_preview = None;
                self.workflow = Workflow::Browse;
            }
            KeyCode::Char('e') if self.current_app().is_some_and(|app| app.id == "immich") => {
                self.enable_machine_learning = !self.enable_machine_learning;
                self.cached_preview = None;
                self.workflow = Workflow::Browse;
            }
            KeyCode::Char('m')
                if self.current_app().is_none()
                    && (self.category_index == self.catalog.categories.len() + 2
                        || self.category_index == self.catalog.categories.len() + 3) =>
            {
                self.media_streaming_profile = !self.media_streaming_profile;
                self.cached_preview = None;
                self.workflow = Workflow::Browse;
            }
            KeyCode::Char('u') if self.current_app().is_some() => {
                self.uninstall_selected = !self.uninstall_selected;
                self.cached_preview = None;
                self.workflow = Workflow::Browse;
            }
            KeyCode::Char('n') | KeyCode::Esc if self.workflow == Workflow::Confirm => {
                if self.fit_warning.is_some() {
                    self.workflow = Workflow::Browse;
                    self.cached_preview = None;
                    self.fit_warning = None;
                    self.result = None;
                } else {
                    self.workflow = Workflow::Result;
                    self.result = Some(self.i18n.t("tui.cancelled").to_string());
                }
            }
            KeyCode::Char('y') if self.workflow == Workflow::Confirm => self.execute(false, false),
            KeyCode::Char('d')
                if self.workflow == Workflow::Confirm && self.fit_warning.is_none() =>
            {
                self.execute(true, false)
            }
            KeyCode::Char('r')
                if self.workflow == Workflow::Confirm && self.fit_warning.is_none() =>
            {
                self.execute(false, true)
            }
            KeyCode::Left | KeyCode::BackTab => self.focus = Focus::Navigation,
            KeyCode::Right | KeyCode::Tab => self.focus = Focus::Apps,
            KeyCode::Down | KeyCode::Char('j') if self.focus == Focus::Navigation => {
                let len = self.catalog.categories.len() + CORE_VIEWS.len();
                if len > 0 {
                    self.category_index = (self.category_index + 1) % len;
                }
                self.app_index = 0;
                self.uninstall_selected = false;
                self.cached_preview = None;
                self.workflow = Workflow::Browse;
            }
            KeyCode::Up | KeyCode::Char('k') if self.focus == Focus::Navigation => {
                let len = self.catalog.categories.len() + CORE_VIEWS.len();
                if len > 0 {
                    self.category_index = (self.category_index + len - 1) % len;
                }
                self.app_index = 0;
                self.uninstall_selected = false;
                self.cached_preview = None;
                self.workflow = Workflow::Browse;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = self.current_apps().len();
                if len == 0 && self.category_index >= self.catalog.categories.len() {
                    let options = match self.category_index - self.catalog.categories.len() {
                        2 => 3,
                        3 => 4,
                        4 => 2,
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
                        3 => 4,
                        4 => 2,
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

    fn fit_check(
        &self,
        app: &App,
    ) -> Result<
        (
            tuxup_core::preflight::FitReport,
            tuxup_core::preflight::HostSnapshot,
        ),
        String,
    > {
        let host = self.host_snapshot()?;
        let ports: Vec<u16> = app.ports.iter().map(|port| port.host).collect();
        let report = tuxup_core::preflight::check_app_fit(
            &host,
            &app.id,
            u64::from(app.ram_mib),
            u64::from(app.min_disk_mib),
            &ports,
        );
        Ok((report, host))
    }

    #[cfg(test)]
    fn host_snapshot(&self) -> Result<tuxup_core::preflight::HostSnapshot, String> {
        Ok(self.test_host.clone())
    }

    #[cfg(not(test))]
    fn host_snapshot(&self) -> Result<tuxup_core::preflight::HostSnapshot, String> {
        tuxup_core::preflight::HostProbe::snapshot(&tuxup_core::preflight::SystemHostProbe)
    }

    fn selected_plan(&self) -> Result<tuxup_core::Plan, String> {
        if let Some(app) = self.current_app() {
            if self.uninstall_selected {
                return uninstall_plan_for(self.catalog, &app.id)
                    .map_err(|error| error.to_string());
            }
            let env_overrides = if app.id == "immich" {
                vec![(
                    "enable_machine_learning".to_string(),
                    self.enable_machine_learning.to_string(),
                )]
            } else {
                Vec::new()
            };
            let mut plan = tuxup_catalog::build_compose_plan_with_wordpress_config(
                app,
                &[],
                &env_overrides,
                None,
                self.deployment_option.as_deref(),
                &tuxup_core::WordPressConfig {
                    multisite: self.multisite_enabled,
                    ..Default::default()
                },
            )
            .map_err(|error| error.to_string())?;
            if !self.docker_ready {
                let os = match self
                    .os_override
                    .map(Ok)
                    .unwrap_or_else(tuxup_core::detect_current)
                {
                    Ok(os) => os,
                    Err(_) if cfg!(test) => tuxup_core::SupportedOs::DebianBookworm,
                    Err(error) => return Err(error.to_string()),
                };
                let docker = build_docker_install_plan(&DockerConfig::default(), os)
                    .map_err(|error| error.to_string())?;
                prepend_docker_steps(&mut plan, docker, self.i18n.t("preflight.docker_first"));
            }
            return Ok(plan);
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
                        profile: if self.media_streaming_profile {
                            ProxyProfile::MediaStreaming
                        } else {
                            ProxyProfile::Standard
                        },
                        ..ProxyEngineConfig::default()
                    },
                    None,
                )
                .map_err(|error| error.to_string())
            }
            3 if self.app_index == 3 => {
                let cloudflared = self
                    .catalog
                    .app("cloudflared")
                    .ok_or_else(|| "cloudflared catalog entry is missing".to_string())?;
                let mut plan = tuxup_catalog::build_compose_plan(cloudflared, &[], None)
                    .map_err(|error| error.to_string())?;
                if !self.docker_ready {
                    let docker = build_docker_install_plan(&DockerConfig::default(), os)
                        .map_err(|error| error.to_string())?;
                    prepend_docker_steps(&mut plan, docker, self.i18n.t("preflight.docker_first"));
                }
                Ok(plan)
            }
            3 => {
                let ssl = match self.app_index % 3 {
                    1 => SslMode::CloudflareOriginCert,
                    2 => SslMode::HttpOnly,
                    _ => SslMode::LetsEncrypt,
                };
                build_proxy_engine_plan_with_installed(
                    &ProxyEngineConfig {
                        engine: ProxyEngine::Caddy,
                        ssl,
                        certificate_path: (ssl == SslMode::CloudflareOriginCert
                            && !self.cf_cert_path.is_empty())
                        .then(|| PathBuf::from(&self.cf_cert_path)),
                        private_key_path: (ssl == SslMode::CloudflareOriginCert
                            && !self.cf_key_path.is_empty())
                        .then(|| PathBuf::from(&self.cf_key_path)),
                        domain: Some("site.example.invalid".to_string()),
                        email: Some("operator@example.invalid".to_string()),
                        upstream: Some("localhost:8080".to_string()),
                        profile: if self.media_streaming_profile {
                            ProxyProfile::MediaStreaming
                        } else {
                            ProxyProfile::Standard
                        },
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
                        retention_days: 7,
                        rolling_archive: false,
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
        if let Some(app) = self.current_app().filter(|_| !self.uninstall_selected) {
            let Ok((fit, _host)) = self.fit_check(app) else {
                self.result = Some(self.i18n.t("preflight.blocked").to_string());
                self.workflow = Workflow::Result;
                return;
            };
            if fit.tier == tuxup_core::preflight::FitTier::Blocked {
                self.result = Some(format!(
                    "{}: {}",
                    self.i18n.t("preflight.blocked"),
                    self.i18n.t("preflight.blocked.advice")
                ));
                self.workflow = Workflow::Result;
                return;
            }
        }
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
            .unwrap_or_else(|| {
                vec![
                    "debian-12".to_string(),
                    "ubuntu-22.04".to_string(),
                    "ubuntu-24.04".to_string(),
                ]
            });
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
        if !dry_run
            && (matches!(plan.id.as_str(), "docker-install" | "docker-uninstall")
                || plan
                    .steps
                    .iter()
                    .any(|step| step.id == "docker-install-engine"))
        {
            self.docker_ready = docker_ready();
        }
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
                Constraint::Length(4),
                Constraint::Min(5),
                Constraint::Length(3),
            ])
            .split(area);

        let (total, available) = self
            .memory_mib
            .map(|(total, available)| (total.to_string(), available.to_string()))
            .unwrap_or_else(|| ("?".into(), "?".into()));
        let title = Paragraph::new(vec![
            Line::from(vec![
                Span::styled(
                    self.i18n.t("tui.title"),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!(
                    "  {} · RAM {available}/{total} MiB · {}",
                    self.host_os,
                    self.i18n.t(if self.docker_ready {
                        "tui.docker.ready"
                    } else {
                        "tui.docker.missing"
                    })
                )),
            ]),
            Line::from(format!(
                "{}  ·  [{}]",
                self.i18n.t("tui.languages"),
                self.i18n.lang().code()
            )),
        ])
        .block(Block::default().borders(Borders::ALL));
        frame.render_widget(title, rows[0]);

        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(28),
                Constraint::Percentage(36),
                Constraint::Min(30),
            ])
            .split(rows[1]);

        self.render_categories(frame, columns[0]);
        self.render_apps(frame, columns[1]);
        self.render_preview(frame, columns[2]);

        let help_text = if let Some(query) = &self.search {
            format!(
                "{} {query}  {}",
                self.i18n.t("tui.search.label"),
                self.i18n.t("tui.search.hint")
            )
        } else {
            self.i18n.t("tui.help").to_string()
        };
        let help = Paragraph::new(help_text)
            .block(Block::default().borders(Borders::ALL))
            .wrap(Wrap { trim: true });
        frame.render_widget(help, rows[2]);
        if self.help_open {
            let popup = ratatui::layout::Rect::new(
                area.width / 5,
                area.height / 4,
                area.width * 3 / 5,
                area.height / 2,
            );
            frame.render_widget(ratatui::widgets::Clear, popup);
            let help = format!(
                "{}\n{}",
                self.i18n.t("tui.help"),
                self.i18n.t("tui.preview.safety")
            );
            frame.render_widget(
                Paragraph::new(help)
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(self.i18n.t("tui.help.title")),
                    )
                    .wrap(Wrap { trim: true }),
                popup,
            );
        }
    }

    fn render_categories(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let mut items = vec![ListItem::new(Line::from(Span::styled(
            format!(" {}", self.i18n.t("tui.group.setup")),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )))];
        for (view, key) in [
            "tui.core.docker",
            "tui.core.hardening",
            "tui.core.proxy",
            "tui.core.ssl",
            "tui.core.backup",
        ]
        .iter()
        .enumerate()
        {
            let index = self.catalog.categories.len()
                + match view {
                    0 => 1,
                    1 => 0,
                    other => other,
                };
            items.push(self.navigation_item(index, self.i18n.t(key)));
        }
        items.push(ListItem::new(Line::from(Span::styled(
            format!(" {}", self.i18n.t("tui.group.apps")),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ))));
        for (index, category) in self.catalog.categories.iter().enumerate() {
            items.push(self.navigation_item(index, self.i18n.category_name(&category.id)));
        }
        let border_style = if self.focus == Focus::Navigation {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let list = List::new(items).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(border_style)
                .title(self.i18n.t("tui.categories")),
        );
        frame.render_widget(list, area);
    }

    fn navigation_item(&self, index: usize, label: &str) -> ListItem<'static> {
        let style = if index == self.category_index && self.focus == Focus::Navigation {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        ListItem::new(Line::from(Span::styled(format!("  {label}"), style)))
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
                let label = format!(
                    " {} · {} MiB · {}{optional}",
                    app.name,
                    app.ram_mib,
                    memory_badge(
                        self.memory_mib.map(|(total, _)| total),
                        app.ram_mib,
                        self.i18n.lang()
                    )
                );
                let style = if index == self.app_index && self.focus == Focus::Apps {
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
        let border_style = if self.focus == Focus::Apps {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let list = List::new(items).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(border_style)
                .title(title),
        );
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
            if self.workflow == Workflow::Confirm {
                lines.push(Line::from(self.i18n.t("tui.confirm_actions")));
            }
            if view == 2 || view == 3 {
                lines.push(Line::from(self.i18n.t("proxy.profile.media_toggle")));
                if self.media_streaming_profile {
                    lines.push(Line::from(self.i18n.t("proxy.profile.media")));
                }
            }
            if view == 2 {
                let engine = ["proxy.caddy", "proxy.nginx", "proxy.ols"][self.app_index % 3];
                lines.push(Line::from(format!(
                    "{}: {}",
                    self.i18n.t("tui.core.selection"),
                    self.i18n.t(engine)
                )));
            } else if view == 3 {
                lines.push(Line::from(self.i18n.t("proxy.tls.prompt")));
                if self.app_index == 1 {
                    lines.push(Line::from(format!(
                        "{}: {}",
                        self.i18n.t("proxy.tls.cert_path"),
                        self.cf_cert_path
                    )));
                    lines.push(Line::from(format!(
                        "{}: {}",
                        self.i18n.t("proxy.tls.key_path"),
                        self.cf_key_path
                    )));
                    if let Some(field) = self.cf_path_input {
                        lines.push(Line::from(self.i18n.t(match field {
                            CfPathField::Certificate => "proxy.tls.enter_cert_path",
                            CfPathField::PrivateKey => "proxy.tls.enter_key_path",
                        })));
                    }
                }
                if self.app_index == 3 {
                    lines.push(Line::from(format!(
                        "{}: {}",
                        self.i18n.t("tui.core.selection"),
                        self.i18n.t("proxy.tls.cloudflare-tunnel")
                    )));
                } else {
                    let ssl = match self.app_index % 3 {
                        1 => "ssl.cloudflare-origin",
                        2 => "ssl.http-only",
                        _ => "ssl.acme",
                    };
                    lines.push(Line::from(format!(
                        "{}: {}",
                        self.i18n.t("tui.core.selection"),
                        self.i18n.t(ssl)
                    )));
                }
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
            if let Some(result) = &self.result {
                lines.push(Line::from(result.clone()));
            }
            let paragraph = Paragraph::new(lines).block(block).wrap(Wrap { trim: true });
            frame.render_widget(paragraph, area);
            return;
        };

        let mut lines: Vec<Line> = Vec::new();
        let memory_badge = memory_badge(
            self.memory_mib.map(|(total, _)| total),
            app.ram_mib,
            self.i18n.lang(),
        );
        lines.push(Line::from(Span::styled(
            format!("{} ({}) · {memory_badge}", app.name, app.id),
            Style::default().add_modifier(Modifier::BOLD),
        )));
        if self.workflow == Workflow::Confirm {
            if let Some(warning) = &self.fit_warning {
                lines.push(Line::from(Span::styled(
                    warning.clone(),
                    Style::default().fg(Color::Yellow),
                )));
                lines.push(Line::from(self.i18n.t("preflight.continue_back")));
            } else if !self.uninstall_selected {
                lines.push(Line::from(Span::styled(
                    self.i18n.t("preflight.recommended"),
                    Style::default().fg(Color::Green),
                )));
                lines.push(Line::from(self.i18n.t("tui.confirm_actions")));
            }
        }
        lines.push(Line::from(format!(
            "{}: {} MiB · {}",
            self.i18n.t("tui.ram"),
            app.ram_mib,
            memory_badge
        )));
        lines.push(Line::from(format!(
            "{}: {}",
            self.i18n.t("deploy.mode"),
            self.i18n.t("deploy.docker_only")
        )));
        let installed = StateFile::load(&self.state_path)
            .map(|state| state.is_installed(&app.id))
            .unwrap_or(false);
        lines.push(Line::from(format!(
            "{}: {}",
            self.i18n.t("tui.status"),
            self.i18n.t(if installed {
                "cli.installed"
            } else {
                "cli.not_installed"
            })
        )));
        lines.push(Line::from(self.i18n.t("tui.preview.safety")));
        lines.push(Line::from(self.i18n.t("tui.guide.step1")));
        lines.push(Line::from(self.i18n.t("tui.guide.step2")));
        lines.push(Line::from(self.i18n.t("tui.guide.step3")));
        lines.push(Line::from(format!(
            "{}: {}",
            self.i18n.t("tui.dependencies"),
            if app.dependencies.is_empty() {
                self.i18n.t("tui.none").to_string()
            } else {
                app.dependencies.join(", ")
            }
        )));
        if !app.ports.is_empty() {
            lines.push(Line::from(format!(
                "{}: {}",
                self.i18n.t("tui.ports"),
                app.ports
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        if app.id == "jellyfin" {
            lines.push(Line::from(Span::styled(
                self.i18n.t("jellyfin.direct_play_warning"),
                Style::default().fg(Color::Yellow),
            )));
        } else if let Some(note) = app
            .ram_note
            .as_ref()
            .filter(|_| !matches!(app.id.as_str(), "n8n" | "halo" | "immich" | "adguard-home"))
        {
            lines.push(Line::from(Span::styled(
                note.clone(),
                Style::default().fg(Color::Yellow),
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(app.description.clone()));
        let preset_hint = match app.id.as_str() {
            "vaultwarden" => Some("preset.vaultwarden_hint"),
            "adguard-home" => Some("preset.adguard_home_warning"),
            "n8n" => Some("preset.n8n_warning"),
            "halo" => Some("preset.halo_warning"),
            "immich" => Some("preset.immich_warning"),
            "uptime-kuma" => Some("preset.uptime_kuma_hint"),
            "ghost" => Some("preset.ghost_hint"),
            "umami" => Some("preset.umami_hint"),
            _ => None,
        };
        if let Some(key) = preset_hint {
            lines.push(Line::from(Span::styled(
                self.i18n.t(key),
                Style::default().fg(Color::Yellow),
            )));
            lines.push(Line::from(self.i18n.t("preset.loopback_warning")));
            if app.id == "immich" {
                lines.push(Line::from(Span::styled(
                    self.i18n.t("preset.large_upload_hint"),
                    Style::default().fg(Color::Yellow),
                )));
            }
        }
        if !app.deployment_options.is_empty() {
            lines.push(Line::from(format!(
                "{}: {}",
                self.i18n.t("cli.deployment_options"),
                app.deployment_options.join(" · ")
            )));
        }
        if app.id == "immich" {
            lines.push(Line::from(self.i18n.t("preset.machine_learning_toggle")));
            lines.push(Line::from(self.i18n.t(if self.enable_machine_learning {
                "preset.machine_learning_enabled"
            } else {
                "preset.machine_learning_disabled"
            })));
        }
        if app.id == "wordpress" {
            lines.push(Line::from(
                "Press m to toggle optional multisite (default off).",
            ));
            if self.multisite_enabled {
                lines.push(Line::from(Span::styled(
                    self.i18n.t("wp.multisite_hint"),
                    Style::default().fg(Color::Yellow),
                )));
            }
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

        if let Some(result) = &self.result {
            lines.push(Line::from(""));
            let blocked = result.starts_with(self.i18n.t("preflight.blocked"));
            lines.push(Line::from(Span::styled(
                result.clone(),
                Style::default().fg(if blocked { Color::Red } else { Color::Reset }),
            )));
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

fn prepend_docker_steps(plan: &mut tuxup_core::Plan, mut docker: tuxup_core::Plan, label: &str) {
    for step in &mut docker.steps {
        step.description = format!("{label}: {}", step.description);
    }
    docker.steps.append(&mut plan.steps);
    plan.steps = docker.steps;
}

fn memory_values() -> Option<(u64, u64)> {
    let contents = std::fs::read_to_string("/proc/meminfo").ok()?;
    let value = |name: &str| -> Option<u64> {
        contents.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key == name)
                .then(|| value.split_whitespace().next()?.parse::<u64>().ok())
                .flatten()
                .map(|kib| kib / 1024)
        })
    };
    Some((value("MemTotal")?, value("MemAvailable")?))
}

fn memory_badge_for(total: Option<u64>, recommended_mib: u32, lang: Lang) -> &'static str {
    match (total, lang) {
        (Some(total), _) if total < 2048 && recommended_mib >= 1024 => {
            I18n::new(lang).t("tui.ram.heavy")
        }
        (Some(total), _) if total < u64::from(recommended_mib).saturating_mul(2) => {
            I18n::new(lang).t("tui.ram.tight")
        }
        (Some(_), _) => I18n::new(lang).t("tui.ram.light"),
        (None, _) => I18n::new(lang).t("tui.ram.unknown"),
    }
}

fn memory_badge(total: Option<u64>, recommended_mib: u32, lang: Lang) -> &'static str {
    memory_badge_for(total, recommended_mib, lang)
}

fn docker_ready() -> bool {
    [vec!["info"], vec!["compose", "version"]]
        .iter()
        .all(|args| {
            std::process::Command::new("docker")
                .args(args)
                .output()
                .is_ok_and(|out| out.status.success())
        })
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
pub fn run(
    catalog: &Catalog,
    lang: Lang,
    advanced: bool,
    show_language_screen: bool,
) -> Result<(), String> {
    if advanced {
        return run_advanced(catalog, lang);
    }
    wizard::run(catalog, lang, show_language_screen)
}

fn run_advanced(catalog: &Catalog, lang: Lang) -> Result<(), String> {
    if !std::io::stdin().is_terminal() || !stdout().is_terminal() {
        return Err("Interactive TUI requires a terminal. Use `tuxup list`, `tuxup plan <app>`, or `--dry-run` for non-interactive checks.".to_string());
    }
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
        render_at(app, 120, 40)
    }

    fn render_at(app: &TuiApp<'_>, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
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
        assert_eq!(app.i18n.lang(), Lang::Ja);
        assert_eq!(visible_apps(&catalog, Lang::Ja).len(), count);
        assert!(render(&app).contains("ja"));
        app.handle_key(KeyCode::Char('l'));
        assert_eq!(app.i18n.lang(), Lang::Zh);
        assert_eq!(visible_apps(&catalog, Lang::Zh).len(), count);
        assert!(compact(&render(&app)).contains(I18n::new(Lang::Zh).t("tui.core.hardening")));
        app.handle_key(KeyCode::Char('l'));
        assert_eq!(app.i18n.lang(), Lang::En);
        assert_eq!(visible_apps(&catalog, Lang::En).len(), count);
    }

    #[test]
    fn focus_switch_and_vertical_navigation_are_independent() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        app.handle_key(KeyCode::Tab);
        assert_eq!(app.focus, Focus::Apps);
        app.handle_key(KeyCode::Down);
        assert_eq!(app.app_index, 1);
        assert_eq!(app.category_index, 0);
        app.handle_key(KeyCode::Left);
        assert_eq!(app.focus, Focus::Navigation);
        app.handle_key(KeyCode::Down);
        assert_eq!(app.category_index, 1);
        assert_eq!(app.app_index, 0);
    }

    #[test]
    fn beginner_tui_renders_groups_guide_and_untruncated_media_category_at_110_columns() {
        let catalog = tuxup_catalog::builtin();
        let app = TuiApp::new(&catalog, Lang::En);
        let backend = TestBackend::new(110, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let screen = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(screen.contains("Server Setup"));
        assert!(screen.contains("Apps (22)"));
        assert!(screen.contains("Self-Hosting"));
        assert!(screen.contains("Safe preview:"));
        assert!(screen.contains("1. Check Docker"));
    }

    #[test]
    fn warning_preflight_back_returns_without_applying() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En).with_test_executor(MockExecutor::new());
        select_app(&mut app, "n8n");
        app.test_host.ram_mib = 256;
        app.test_host.swap_mib = 0;
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.workflow, Workflow::Confirm);
        assert!(
            app.fit_warning.as_deref().unwrap().contains("OOM")
                || app
                    .fit_warning
                    .as_deref()
                    .unwrap()
                    .contains("out-of-memory")
        );
        assert!(render(&app).contains("Continue: y"));
        app.handle_key(KeyCode::Char('n'));
        assert_eq!(app.workflow, Workflow::Browse);
        assert!(app.cached_preview.is_none());
        assert!(app.result.is_none());
    }

    #[test]
    fn warning_preflight_continue_applies_after_explicit_choice() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En).with_test_executor(MockExecutor::new());
        select_app(&mut app, "n8n");
        app.test_host.ram_mib = 256;
        app.test_host.swap_mib = 0;
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.workflow, Workflow::Confirm);
        app.handle_key(KeyCode::Char('y'));
        assert_eq!(app.workflow, Workflow::Result);
        assert!(app
            .result
            .as_deref()
            .is_some_and(|result| result.starts_with("Apply:")));
    }

    #[test]
    fn blocked_preflight_never_builds_an_apply_confirmation() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En).with_test_executor(MockExecutor::new());
        select_app(&mut app, "n8n");
        app.test_host.supported_os = false;
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.workflow, Workflow::Result);
        assert!(app.cached_preview.is_none());
        assert!(app.result.as_deref().unwrap().contains("Blocked"));
        app.handle_key(KeyCode::Char('y'));
        assert!(!app.result.as_deref().unwrap().starts_with("Apply:"));
    }

    #[test]
    fn docker_missing_is_frontloaded_in_the_single_tui_confirmation() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En).with_test_executor(MockExecutor::new());
        select_app(&mut app, "tailscale");
        app.docker_ready = false;
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.workflow, Workflow::Confirm);
        let preview = app.cached_preview.as_ref().unwrap();
        assert_eq!(preview.steps.first().unwrap().id, "docker-install-engine");
        assert!(preview
            .steps
            .first()
            .unwrap()
            .description
            .contains("Docker will be installed and started"));
        assert!(
            preview
                .steps
                .iter()
                .position(|step| step.id == "compose-up-tailscale")
                .unwrap()
                > 0
        );
    }

    #[test]
    fn confirmation_remains_visible_at_80_by_24() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.workflow, Workflow::Confirm);
        assert!(render_at(&app, 80, 24).contains("Confirm:"));
    }

    #[test]
    fn focus_changes_navigation_and_app_border_styles() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let border_colors = |terminal: &Terminal<TestBackend>| {
            (0..120)
                .filter_map(|x| {
                    let cell = &terminal.backend().buffer()[(x, 4)];
                    (cell.symbol() == "┌").then_some(cell.style().fg)
                })
                .take(2)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            border_colors(&terminal),
            vec![Some(Color::Cyan), Some(Color::DarkGray)]
        );
        app.focus = Focus::Apps;
        terminal.draw(|frame| app.render(frame)).unwrap();
        assert_eq!(
            border_colors(&terminal),
            vec![Some(Color::DarkGray), Some(Color::Cyan)]
        );
    }

    #[test]
    fn low_memory_badges_cover_1g_and_4g_hosts() {
        assert_eq!(
            memory_badge_for(Some(1024), 1024, Lang::En),
            "Heavy · Needs 1024 MiB+"
        );
        assert_eq!(memory_badge_for(Some(4096), 1024, Lang::En), "Fits · Light");
        assert_eq!(memory_badge_for(None, 256, Lang::En), "RAM unknown");
    }

    #[test]
    fn slash_search_is_global_from_every_setup_view_enter_keeps_filter_and_esc_clears() {
        let catalog = tuxup_catalog::builtin();
        for view in 0..CORE_VIEWS.len() {
            let mut app = TuiApp::new(&catalog, Lang::En);
            app.category_index = catalog.categories.len() + view;
            app.handle_key(KeyCode::Char('/'));
            for character in "navidrome".chars() {
                app.handle_key(KeyCode::Char(character));
            }
            let filtered = app.current_apps();
            assert_eq!(
                filtered
                    .iter()
                    .map(|item| item.id.as_str())
                    .collect::<Vec<_>>(),
                vec!["navidrome"],
                "view {view}"
            );
            assert!(render(&app).contains("Navidrome"), "view {view}");
            app.handle_key(KeyCode::Enter);
            assert!(
                app.search.is_some(),
                "Enter cleared search in setup view {view}"
            );
            assert_eq!(
                app.current_apps()
                    .iter()
                    .map(|item| item.id.as_str())
                    .collect::<Vec<_>>(),
                vec!["navidrome"]
            );
            assert_eq!(app.focus, Focus::Apps);
            app.handle_key(KeyCode::Down);
            assert_eq!(
                app.current_app().map(|item| item.id.as_str()),
                Some("navidrome")
            );
            app.handle_key(KeyCode::Esc);
            assert!(app.search.is_none());
        }
        let mut app = TuiApp::new(&catalog, Lang::En);
        app.handle_key(KeyCode::Char('?'));
        assert!(app.help_open);
        assert!(render(&app).contains("Safe preview"));
        app.handle_key(KeyCode::Esc);
        assert!(!app.help_open);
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
        assert!(screen.contains("Cloudflare"));
        app.focus = Focus::Apps;
        app.app_index = 2;
        app.handle_key(KeyCode::Down);
        assert_eq!(
            app.app_index, 3,
            "Down reaches the Cloudflare Tunnel option"
        );
        app.app_index = 0;
        app.handle_key(KeyCode::Up);
        assert_eq!(app.app_index, 3, "Up wraps to the Cloudflare Tunnel option");
        app.app_index = 3;
        assert!(render(&app).contains("Cloudflare Tunnel"));
        let tunnel_plan = app.selected_plan().unwrap();
        assert_eq!(tunnel_plan.app_id, "cloudflared");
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
        assert!(app.cached_preview.is_some());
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
    fn cf_origin_tls_choice_collects_certificate_and_key_paths() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        app.category_index = catalog.categories.len() + 3;
        app.handle_key(KeyCode::Char('2'));
        assert_eq!(app.app_index, 1);
        assert_eq!(app.cf_path_input, Some(CfPathField::Certificate));
        for ch in "/tmp/cert.pem".chars() {
            app.handle_key(KeyCode::Char(ch));
        }
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.cf_path_input, Some(CfPathField::PrivateKey));
        for ch in "/tmp/key.pem".chars() {
            app.handle_key(KeyCode::Char(ch));
        }
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.cf_cert_path, "/tmp/cert.pem");
        assert_eq!(app.cf_key_path, "/tmp/key.pem");
        assert_eq!(app.cf_path_input, None);
        app.handle_key(KeyCode::Char('3'));
        assert_eq!(app.app_index, 2);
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
            KeyCode::Char('m'),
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
    fn wordpress_multisite_toggle_is_explicit_and_updates_preview() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        select_app(&mut app, "wordpress");
        let default_plan = app.selected_plan().unwrap();
        assert!(!default_plan.steps.iter().any(|step| match &step.action {
            tuxup_core::Action::WriteFile { contents, .. } =>
                contents.contains("WP_ALLOW_MULTISITE"),
            _ => false,
        }));
        app.handle_key(KeyCode::Char('m'));
        assert!(app.multisite_enabled);
        let enabled_plan = app.selected_plan().unwrap();
        assert!(enabled_plan.steps.iter().any(|step| match &step.action {
            tuxup_core::Action::WriteFile { contents, .. } =>
                contents.contains("WP_ALLOW_MULTISITE"),
            _ => false,
        }));
        assert!(render(&app).contains("maintenance effort"));
    }

    #[test]
    fn immich_machine_learning_toggle_updates_dry_run_plan() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        select_app(&mut app, "immich");
        let disabled = app.selected_plan().unwrap();
        let disabled_text = disabled
            .steps
            .iter()
            .find_map(|step| match &step.action {
                tuxup_core::Action::WriteFile { contents, .. }
                    if contents.contains("immich-machine-learning") =>
                {
                    Some(contents)
                }
                _ => None,
            })
            .unwrap();
        assert!(disabled_text.contains("profiles: [machine-learning]"));
        app.handle_key(KeyCode::Char('e'));
        let enabled = app.selected_plan().unwrap();
        let enabled_text = enabled
            .steps
            .iter()
            .find_map(|step| match &step.action {
                tuxup_core::Action::WriteFile { contents, .. }
                    if contents.contains("immich-machine-learning") =>
                {
                    Some(contents)
                }
                _ => None,
            })
            .unwrap();
        assert!(!enabled_text.contains("profiles: [machine-learning]"));
        assert!(enabled_text.contains("image: ghcr.io/immich-app/immich-machine-learning:release"));
        assert!(render(&app).contains("Machine learning: enabled"));
    }

    #[test]
    fn media_streaming_profile_toggles_in_proxy_wizard() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        app.category_index = catalog.categories.len() + 2;
        app.app_index = 1;
        let standard = app.selected_plan().unwrap();
        assert!(!standard.steps.iter().any(|step| match &step.action {
            tuxup_core::Action::WriteFile { contents, .. } =>
                contents.contains("proxy_buffering off"),
            _ => false,
        }));
        app.handle_key(KeyCode::Char('m'));
        let media = app.selected_plan().unwrap();
        assert!(media.steps.iter().any(|step| match &step.action {
            tuxup_core::Action::WriteFile { contents, .. } =>
                contents.contains("proxy_buffering off"),
            _ => false,
        }));
        assert_eq!(
            app.i18n.t("proxy.profile.media_toggle"),
            "Press m to toggle the media streaming profile."
        );
    }

    #[test]
    fn jellyfin_preview_shows_direct_play_memory_warning() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En);
        select_app(&mut app, "jellyfin");
        let plan = app.selected_plan().unwrap();
        assert!(plan
            .steps
            .iter()
            .any(|step| step.id == "jellyfin-direct-play-system-config"));
        let text = render(&app);
        assert!(text.contains("Direct play usually needs"));
        assert!(app
            .i18n
            .t("jellyfin.direct_play_warning")
            .contains("512 MiB container cap"));
    }

    #[test]
    fn switching_from_app_uninstall_to_infrastructure_resets_uninstall_mode() {
        let catalog = tuxup_catalog::builtin();
        let mut app = TuiApp::new(&catalog, Lang::En).with_test_executor(MockExecutor::new());
        select_app(&mut app, "wordpress");
        app.handle_key(KeyCode::Char('u'));
        assert!(app.uninstall_selected);
        assert!(render(&app).contains("wordpress"));
        app.handle_key(KeyCode::Left);
        while app.category_index < catalog.categories.len() {
            app.handle_key(KeyCode::Down);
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
        assert!(halo.ram_note.is_some(), "Halo RAM note");
        assert!(app
            .i18n
            .t("preset.halo_warning")
            .starts_with("Halo requires 4 GiB RAM"));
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
