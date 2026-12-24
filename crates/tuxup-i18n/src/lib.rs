#![forbid(unsafe_code)]
//! Pure UI localization for tuxup.
//!
//! Localization only maps labels and messages. It never filters, reorders or
//! hides catalog entries: every language exposes the exact same set of apps.

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tuxup_catalog::{App, Catalog};

#[derive(Debug, Error)]
pub enum LangError {
    #[error("unsupported language `{0}` (expected `en` or `zh`)")]
    Unsupported(String),
}

/// Supported UI languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    En,
    Zh,
}

impl Lang {
    pub fn parse(value: &str) -> Result<Self, LangError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "en" => Ok(Lang::En),
            "zh" => Ok(Lang::Zh),
            other => Err(LangError::Unsupported(other.to_string())),
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Zh => "zh",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Lang::En => Lang::Zh,
            Lang::Zh => Lang::En,
        }
    }
}

/// Localizer bound to a single language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct I18n {
    lang: Lang,
}

impl Default for I18n {
    fn default() -> Self {
        Self::new(Lang::En)
    }
}

impl I18n {
    pub fn new(lang: Lang) -> Self {
        Self { lang }
    }

    pub fn lang(&self) -> Lang {
        self.lang
    }

    pub fn set_lang(&mut self, lang: Lang) {
        self.lang = lang;
    }

    pub fn toggle(&mut self) -> Lang {
        self.lang = self.lang.toggle();
        self.lang
    }

    /// Translate a UI label or message key.
    pub fn t(&self, key: &str) -> &'static str {
        lookup(self.lang, key)
    }

    /// Localized display name for a catalog category id.
    pub fn category_name(&self, category_id: &str) -> &'static str {
        lookup(self.lang, &format!("category.{category_id}"))
    }
}

/// Localized category name without constructing an [`I18n`].
pub fn category_name(lang: Lang, category_id: &str) -> &'static str {
    lookup(lang, &format!("category.{category_id}"))
}

/// Return every catalog application visible in the given language.
///
/// Hard invariant: language is ignored for visibility so `en` and `zh` expose
/// the exact same set of apps, in the same order.
pub fn visible_apps(catalog: &Catalog, _lang: Lang) -> Vec<&App> {
    catalog.apps.iter().collect()
}

fn lookup(lang: Lang, key: &str) -> &'static str {
    use Lang::{En, Zh};
    match (lang, key) {
        (En, "app.title") => "tuxup",
        (Zh, "app.title") => "tuxup",

        (En, "tui.doctor.entry") => "Check this server (Doctor)",
        (Zh, "tui.doctor.entry") => "主机自检 (Doctor)",
        (En, "tui.doctor.back") => "Back to home",
        (Zh, "tui.doctor.back") => "返回首页",
        (En, "doctor.overall") => "Doctor report",
        (Zh, "doctor.overall") => "自检报告",
        (En, "doctor.os.pass") => "Supported operating system",
        (Zh, "doctor.os.pass") => "操作系统受支持",
        (En, "doctor.os.fail") => "Unsupported or unreadable operating system",
        (Zh, "doctor.os.fail") => "操作系统不受支持或无法读取",
        (En, "doctor.os.hint") => "Use Debian 12, Ubuntu 22.04, or Ubuntu 24.04.",
        (Zh, "doctor.os.hint") => "请使用 Debian 12、Ubuntu 22.04 或 Ubuntu 24.04。",
        (En, "doctor.arch.pass") => "Supported CPU architecture",
        (Zh, "doctor.arch.pass") => "CPU 架构受支持",
        (En, "doctor.arch.warn") => "CPU architecture is not in the tested set",
        (Zh, "doctor.arch.warn") => "CPU 架构不在已测试范围内",
        (En, "doctor.arch.hint") => "Use x86_64 or aarch64 for the best-supported experience.",
        (Zh, "doctor.arch.hint") => "建议使用 x86_64 或 aarch64，以获得最佳支持。",
        (En, "doctor.memory.pass") => "Memory capacity is sufficient",
        (Zh, "doctor.memory.pass") => "内存容量充足",
        (En, "doctor.memory.warn") => "Memory capacity is below 1 GiB or unavailable",
        (Zh, "doctor.memory.warn") => "内存低于 1 GiB 或无法读取",
        (En, "doctor.memory.hint") => "A server with at least 1 GiB RAM is recommended.",
        (Zh, "doctor.memory.hint") => "建议服务器至少配备 1 GiB 内存。",
        (En, "doctor.disk.pass") => "Free disk space is sufficient",
        (Zh, "doctor.disk.pass") => "可用磁盘空间充足",
        (En, "doctor.disk.warn") => "Free disk space is below 5 GiB or unavailable",
        (Zh, "doctor.disk.warn") => "可用磁盘空间低于 5 GiB 或无法读取",
        (En, "doctor.disk.hint") => "Free disk space on / or /var before installing applications.",
        (Zh, "doctor.disk.hint") => "安装应用前，请确保 / 或 /var 有足够可用空间。",
        (En, "doctor.docker.pass") => "Docker, Compose, and daemon are ready",
        (Zh, "doctor.docker.pass") => "Docker、Compose 和守护进程已就绪",
        (En, "doctor.docker.warn") => "Docker or Compose is unavailable",
        (Zh, "doctor.docker.warn") => "Docker 或 Compose 不可用",
        (En, "doctor.docker.hint") => "Run tuxup docker install, then check that the daemon is running.",
        (Zh, "doctor.docker.hint") => "请运行 tuxup docker install，然后确认守护进程正在运行。",
        (En, "doctor.ssh_keys.pass") => "A non-empty authorized_keys file is available",
        (Zh, "doctor.ssh_keys.pass") => "authorized_keys 文件存在且非空",
        (En, "doctor.ssh_keys.warn") => "A non-empty authorized_keys file was not found",
        (Zh, "doctor.ssh_keys.warn") => "未找到非空的 authorized_keys 文件",
        (En, "doctor.ssh_keys.hint") => "Add a public key before running tuxup harden.",
        (Zh, "doctor.ssh_keys.hint") => "运行 tuxup harden 前，请先添加公钥。",
        (En, "doctor.state.pass") => "State file is readable and undamaged",
        (Zh, "doctor.state.pass") => "状态文件可读取且未损坏",
        (En, "doctor.state.fail") => "State file is missing, unreadable, or damaged",
        (Zh, "doctor.state.fail") => "状态文件缺失、无法读取或已损坏",
        (En, "doctor.state.hint") => "Inspect or restore the tuxup state file before continuing.",
        (Zh, "doctor.state.hint") => "继续前请检查或恢复 tuxup 状态文件。",
        (En, "doctor.remediation.label") => "Next step",
        (Zh, "doctor.remediation.label") => "建议步骤",
        (En, "doctor.os.remediation") => "Review supported operating systems before migrating; run tuxup doctor again after the host change.",
        (Zh, "doctor.os.remediation") => "迁移前请查看受支持的操作系统；更换主机后再次运行 tuxup doctor。",
        (En, "doctor.arch.remediation") => "Use x86_64 or aarch64 for the tested release binaries.",
        (Zh, "doctor.arch.remediation") => "测试过的发布程序支持 x86_64 或 aarch64。",
        (En, "doctor.memory.remediation") => "Review host memory usage and capacity before installing applications.",
        (Zh, "doctor.memory.remediation") => "安装应用前请检查主机内存使用情况和容量。",
        (En, "doctor.disk.remediation") => "Review free space on / or /var before installing applications.",
        (Zh, "doctor.disk.remediation") => "安装应用前请检查 / 或 /var 的可用空间。",
        (En, "doctor.docker.remediation") => "Review `tuxup docker install --dry-run`; install Docker only after reviewing the plan.",
        (Zh, "doctor.docker.remediation") => "请先查看 `tuxup docker install --dry-run`；确认计划后再安装 Docker。",
        (En, "doctor.ssh_keys.remediation") => "Review SSH access and add a trusted public key before running `tuxup harden`.",
        (Zh, "doctor.ssh_keys.remediation") => "运行 `tuxup harden` 前，请检查 SSH 访问并添加可信公钥。",
        (En, "doctor.state.remediation") => "Inspect the tuxup state file and restore a known-good copy before retrying.",
        (Zh, "doctor.state.remediation") => "重试前请检查 tuxup 状态文件，并恢复已知正常的副本。",
        (En, "doctor.status.pass") => "PASS",
        (Zh, "doctor.status.pass") => "通过",
        (En, "doctor.status.warn") => "WARN",
        (Zh, "doctor.status.warn") => "警告",
        (En, "doctor.status.fail") => "FAIL",
        (Zh, "doctor.status.fail") => "失败",

        (En, "lang.label") => "Language",
        (Zh, "lang.label") => "语言",
        (En, "lang.en") => "English",
        (Zh, "lang.en") => "English",
        (En, "lang.zh") => "中文",
        (Zh, "lang.zh") => "中文",

        (En, "category.networking-access") => "Networking & Access",
        (Zh, "category.networking-access") => "网络与访问",
        (En, "category.web-sites") => "Web & Sites",
        (Zh, "category.web-sites") => "网站与服务",
        (En, "category.ops-automation") => "Ops & Automation",
        (Zh, "category.ops-automation") => "运维与自动化",
        (En, "category.media-cloud") => "Media & Personal Cloud",
        (Zh, "category.media-cloud") => "媒体与个人云",
        (En, "category.ops-security") => "Ops & Security",
        (Zh, "category.ops-security") => "运维与安全",
        (En, "category.automation") => "Automation",
        (Zh, "category.automation") => "自动化",
        (En, "category.web-publishing") => "Web & Publishing",
        (Zh, "category.web-publishing") => "网站与发布",

        (En, "self_update.updated") => "Update installed.",
        (Zh, "self_update.updated") => "升级完成。",
        (En, "self_update.current") => "Already up to date; no changes.",
        (Zh, "self_update.current") => "已是最新版本，无需更改。",
        (En, "self_update.available") => "Upgrade available",
        (Zh, "self_update.available") => "有可用升级",
        (En, "self_update.download") => "Download",
        (Zh, "self_update.download") => "下载",
        (En, "self_update.verify") => "SHA256SUMS verification is required",
        (Zh, "self_update.verify") => "必须通过 SHA256SUMS 校验",
        (En, "self_update.replace") => "Replace executable atomically",
        (Zh, "self_update.replace") => "原子替换可执行文件",
        (En, "self_update.confirm") => "Install this verified update? [y/N]",
        (Zh, "self_update.confirm") => "是否安装此已验证升级？[y/N]",
        (En, "cli.list_header") => "Available applications",
        (Zh, "cli.list_header") => "可用应用",
        (En, "cli.plan_header") => "Change preview",
        (Zh, "cli.plan_header") => "变更预览",
        (En, "cli.apply_header") => "Apply result",
        (Zh, "cli.apply_header") => "应用结果",
        (En, "cli.status_header") => "System status",
        (Zh, "cli.status_header") => "系统状态",
        (En, "cli.rollback_header") => "Rollback result",
        (Zh, "cli.rollback_header") => "回滚结果",
        (En, "cli.dry_run") => "dry run",
        (Zh, "cli.dry_run") => "演练模式",
        (En, "cli.confirm") => "Apply this plan? [y/N]",
        (Zh, "cli.confirm") => "是否应用此计划？[y/N]",
        (En, "cli.cancelled") => "Cancelled.",
        (Zh, "cli.cancelled") => "已取消。",
        (En, "cli.sudo") => "sudo",
        (Zh, "cli.sudo") => "提权",
        (En, "cli.satisfied") => "already satisfied",
        (Zh, "cli.satisfied") => "已满足",
        (En, "cli.pending") => "pending",
        (Zh, "cli.pending") => "待执行",
        (En, "cli.no_steps") => "No steps.",
        (Zh, "cli.no_steps") => "没有步骤。",
        (En, "cli.installed") => "installed",
        (Zh, "cli.installed") => "已安装",
        (En, "cli.not_installed") => "not installed",
        (Zh, "cli.not_installed") => "未安装",
        (En, "cli.supported_os") => "Supported OS",
        (Zh, "cli.supported_os") => "支持的系统",
        (En, "cli.optional") => "optional",
        (Zh, "cli.optional") => "可选",
        (En, "cli.ram") => "Recommended RAM",
        (Zh, "cli.ram") => "建议内存",
        (En, "cli.guide_url") => "Guide",
        (Zh, "cli.guide_url") => "指南链接",
        (En, "cli.category") => "Category",
        (Zh, "cli.category") => "分类",
        (En, "cli.ram_note") => "RAM note",
        (Zh, "cli.ram_note") => "内存提示",
        (En, "cli.deployment_options") => "Deployment options",
        (Zh, "cli.deployment_options") => "部署选项",
        (En, "cli.proxy_engine") => "Primary proxy",
        (Zh, "cli.proxy_engine") => "主代理",
        (En, "proxy.caddy") => "Caddy (automatic HTTPS)",
        (Zh, "proxy.caddy") => "Caddy（自动 HTTPS）",
        (En, "proxy.nginx") => "Nginx",
        (Zh, "proxy.nginx") => "Nginx",
        (En, "proxy.ols") => "OpenLiteSpeed",
        (Zh, "proxy.ols") => "OpenLiteSpeed",
        (En, "ssl.acme") => "Let's Encrypt (ACME)",
        (Zh, "ssl.acme") => "Let's Encrypt（ACME）",
        (En, "ssl.cloudflare-origin") => "Cloudflare 15-Year Origin SSL",
        (Zh, "ssl.cloudflare-origin") => "Cloudflare 15 年源站 SSL",
        (En, "notice.direct-play") => {
            "Direct Play recommended; avoid default software transcoding."
        }
        (Zh, "notice.direct-play") => "建议使用直通播放；默认不启用软件转码。",
        (En, "notice.ram-4g") => "Recommended RAM: 4096 MiB (4 GiB) or more.",
        (Zh, "notice.ram-4g") => "建议内存：至少 4096 MiB（4 GiB）。",

        (En, "tui.title") => "tuxup · Applications",
        (Zh, "tui.title") => "tuxup · 应用目录",
        (En, "tui.categories") => "Categories",
        (Zh, "tui.categories") => "分类",
        (En, "tui.apps") => "Applications",
        (Zh, "tui.apps") => "应用",
        (En, "tui.preview") => "Change preview",
        (Zh, "tui.preview") => "变更预览",
        (En, "tui.preview_placeholder") => "Select an app and press Enter to preview changes.",
        (Zh, "tui.preview_placeholder") => "选择应用并按 Enter 查看变更预览。",
        (En, "tui.help") => {
            "Tab / ← / → focus · ↑ / ↓ or j / k move · / search · ? help · l language · Enter preview · q quit"
        }
        (Zh, "tui.help") => "Tab / ← / → 切换焦点 · ↑ / ↓ 或 j / k 移动 · / 搜索 · ? 帮助 · l 语言 · Enter 预览 · q 退出",
        (En, "tui.help.title") => "tuxup help",
        (Zh, "tui.help.title") => "tuxup 帮助",
        (En, "tui.search.label") => "Search:",
        (Zh, "tui.search.label") => "搜索：",
        (En, "tui.search.hint") => "type to filter · Esc clears",
        (Zh, "tui.search.hint") => "输入以筛选 · Esc 清除",
        (En, "tui.group.setup") => "Server Setup",
        (Zh, "tui.group.setup") => "服务器设置",
        (En, "tui.group.apps") => "Apps (22)",
        (Zh, "tui.group.apps") => "应用 (22)",
        (En, "tui.preview.safety") => "Safe preview: nothing changes until you confirm.",
        (Zh, "tui.preview.safety") => "安全预览：确认前不会更改任何内容。",
        (En, "tui.guide.step1") => "1. Check Docker",
        (Zh, "tui.guide.step1") => "1. 检查 Docker",
        (En, "tui.guide.step2") => "2. Pick an app",
        (Zh, "tui.guide.step2") => "2. 选择应用",
        (En, "tui.guide.step3") => "3. Press Enter to preview, then confirm",
        (Zh, "tui.guide.step3") => "3. 按 Enter 预览，然后确认",
        (En, "tui.docker.ready") => "Docker: Ready",
        (Zh, "tui.docker.ready") => "Docker：就绪",
        (En, "tui.docker.missing") => "Docker: Not installed",
        (Zh, "tui.docker.missing") => "Docker：未安装",
        (En, "tui.ram.heavy") => "Heavy · Needs 1024 MiB+",
        (Zh, "tui.ram.heavy") => "较重 · 建议至少 1024 MiB",
        (En, "tui.ram.tight") => "Tight fit",
        (Zh, "tui.ram.tight") => "内存紧张",
        (En, "tui.ram.light") => "Fits · Light",
        (Zh, "tui.ram.light") => "适合 · 轻量",
        (En, "tui.ram.unknown") => "RAM unknown",
        (Zh, "tui.ram.unknown") => "内存未知",
        (En, "tui.status") => "Status",
        (Zh, "tui.status") => "状态",
        (En, "tui.settings.title") => "Settings",
        (Zh, "tui.settings.title") => "设置",
        (En, "tui.settings.language") => "Choose language",
        (Zh, "tui.settings.language") => "选择语言",
        (En, "tui.settings.check_updates") => "Check for updates",
        (Zh, "tui.settings.check_updates") => "检查更新",
        (En, "tui.update.checking") => "Checking for updates...",
        (Zh, "tui.update.checking") => "正在检查更新……",
        (En, "tui.update.current") => "Current version",
        (Zh, "tui.update.current") => "当前版本",
        (En, "tui.update.latest") => "Latest version",
        (Zh, "tui.update.latest") => "最新版本",
        (En, "tui.update.available") => "An update is available. Run",
        (Zh, "tui.update.available") => "有可用更新。运行",
        (En, "tui.update.current_status") => "Tuxup is up to date.",
        (Zh, "tui.update.current_status") => "Tuxup 已是最新版本。",
        (En, "tui.update.error") => "Update check failed",
        (Zh, "tui.update.error") => "检查更新失败",
        (En, "tui.update.back") => "Back to Settings",
        (Zh, "tui.update.back") => "返回设置",
        (En, "tui.dependencies") => "Requires",
        (Zh, "tui.dependencies") => "依赖",
        (En, "tui.none") => "None",
        (Zh, "tui.none") => "无",
        (En, "tui.ports") => "Ports",
        (Zh, "tui.ports") => "端口",
        (En, "tui.ram") => "Recommended RAM",
        (Zh, "tui.ram") => "建议内存",
        (En, "tui.unavailable") => "Unavailable",
        (Zh, "tui.unavailable") => "不可用",
        (En, "tui.core.hardening") => "Hardening",
        (Zh, "tui.core.hardening") => "系统加固",
        (En, "tui.core.docker") => "Docker",
        (Zh, "tui.core.docker") => "Docker",
        (En, "tui.core.proxy") => "Web / Proxy",
        (Zh, "tui.core.proxy") => "网站 / 代理",
        (En, "tui.core.ssl") => "SSL",
        (Zh, "tui.core.ssl") => "SSL",
        (En, "tui.core.backup") => "Backup / Restore",
        (Zh, "tui.core.backup") => "备份 / 恢复",
        (En, "tui.core.hardening.detail") => "SSH · firewall · fail2ban · unattended upgrades",
        (Zh, "tui.core.hardening.detail") => "SSH · 防火墙 · fail2ban · 自动安全更新",
        (En, "tui.core.docker.detail") => "Docker Engine · Compose plugin · shared proxy network",
        (Zh, "tui.core.docker.detail") => "Docker 引擎 · Compose 插件 · 共享代理网络",
        (En, "tui.core.proxy.detail") => "Select Caddy, Nginx, or OpenLiteSpeed with j/k",
        (Zh, "tui.core.proxy.detail") => "使用 j/k 选择 Caddy、Nginx 或 OpenLiteSpeed",
        (En, "tui.core.ssl.detail") => "Select ACME or Cloudflare 15-Year Origin SSL with j/k",
        (Zh, "tui.core.ssl.detail") => "使用 j/k 选择 ACME 或 Cloudflare 15 年源站 SSL",
        (En, "tui.core.backup.detail") => "Select Backup or Restore with j/k",
        (Zh, "tui.core.backup.detail") => "使用 j/k 选择备份或恢复",
        (En, "tui.core.backup.action") => "Backup",
        (Zh, "tui.core.backup.action") => "备份",
        (En, "tui.core.restore.action") => "Restore",
        (Zh, "tui.core.restore.action") => "恢复",
        (En, "tui.core.selection") => "Selected",
        (Zh, "tui.core.selection") => "当前选择",
        (En, "tui.confirm_actions") => "Confirm: y=Apply · d=Dry-Run · r=Rollback · n=Cancel",
        (Zh, "tui.confirm_actions") => "确认：y=应用 · d=演练 · r=回滚 · n=取消",
        (En, "tui.cancelled") => "Cancelled; no changes made.",
        (Zh, "tui.cancelled") => "已取消；未作任何更改。",

        (En, "mcp.list_description") => "List all built-in catalog applications with metadata.",
        (Zh, "mcp.list_description") => "列出内置目录中的全部应用及元数据。",
        (En, "mcp.plan_description") => "Build a dry-run change preview for an application.",
        (Zh, "mcp.plan_description") => "为应用生成演练模式的变更预览。",
        (En, "mcp.status_description") => "Report supported OS and installed applications.",
        (Zh, "mcp.status_description") => "报告支持的系统与已安装应用。",

        (_, _) => "???",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuxup_catalog::builtin;

    #[test]
    fn default_language_is_english() {
        let i18n = I18n::default();
        assert_eq!(i18n.lang(), Lang::En);
        assert_eq!(i18n.t("cli.plan_header"), "Change preview");
    }

    #[test]
    fn self_update_prompts_are_localized_in_both_languages() {
        let en = I18n::new(Lang::En);
        let zh = I18n::new(Lang::Zh);
        for key in [
            "self_update.current",
            "self_update.available",
            "self_update.download",
            "self_update.verify",
            "self_update.replace",
            "self_update.confirm",
            "self_update.updated",
        ] {
            assert_ne!(en.t(key), "???");
            assert_ne!(zh.t(key), "???");
            assert_ne!(en.t(key), zh.t(key));
        }
    }

    #[test]
    fn parses_languages() {
        assert_eq!(Lang::parse("en").unwrap(), Lang::En);
        assert_eq!(Lang::parse("ZH").unwrap(), Lang::Zh);
        assert!(Lang::parse("fr").is_err());
    }

    #[test]
    fn toggle_switches_language() {
        let mut i18n = I18n::new(Lang::En);
        assert_eq!(i18n.toggle(), Lang::Zh);
        assert_eq!(i18n.toggle(), Lang::En);
    }

    #[test]
    fn category_names_are_localized() {
        let en = I18n::new(Lang::En);
        let zh = I18n::new(Lang::Zh);
        for category in tuxup_catalog::builtin().categories {
            let id = category.id;

            let en_name = en.category_name(&id);
            let zh_name = zh.category_name(&id);
            assert_ne!(en_name, "???");
            assert_ne!(zh_name, "???");
            assert!(!en_name.is_empty());
            assert!(!zh_name.is_empty());
            assert_ne!(en_name, zh_name);
        }
    }

    #[test]
    fn language_never_hides_apps() {
        let catalog = builtin();
        let en_ids: Vec<String> = visible_apps(&catalog, Lang::En)
            .into_iter()
            .map(|app| app.id.clone())
            .collect();
        let zh_ids: Vec<String> = visible_apps(&catalog, Lang::Zh)
            .into_iter()
            .map(|app| app.id.clone())
            .collect();
        assert_eq!(en_ids, zh_ids);
        assert_eq!(en_ids.len(), catalog.apps.len());
    }
}
