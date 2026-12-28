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
    #[error("unsupported language `{0}` (expected `en`, `ja`, or `zh`)")]
    Unsupported(String),
}

/// Supported UI languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    En,
    Ja,
    Zh,
}

impl Lang {
    pub fn parse(value: &str) -> Result<Self, LangError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "en" => Ok(Lang::En),
            "ja" => Ok(Lang::Ja),
            "zh" => Ok(Lang::Zh),
            other => Err(LangError::Unsupported(other.to_string())),
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Zh => "zh",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Lang::En => Lang::Ja,
            Lang::Ja => Lang::Zh,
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
/// Hard invariant: language is ignored for visibility so `en`, `ja`, and `zh` expose
/// the exact same set of apps, in the same order.
pub fn visible_apps(catalog: &Catalog, _lang: Lang) -> Vec<&App> {
    catalog.apps.iter().collect()
}

fn lookup(lang: Lang, key: &str) -> &'static str {
    use Lang::{En, Ja, Zh};
    match (lang, key) {
        (En, "app.title") => "tuxup",
        (Ja, "app.title") => "tuxup",
        (Zh, "app.title") => "tuxup",

        (En, "tui.doctor.entry") => "Check this server (Doctor)",
        (Ja, "tui.doctor.entry") => "このサーバーを診断",
        (Zh, "tui.doctor.entry") => "主机自检 (Doctor)",
        (En, "tui.doctor.back") => "Back to home",
        (Ja, "tui.doctor.back") => "ホームに戻る",
        (Zh, "tui.doctor.back") => "返回首页",
        (En, "doctor.overall") => "Doctor report",
        (Ja, "doctor.overall") => "診断レポート",
        (Zh, "doctor.overall") => "自检报告",
        (En, "doctor.os.pass") => "Supported operating system",
        (Ja, "doctor.os.pass") => "対応OS",
        (Zh, "doctor.os.pass") => "操作系统受支持",
        (En, "doctor.os.fail") => "Unsupported or unreadable operating system",
        (Ja, "doctor.os.fail") => "OSが未対応または読み取れません",
        (Zh, "doctor.os.fail") => "操作系统不受支持或无法读取",
        (En, "doctor.os.hint") => "Use Debian 12, Ubuntu 22.04, or Ubuntu 24.04.",
        (Ja, "doctor.os.hint") => "Debian 12、Ubuntu 22.04、または Ubuntu 24.04 を使用してください。",
        (Zh, "doctor.os.hint") => "请使用 Debian 12、Ubuntu 22.04 或 Ubuntu 24.04。",
        (En, "doctor.arch.pass") => "Supported CPU architecture",
        (Ja, "doctor.arch.pass") => "対応CPUアーキテクチャ",
        (Zh, "doctor.arch.pass") => "CPU 架构受支持",
        (En, "doctor.arch.warn") => "CPU architecture is not in the tested set",
        (Ja, "doctor.arch.warn") => "CPUアーキテクチャはテスト対象外です",
        (Zh, "doctor.arch.warn") => "CPU 架构不在已测试范围内",
        (En, "doctor.arch.hint") => "Use x86_64 or aarch64 for the best-supported experience.",
        (Ja, "doctor.arch.hint") => "最良のサポートには x86_64 または aarch64 を使用してください。",
        (Zh, "doctor.arch.hint") => "建议使用 x86_64 或 aarch64，以获得最佳支持。",
        (En, "doctor.memory.pass") => "Memory capacity is sufficient",
        (Ja, "doctor.memory.pass") => "メモリ容量は十分です",
        (Zh, "doctor.memory.pass") => "内存容量充足",
        (En, "doctor.memory.warn") => "Memory capacity is below 1 GiB or unavailable",
        (Ja, "doctor.memory.warn") => "メモリが1 GiB未満、または確認できません",
        (Zh, "doctor.memory.warn") => "内存低于 1 GiB 或无法读取",
        (En, "doctor.memory.hint") => "A server with at least 1 GiB RAM is recommended.",
        (Ja, "doctor.memory.hint") => "RAM 1 GiB以上のサーバーを推奨します。",
        (Zh, "doctor.memory.hint") => "建议服务器至少配备 1 GiB 内存。",
        (En, "doctor.disk.pass") => "Free disk space is sufficient",
        (Ja, "doctor.disk.pass") => "空きディスク容量は十分です",
        (Zh, "doctor.disk.pass") => "可用磁盘空间充足",
        (En, "doctor.disk.warn") => "Free disk space is below 5 GiB or unavailable",
        (Ja, "doctor.disk.warn") => "空き容量が5 GiB未満、または確認できません",
        (Zh, "doctor.disk.warn") => "可用磁盘空间低于 5 GiB 或无法读取",
        (En, "doctor.disk.hint") => "Free disk space on / or /var before installing applications.",
        (Ja, "doctor.disk.hint") => "アプリをインストールする前に / または /var の空き容量を確認してください。",
        (Zh, "doctor.disk.hint") => "安装应用前，请确保 / 或 /var 有足够可用空间。",
        (En, "doctor.docker.pass") => "Docker, Compose, and daemon are ready",
        (Ja, "doctor.docker.pass") => "Docker、Compose、デーモンを利用できます",
        (Zh, "doctor.docker.pass") => "Docker、Compose 和守护进程已就绪",
        (En, "doctor.docker.warn") => "Docker or Compose is unavailable",
        (Ja, "doctor.docker.warn") => "Docker または Compose を利用できません",
        (Zh, "doctor.docker.warn") => "Docker 或 Compose 不可用",
        (En, "doctor.docker.hint") => "Run tuxup docker install, then check that the daemon is running.",
        (Ja, "doctor.docker.hint") => "tuxup docker install を実行し、デーモンの起動を確認してください。",
        (Zh, "doctor.docker.hint") => "请运行 tuxup docker install，然后确认守护进程正在运行。",
        (En, "doctor.ssh_keys.pass") => "A non-empty authorized_keys file is available",
        (Ja, "doctor.ssh_keys.pass") => "空でない authorized_keys を利用できます",
        (Zh, "doctor.ssh_keys.pass") => "authorized_keys 文件存在且非空",
        (En, "doctor.ssh_keys.warn") => "A non-empty authorized_keys file was not found",
        (Ja, "doctor.ssh_keys.warn") => "空でない authorized_keys が見つかりません",
        (Zh, "doctor.ssh_keys.warn") => "未找到非空的 authorized_keys 文件",
        (En, "doctor.ssh_keys.hint") => "Add a public key before running tuxup harden.",
        (Ja, "doctor.ssh_keys.hint") => "tuxup harden の実行前に公開鍵を追加してください。",
        (Zh, "doctor.ssh_keys.hint") => "运行 tuxup harden 前，请先添加公钥。",
        (En, "doctor.state.pass") => "State file is readable and undamaged",
        (Ja, "doctor.state.pass") => "状態ファイルは読み取り可能で正常です",
        (Zh, "doctor.state.pass") => "状态文件可读取且未损坏",
        (En, "doctor.state.fail") => "State file is missing, unreadable, or damaged",
        (Ja, "doctor.state.fail") => "状態ファイルがない、読めない、または破損しています",
        (Zh, "doctor.state.fail") => "状态文件缺失、无法读取或已损坏",
        (En, "doctor.state.hint") => "Inspect or restore the tuxup state file before continuing.",
        (Ja, "doctor.state.hint") => "続行する前に tuxup の状態ファイルを確認または復元してください。",
        (Zh, "doctor.state.hint") => "继续前请检查或恢复 tuxup 状态文件。",
        (En, "doctor.remediation.label") => "Next step",
        (Ja, "doctor.remediation.label") => "次の手順",
        (Zh, "doctor.remediation.label") => "建议步骤",
        (En, "doctor.os.remediation") => "Review supported operating systems before migrating; run tuxup doctor again after the host change.",
        (Ja, "doctor.os.remediation") => "移行前に対応OSを確認し、ホスト変更後に tuxup doctor を再実行してください。",
        (Zh, "doctor.os.remediation") => "迁移前请查看受支持的操作系统；更换主机后再次运行 tuxup doctor。",
        (En, "doctor.arch.remediation") => "Use x86_64 or aarch64 for the tested release binaries.",
        (Ja, "doctor.arch.remediation") => "テスト済みリリースバイナリには x86_64 または aarch64 を使用してください。",
        (Zh, "doctor.arch.remediation") => "测试过的发布程序支持 x86_64 或 aarch64。",
        (En, "doctor.memory.remediation") => "Review host memory usage and capacity before installing applications.",
        (Ja, "doctor.memory.remediation") => "アプリのインストール前にホストのメモリ使用量と容量を確認してください。",
        (Zh, "doctor.memory.remediation") => "安装应用前请检查主机内存使用情况和容量。",
        (En, "doctor.disk.remediation") => "Review free space on / or /var before installing applications.",
        (Ja, "doctor.disk.remediation") => "アプリのインストール前に / または /var の空き容量を確認してください。",
        (Zh, "doctor.disk.remediation") => "安装应用前请检查 / 或 /var 的可用空间。",
        (En, "doctor.docker.remediation") => "Review `tuxup docker install --dry-run`; install Docker only after reviewing the plan.",
        (Ja, "doctor.docker.remediation") => "tuxup docker install --dry-run を確認し、計画を確認してから Docker をインストールしてください。",
        (Zh, "doctor.docker.remediation") => "请先查看 `tuxup docker install --dry-run`；确认计划后再安装 Docker。",
        (En, "doctor.ssh_keys.remediation") => "Review SSH access and add a trusted public key before running `tuxup harden`.",
        (Ja, "doctor.ssh_keys.remediation") => "tuxup harden の実行前にSSHアクセスを確認し、信頼できる公開鍵を追加してください。",
        (Zh, "doctor.ssh_keys.remediation") => "运行 `tuxup harden` 前，请检查 SSH 访问并添加可信公钥。",
        (En, "doctor.state.remediation") => "Inspect the tuxup state file and restore a known-good copy before retrying.",
        (Ja, "doctor.state.remediation") => "再試行前に状態ファイルを確認し、正常なコピーから復元してください。",
        (Zh, "doctor.state.remediation") => "重试前请检查 tuxup 状态文件，并恢复已知正常的副本。",
        (En, "doctor.status.pass") => "PASS",
        (Ja, "doctor.status.pass") => "成功",
        (Zh, "doctor.status.pass") => "通过",
        (En, "doctor.status.warn") => "WARN",
        (Ja, "doctor.status.warn") => "警告",
        (Zh, "doctor.status.warn") => "警告",
        (En, "doctor.status.fail") => "FAIL",
        (Ja, "doctor.status.fail") => "失敗",
        (Zh, "doctor.status.fail") => "失败",

        (En, "lang.label") => "Language",
        (Ja, "lang.label") => "言語",
        (Zh, "lang.label") => "语言",
        (En, "lang.en") => "English",
        (Ja, "lang.en") => "English",
        (Zh, "lang.en") => "English",
        (En, "lang.zh") => "中文",
        (Ja, "lang.zh") => "中文",
        (Zh, "lang.zh") => "中文",

        (En, "cli.hint.confirm") => "Preview with --dry-run or add --yes to confirm.",
        (Ja, "cli.hint.confirm") => "--dry-run で確認するか、--yes を指定してください。",
        (Zh, "cli.hint.confirm") => "请先用 --dry-run 预览，或添加 --yes 确认。",
        (En, "cli.hint.permission") => "Try `sudo tuxup ...`.",
        (Ja, "cli.hint.permission") => "sudo tuxup ... をお試しください。",
        (Zh, "cli.hint.permission") => "请尝试使用 `sudo tuxup ...`。",
        (En, "cli.hint.unknown-app") => "Run `tuxup list` to see available apps.",
        (Ja, "cli.hint.unknown-app") => "tuxup list で利用可能なアプリを確認してください。",
        (Zh, "cli.hint.unknown-app") => "运行 `tuxup list` 查看可用应用。",
        (En, "wizard.details") => "Details (ports, Docker, files)",
        (Ja, "wizard.details") => "詳細（ポート、Docker、ファイル）",
        (Zh, "wizard.details") => "详情（端口、Docker、文件）",
        (En, "wizard.back") => "Back",
        (Ja, "wizard.back") => "戻る",
        (Zh, "wizard.back") => "返回",
        (En, "wizard.preview") => "Preview / Dry-run",
        (Ja, "wizard.preview") => "プレビュー / ドライラン",
        (Zh, "wizard.preview") => "预览 / 演练",
        (En, "wizard.home-return") => "Return home",
        (Ja, "wizard.home-return") => "ホームに戻る",
        (Zh, "wizard.home-return") => "返回首页",
        (En, "wizard.install-another") => "Install another app",
        (Ja, "wizard.install-another") => "別のアプリをインストール",
        (Zh, "wizard.install-another") => "继续安装应用",
        (En, "wizard.setup-question") => "Set up this server?",
        (Ja, "wizard.setup-question") => "このサーバーを設定しますか？",
        (Zh, "wizard.setup-question") => "准备此服务器？",
        (En, "wizard.choose-app") => "Choose an app",
        (Ja, "wizard.choose-app") => "アプリを選択",
        (Zh, "wizard.choose-app") => "选择应用",
        (En, "wizard.install-question") => "Install this app?",
        (Ja, "wizard.install-question") => "このアプリをインストールしますか？",
        (Zh, "wizard.install-question") => "安装这个应用？",
        (En, "wizard.details-title") => "Details",
        (Ja, "wizard.details-title") => "詳細",
        (Zh, "wizard.details-title") => "详情",
        (En, "wizard.done") => "Done",
        (Ja, "wizard.done") => "完了",
        (Zh, "wizard.done") => "完成",
        (En, "wizard.logo-subtitle") => "Linux server setup",
        (Ja, "wizard.logo-subtitle") => "Linuxサーバー設定",
        (Zh, "wizard.logo-subtitle") => "Linux 服务器向导",
        (En, "wizard.uses-about") => "Uses about",
        (Ja, "wizard.uses-about") => "使用量の目安",
        (Zh, "wizard.uses-about") => "预计占用约",
        (En, "wizard.unchanged") => "Nothing else on this server will change.",
        (Ja, "wizard.unchanged") => "このサーバーのほかの項目は変更されません。",
        (Zh, "wizard.unchanged") => "服务器上的其他内容不会改变。",
        (En, "wizard.remove-later") => "You can remove it later from Manage installed apps.",
        (Ja, "wizard.remove-later") => "インストール済みアプリの管理から後で削除できます。",
        (Zh, "wizard.remove-later") => "之后可在“管理已安装的应用”中移除。",
        (En, "wizard.prep-safety") => "Server preparation will check safety before making changes.",
        (Ja, "wizard.prep-safety") => "サーバー設定では変更前に安全性を確認します。",
        (Zh, "wizard.prep-safety") => "服务器准备操作会先检查安全条件。",
        (En, "wizard.light-first") => "Showing lighter choices first.",
        (Ja, "wizard.light-first") => "軽量な選択肢を先に表示します。",
        (Zh, "wizard.light-first") => "轻量选项优先显示。",
        (En, "wizard.footer-quit") => "↑↓ move · Enter choose · Esc quit",
        (Ja, "wizard.footer-quit") => "↑↓ 移動 · Enter 選択 · Esc 終了",
        (Zh, "wizard.footer-quit") => "↑↓ 移动 · Enter 确认 · Esc 退出",
        (En, "wizard.footer-back") => "↑↓ move · Enter choose · Esc back",
        (Ja, "wizard.footer-back") => "↑↓ 移動 · Enter 選択 · Esc 戻る",
        (Zh, "wizard.footer-back") => "↑↓ 移动 · Enter 确认 · Esc 返回",
        (En, "wizard.language") => "Choose a language",
        (Ja, "wizard.language") => "言語を選択",
        (Zh, "wizard.language") => "选择语言",
        (En, "wizard.english") => "English",
        (Ja, "wizard.english") => "English",
        (Zh, "wizard.english") => "English",
        (En, "wizard.japanese") => "日本語",
        (Ja, "wizard.japanese") => "日本語",
        (Zh, "wizard.japanese") => "日本語",
        (En, "wizard.chinese") => "中文",
        (Ja, "wizard.chinese") => "中文",
        (Zh, "wizard.chinese") => "中文",
        (En, "wizard.home") => "What would you like to do?",
        (Ja, "wizard.home") => "何をしますか？",
        (Zh, "wizard.home") => "你想做什么？",
        (En, "wizard.install") => "Install an app",
        (Ja, "wizard.install") => "アプリをインストール",
        (Zh, "wizard.install") => "安装一个应用",
        (En, "wizard.manage") => "Manage installed apps",
        (Ja, "wizard.manage") => "インストール済みアプリを管理",
        (Zh, "wizard.manage") => "管理已安装的应用",
        (En, "wizard.setup") => "Set up this server",
        (Ja, "wizard.setup") => "サーバーを設定",
        (Zh, "wizard.setup") => "新手安全准备",
        (En, "wizard.settings") => "Settings (Language / 中文)",
        (Ja, "wizard.settings") => "設定（言語 / English / 中文）",
        (Zh, "wizard.settings") => "设置 (语言 / English)",
        (En, "wizard.goal") => "What kind of app?",
        (Ja, "wizard.goal") => "どのようなアプリですか？",
        (Zh, "wizard.goal") => "你想用它做什么？",
        (En, "wizard.private") => "Private access to my server",
        (Ja, "wizard.private") => "サーバーへプライベート接続",
        (Zh, "wizard.private") => "远程安全访问",
        (En, "wizard.website") => "Website or blog",
        (Ja, "wizard.website") => "Webサイトまたはブログ",
        (Zh, "wizard.website") => "网站或博客",
        (En, "wizard.files") => "Files and photos",
        (Ja, "wizard.files") => "ファイルと写真",
        (Zh, "wizard.files") => "文件和照片",
        (En, "wizard.media") => "Media streaming",
        (Ja, "wizard.media") => "メディア再生",
        (Zh, "wizard.media") => "媒体播放",
        (En, "wizard.automation") => "Automation",
        (Ja, "wizard.automation") => "自動化",
        (Zh, "wizard.automation") => "自动化",
        (En, "wizard.all") => "Show all apps",
        (Ja, "wizard.all") => "すべてのアプリを表示",
        (Zh, "wizard.all") => "显示所有应用",
        (En, "wizard.category.networking") => "Connect to your server from your other devices.",
        (Ja, "wizard.category.networking") => "ほかの端末からサーバーへ安全に接続します。",
        (Zh, "wizard.category.networking") => "从其他设备安全连接到服务器。",
        (En, "wizard.category.web") => "A simple way to run a website or blog.",
        (Ja, "wizard.category.web") => "Webサイトやブログを簡単に運営できます。",
        (Zh, "wizard.category.web") => "轻松搭建网站或博客。",
        (En, "wizard.category.self-hosting") => "Keep and enjoy your files on your own devices.",
        (Ja, "wizard.category.self-hosting") => "自分の端末でコンテンツを保存し、楽しめます。",
        (Zh, "wizard.category.self-hosting") => "在自己的设备上保存并播放内容。",
        (En, "wizard.category.ops") => "A helpful addition to your server.",
        (Ja, "wizard.category.ops") => "サーバーの日常的な運用を支援します。",
        (Zh, "wizard.category.ops") => "帮助管理你的服务器。",
        (En, "category.self-hosting") => "Self-Hosting",
        (Ja, "category.self-hosting") => "セルフホスト",
        (Zh, "category.self-hosting") => "自建服务",
        (En, "category.networking") => "Networking",
        (Ja, "category.networking") => "ネットワーク",
        (Zh, "category.networking") => "网络连接",
        (En, "category.web") => "Web",
        (Ja, "category.web") => "Web",
        (Zh, "category.web") => "建站实战",
        (En, "category.ops") => "Ops",
        (Ja, "category.ops") => "運用",
        (Zh, "category.ops") => "运维实操",

        (En, "self_update.updated") => "Update installed.",
        (Ja, "self_update.updated") => "アップデートをインストールしました。",
        (Zh, "self_update.updated") => "升级完成。",
        (En, "self_update.current") => "Already up to date; no changes.",
        (Ja, "self_update.current") => "最新の状態です。変更はありません。",
        (Zh, "self_update.current") => "已是最新版本，无需更改。",
        (En, "self_update.available") => "Upgrade available",
        (Ja, "self_update.available") => "アップデートがあります",
        (Zh, "self_update.available") => "有可用升级",
        (En, "self_update.download") => "Download",
        (Ja, "self_update.download") => "ダウンロード",
        (Zh, "self_update.download") => "下载",
        (En, "self_update.verify") => "SHA256SUMS verification is required",
        (Ja, "self_update.verify") => "SHA256SUMS の検証が必要です",
        (Zh, "self_update.verify") => "必须通过 SHA256SUMS 校验",
        (En, "self_update.replace") => "Replace executable atomically",
        (Ja, "self_update.replace") => "実行ファイルをアトミックに置き換えます",
        (Zh, "self_update.replace") => "原子替换可执行文件",
        (En, "self_update.confirm") => "Install this verified update? [y/N]",
        (Ja, "self_update.confirm") => "検証済みアップデートをインストールしますか？ [y/N]",
        (Zh, "self_update.confirm") => "是否安装此已验证升级？[y/N]",
        (En, "cli.list_header") => "Available applications",
        (Ja, "cli.list_header") => "利用可能なアプリ",
        (Zh, "cli.list_header") => "可用应用",
        (En, "cli.plan_header") => "Change preview",
        (Ja, "cli.plan_header") => "変更内容のプレビュー",
        (Zh, "cli.plan_header") => "变更预览",
        (En, "cli.apply_header") => "Apply result",
        (Ja, "cli.apply_header") => "適用結果",
        (Zh, "cli.apply_header") => "应用结果",
        (En, "cli.status_header") => "System status",
        (Ja, "cli.status_header") => "システム状態",
        (Zh, "cli.status_header") => "系统状态",
        (En, "cli.rollback_header") => "Rollback result",
        (Ja, "cli.rollback_header") => "ロールバック結果",
        (Zh, "cli.rollback_header") => "回滚结果",
        (En, "cli.dry_run") => "dry run",
        (Ja, "cli.dry_run") => "ドライラン",
        (Zh, "cli.dry_run") => "演练模式",
        (En, "cli.confirm") => "Apply this plan? [y/N]",
        (Ja, "cli.confirm") => "この計画を適用しますか？ [y/N]",
        (Zh, "cli.confirm") => "是否应用此计划？[y/N]",
        (En, "cli.cancelled") => "Cancelled.",
        (Ja, "cli.cancelled") => "キャンセルしました。",
        (Zh, "cli.cancelled") => "已取消。",
        (En, "cli.sudo") => "sudo",
        (Ja, "cli.sudo") => "sudo",
        (Zh, "cli.sudo") => "提权",
        (En, "cli.satisfied") => "already satisfied",
        (Ja, "cli.satisfied") => "適用済み",
        (Zh, "cli.satisfied") => "已满足",
        (En, "cli.pending") => "pending",
        (Ja, "cli.pending") => "保留中",
        (Zh, "cli.pending") => "待执行",
        (En, "cli.no_steps") => "No steps.",
        (Ja, "cli.no_steps") => "手順はありません。",
        (Zh, "cli.no_steps") => "没有步骤。",
        (En, "cli.installed") => "installed",
        (Ja, "cli.installed") => "インストール済み",
        (Zh, "cli.installed") => "已安装",
        (En, "cli.not_installed") => "not installed",
        (Ja, "cli.not_installed") => "未インストール",
        (Zh, "cli.not_installed") => "未安装",
        (En, "cli.supported_os") => "Supported OS",
        (Ja, "cli.supported_os") => "対応OS",
        (Zh, "cli.supported_os") => "支持的系统",
        (En, "cli.optional") => "optional",
        (Ja, "cli.optional") => "任意",
        (Zh, "cli.optional") => "可选",
        (En, "cli.ram") => "Recommended RAM",
        (Ja, "cli.ram") => "推奨RAM",
        (Zh, "cli.ram") => "建议内存",
        (En, "cli.guide_url") => "Guide",
        (Ja, "cli.guide_url") => "ガイド",
        (Zh, "cli.guide_url") => "指南链接",
        (En, "cli.category") => "Category",
        (Ja, "cli.category") => "カテゴリ",
        (Zh, "cli.category") => "分类",
        (En, "cli.ram_note") => "RAM note",
        (Ja, "cli.ram_note") => "RAMに関する注意",
        (Zh, "cli.ram_note") => "内存提示",
        (En, "cli.deployment_options") => "Deployment options",
        (Ja, "cli.deployment_options") => "デプロイ方法",
        (Zh, "cli.deployment_options") => "部署选项",
        (En, "cli.proxy_engine") => "Primary proxy",
        (Ja, "cli.proxy_engine") => "プライマリプロキシ",
        (Zh, "cli.proxy_engine") => "主代理",
        (En, "proxy.caddy") => "Caddy (automatic HTTPS)",
        (Ja, "proxy.caddy") => "Caddy（HTTPS自動設定）",
        (Zh, "proxy.caddy") => "Caddy（自动 HTTPS）",
        (En, "proxy.nginx") => "Nginx",
        (Ja, "proxy.nginx") => "Nginx",
        (Zh, "proxy.nginx") => "Nginx",
        (En, "proxy.ols") => "OpenLiteSpeed",
        (Ja, "proxy.ols") => "OpenLiteSpeed",
        (Zh, "proxy.ols") => "OpenLiteSpeed",
        (En, "ssl.acme") => "Let's Encrypt (ACME)",
        (Ja, "ssl.acme") => "Let's Encrypt（ACME）",
        (Zh, "ssl.acme") => "Let's Encrypt（ACME）",
        (En, "ssl.cloudflare-origin") => "Cloudflare 15-Year Origin SSL",
        (Ja, "ssl.http-only") => "SSLを使わない（HTTPのみ）",
        (Zh, "ssl.http-only") => "跳过 SSL（仅 HTTP）",
        (En, "ssl.http-only") => "Skip SSL (HTTP only)",
        (Ja, "ssl.cloudflare-origin") => "Cloudflare 15年オリジンSSL",
        (Zh, "ssl.cloudflare-origin") => "Cloudflare 15 年源站 SSL",
        (En, "notice.direct-play") => {
            "Direct Play recommended; avoid default software transcoding."
        }
        (Ja, "notice.direct-play") => "直接再生を推奨します。既定のソフトウェアトランスコードは避けてください。",
        (Zh, "notice.direct-play") => "建议使用直通播放；默认不启用软件转码。",
        (En, "notice.ram-4g") => "Recommended RAM: 4096 MiB (4 GiB) or more.",
        (Ja, "notice.ram-4g") => "推奨RAM：4096 MiB（4 GiB）以上。",
        (Zh, "notice.ram-4g") => "建议内存：至少 4096 MiB（4 GiB）。",

        (En, "tui.languages") => "[EN | 日本語 | 中文 (L)]",
        (Ja, "tui.languages") => "[EN | 日本語 | 中文 (L)]",
        (Zh, "tui.languages") => "[EN | 日本語 | 中文 (L)]",
        (En, "tui.title") => "tuxup · Applications",
        (Ja, "tui.title") => "tuxup · アプリ",
        (Zh, "tui.title") => "tuxup · 应用目录",
        (En, "tui.categories") => "Categories",
        (Ja, "tui.categories") => "カテゴリ",
        (Zh, "tui.categories") => "分类",
        (En, "tui.apps") => "Applications",
        (Ja, "tui.apps") => "アプリ",
        (Zh, "tui.apps") => "应用",
        (En, "tui.preview") => "Change preview",
        (Ja, "tui.preview") => "変更内容のプレビュー",
        (Zh, "tui.preview") => "变更预览",
        (En, "tui.preview_placeholder") => "Select an app and press Enter to preview changes.",
        (Ja, "tui.preview_placeholder") => "アプリを選択して Enter キーを押すと変更内容を確認できます。",
        (Zh, "tui.preview_placeholder") => "选择应用并按 Enter 查看变更预览。",
        (En, "tui.help") => {
            "Tab / ← / → focus · ↑ / ↓ or j / k move · / search · ? help · l language · Enter preview · q quit"
        }
        (Ja, "tui.help") => "Tab / ← / → フォーカス · ↑ / ↓ または j / k 移動 · / 検索 · ? ヘルプ · l 言語 · Enter プレビュー · q 終了",
        (Zh, "tui.help") => "Tab / ← / → 切换焦点 · ↑ / ↓ 或 j / k 移动 · / 搜索 · ? 帮助 · l 语言 · Enter 预览 · q 退出",
        (En, "tui.help.title") => "tuxup help",
        (Ja, "tui.help.title") => "tuxup ヘルプ",
        (Zh, "tui.help.title") => "tuxup 帮助",
        (En, "tui.search.label") => "Search:",
        (Ja, "tui.search.label") => "検索：",
        (Zh, "tui.search.label") => "搜索：",
        (En, "tui.search.hint") => "type to filter · Esc clears",
        (Ja, "tui.search.hint") => "入力して絞り込み · Esc でクリア",
        (Zh, "tui.search.hint") => "输入以筛选 · Esc 清除",
        (En, "tui.group.setup") => "Server Setup",
        (Ja, "tui.group.setup") => "サーバー設定",
        (Zh, "tui.group.setup") => "服务器设置",
        (En, "tui.group.apps") => "Apps (22)",
        (Ja, "tui.group.apps") => "アプリ (22)",
        (Zh, "tui.group.apps") => "应用 (22)",
        (En, "tui.preview.safety") => "Safe preview: nothing changes until you confirm.",
        (Ja, "tui.preview.safety") => "安全なプレビュー：確認するまで変更されません。",
        (Zh, "tui.preview.safety") => "安全预览：确认前不会更改任何内容。",
        (En, "tui.guide.step1") => "1. Check Docker",
        (Ja, "tui.guide.step1") => "1. Dockerを確認",
        (Zh, "tui.guide.step1") => "1. 检查 Docker",
        (En, "tui.guide.step2") => "2. Pick an app",
        (Ja, "tui.guide.step2") => "2. アプリを選択",
        (Zh, "tui.guide.step2") => "2. 选择应用",
        (En, "tui.guide.step3") => "3. Press Enter to preview, then confirm",
        (Ja, "tui.guide.step3") => "3. Enterでプレビューし、確認",
        (Zh, "tui.guide.step3") => "3. 按 Enter 预览，然后确认",
        (En, "tui.docker.ready") => "Docker: Ready",
        (Ja, "tui.docker.ready") => "Docker：準備完了",
        (Zh, "tui.docker.ready") => "Docker：就绪",
        (En, "tui.docker.missing") => "Docker: Not installed",
        (Ja, "tui.docker.missing") => "Docker：未インストール",
        (Zh, "tui.docker.missing") => "Docker：未安装",
        (En, "tui.ram.heavy") => "Heavy · Needs 1024 MiB+",
        (Ja, "tui.ram.heavy") => "高負荷 · 1024 MiB以上が必要",
        (Zh, "tui.ram.heavy") => "较重 · 建议至少 1024 MiB",
        (En, "tui.ram.tight") => "Tight fit",
        (Ja, "tui.ram.tight") => "メモリに余裕がありません",
        (Zh, "tui.ram.tight") => "内存紧张",
        (En, "tui.ram.light") => "Fits · Light",
        (Ja, "tui.ram.light") => "利用可能 · 軽量",
        (Zh, "tui.ram.light") => "适合 · 轻量",
        (En, "tui.ram.unknown") => "RAM unknown",
        (Ja, "tui.ram.unknown") => "RAM不明",
        (Zh, "tui.ram.unknown") => "内存未知",
        (En, "tui.status") => "Status",
        (Ja, "tui.status") => "状態",
        (Zh, "tui.status") => "状态",
        (En, "tui.settings.title") => "Settings",
        (Ja, "tui.settings.title") => "設定",
        (Zh, "tui.settings.title") => "设置",
        (En, "tui.settings.language") => "Choose language",
        (Ja, "tui.settings.language") => "言語を選択",
        (Zh, "tui.settings.language") => "选择语言",
        (En, "tui.settings.check_updates") => "Check for updates",
        (Ja, "tui.settings.check_updates") => "アップデートを確認",
        (Zh, "tui.settings.check_updates") => "检查更新",
        (En, "preflight.recommended") => "Recommended fit: host resources meet this app's requirements.",
        (Ja, "preflight.recommended") => "推奨環境です。このアプリの要件を満たしています。",
        (Zh, "preflight.recommended") => "推荐配置：主机资源满足此应用的要求。",
        (En, "preflight.warning") => "Warning: the host is below recommended specifications.",
        (Ja, "preflight.warning") => "警告：ホストの仕様が推奨値を下回っています。",
        (Zh, "preflight.warning") => "警告：主机配置低于建议规格。",
        (En, "preflight.blocked") => "Blocked: host requirements are not met",
        (Ja, "preflight.blocked") => "ブロック：ホスト要件を満たしていません",
        (Zh, "preflight.blocked") => "已阻止：主机未满足要求",
        (En, "preflight.docker_first") => "Docker will be installed and started before the app is deployed",
        (Ja, "preflight.docker_first") => "アプリの展開前にDockerをインストールして起動します",
        (Zh, "preflight.docker_first") => "将在部署应用前安装并启动 Docker",
        (En, "preflight.available_memory") => "Available RAM + swap",
        (Ja, "preflight.available_memory") => "利用可能なRAM＋スワップ",
        (Zh, "preflight.available_memory") => "可用内存＋交换空间",
        (En, "preflight.free_disk") => "Free disk",
        (Ja, "preflight.free_disk") => "空きディスク",
        (Zh, "preflight.free_disk") => "可用磁盘",
        (En, "preflight.minimum_disk") => "Required minimum disk",
        (Ja, "preflight.minimum_disk") => "必要な最小ディスク容量",
        (Zh, "preflight.minimum_disk") => "最低所需磁盘空间",
        (En, "preflight.machine") => "This machine",
        (Ja, "preflight.machine") => "このマシン",
        (Zh, "preflight.machine") => "当前主机",
        (En, "preflight.disk") => "Free disk",
        (Ja, "preflight.disk") => "空きディスク",
        (Zh, "preflight.disk") => "可用磁盘",
        (En, "preflight.recommended_specs") => "Recommended",
        (Ja, "preflight.recommended_specs") => "推奨値",
        (Zh, "preflight.recommended_specs") => "建议值",
        (En, "preflight.risk") => "Low memory or disk can cause instability or OOM; a port may already be occupied",
        (Ja, "preflight.risk") => "メモリやディスク不足により不安定化やメモリ不足が発生し、ポートが使用中の可能性があります",
        (Zh, "preflight.risk") => "内存或磁盘不足可能导致不稳定或内存耗尽，端口也可能已被占用",
        (En, "preflight.continue_back") => "Continue: y · Back: n (no changes will be made)",
        (Ja, "preflight.continue_back") => "続行：y · 戻る：n（変更は行われません）",
        (Zh, "preflight.continue_back") => "继续：y · 返回：n（不会进行更改）",
        (En, "preflight.blocked.advice") => "Use a supported Linux release and architecture, or free disk space before retrying.",
        (Ja, "preflight.blocked.advice") => "対応するLinuxとCPUアーキテクチャを使用するか、空き容量を確保して再試行してください。",
        (Zh, "preflight.blocked.advice") => "请使用受支持的 Linux 版本和架构，或释放磁盘空间后重试。",
        (En, "deploy.mode") => "Deployment mode",
        (Ja, "deploy.mode") => "展開モード",
        (Zh, "deploy.mode") => "部署模式",
        (En, "deploy.docker_only") => "Docker only",
        (Ja, "deploy.docker_only") => "Dockerのみ",
        (Zh, "deploy.docker_only") => "仅支持 Docker",
        (En, "tui.update.checking") => "Checking for updates...",
        (Ja, "tui.update.checking") => "アップデートを確認中…",
        (Zh, "tui.update.checking") => "正在检查更新……",
        (En, "tui.update.current") => "Current version",
        (Ja, "tui.update.current") => "現在のバージョン",
        (Zh, "tui.update.current") => "当前版本",
        (En, "tui.update.latest") => "Latest version",
        (Ja, "tui.update.latest") => "最新バージョン",
        (Zh, "tui.update.latest") => "最新版本",
        (En, "tui.update.available") => "An update is available. Run",
        (Ja, "tui.update.available") => "アップデートがあります。次を実行してください",
        (Zh, "tui.update.available") => "有可用更新。运行",
        (En, "tui.update.current_status") => "Tuxup is up to date.",
        (Ja, "tui.update.current_status") => "tuxup は最新です。",
        (Zh, "tui.update.current_status") => "Tuxup 已是最新版本。",
        (En, "tui.update.error") => "Update check failed",
        (Ja, "tui.update.error") => "アップデートの確認に失敗しました",
        (Zh, "tui.update.error") => "检查更新失败",
        (En, "tui.update.back") => "Back to Settings",
        (Ja, "tui.update.back") => "設定に戻る",
        (Zh, "tui.update.back") => "返回设置",
        (En, "tui.dependencies") => "Requires",
        (Ja, "tui.dependencies") => "必要なもの",
        (Zh, "tui.dependencies") => "依赖",
        (En, "tui.none") => "None",
        (Ja, "tui.none") => "なし",
        (Zh, "tui.none") => "无",
        (En, "tui.ports") => "Ports",
        (Ja, "tui.ports") => "ポート",
        (Zh, "tui.ports") => "端口",
        (En, "tui.ram") => "Recommended RAM",
        (Ja, "tui.ram") => "推奨RAM",
        (Zh, "tui.ram") => "建议内存",
        (En, "tui.unavailable") => "Unavailable",
        (Ja, "tui.unavailable") => "利用不可",
        (Zh, "tui.unavailable") => "不可用",
        (En, "tui.core.hardening") => "Hardening",
        (Ja, "tui.core.hardening") => "セキュリティ強化",
        (Zh, "tui.core.hardening") => "系统加固",
        (En, "tui.core.docker") => "Docker",
        (Ja, "tui.core.docker") => "Docker",
        (Zh, "tui.core.docker") => "Docker",
        (En, "tui.core.proxy") => "Web / Proxy",
        (Ja, "tui.core.proxy") => "Web / プロキシ",
        (Zh, "tui.core.proxy") => "网站 / 代理",
        (En, "tui.core.ssl") => "SSL",
        (Ja, "tui.core.ssl") => "SSL",
        (Zh, "tui.core.ssl") => "SSL",
        (En, "tui.core.backup") => "Backup / Restore",
        (Ja, "tui.core.backup") => "バックアップ / 復元",
        (Zh, "tui.core.backup") => "备份 / 恢复",
        (En, "tui.core.hardening.detail") => "SSH · firewall · fail2ban · unattended upgrades",
        (Ja, "tui.core.hardening.detail") => "SSH · ファイアウォール · fail2ban · 自動更新",
        (Zh, "tui.core.hardening.detail") => "SSH · 防火墙 · fail2ban · 自动安全更新",
        (En, "tui.core.docker.detail") => "Docker Engine · Compose plugin · shared proxy network",
        (Ja, "tui.core.docker.detail") => "Docker Engine · Composeプラグイン · 共有プロキシネットワーク",
        (Zh, "tui.core.docker.detail") => "Docker 引擎 · Compose 插件 · 共享代理网络",
        (En, "tui.core.proxy.detail") => "Select Caddy, Nginx, or OpenLiteSpeed with j/k",
        (Ja, "tui.core.proxy.detail") => "j/k で Caddy、Nginx、OpenLiteSpeed を選択",
        (Zh, "tui.core.proxy.detail") => "使用 j/k 选择 Caddy、Nginx 或 OpenLiteSpeed",
        (En, "tui.core.ssl.detail") => "Choose one of three TLS modes with j/k",
        (Ja, "tui.core.ssl.detail") => "j/k で3種類の TLS モードを選択",
        (Zh, "tui.core.ssl.detail") => "使用 j/k 选择三种 TLS 模式",
        (En, "tui.core.backup.detail") => "Select Backup or Restore with j/k",
        (Ja, "tui.core.backup.detail") => "j/k でバックアップまたは復元を選択",
        (Zh, "tui.core.backup.detail") => "使用 j/k 选择备份或恢复",
        (En, "tui.core.backup.action") => "Backup",
        (Ja, "tui.core.backup.action") => "バックアップ",
        (Zh, "tui.core.backup.action") => "备份",
        (En, "tui.core.restore.action") => "Restore",
        (Ja, "tui.core.restore.action") => "復元",
        (Zh, "tui.core.restore.action") => "恢复",
        (En, "tui.core.selection") => "Selected",
        (Ja, "tui.core.selection") => "選択中",
        (Zh, "tui.core.selection") => "当前选择",
        (En, "tui.confirm_actions") => "Confirm: y=Apply · d=Dry-Run · r=Rollback · n=Cancel",
        (Ja, "tui.confirm_actions") => "確認：y=適用 · d=ドライラン · r=ロールバック · n=キャンセル",
        (Zh, "tui.confirm_actions") => "确认：y=应用 · d=演练 · r=回滚 · n=取消",
        (En, "tui.cancelled") => "Cancelled; no changes made.",
        (Ja, "tui.cancelled") => "キャンセルしました。変更はありません。",
        (Zh, "tui.cancelled") => "已取消；未作任何更改。",

        (En, "mcp.list_description") => "List all built-in catalog applications with metadata.",
        (Ja, "mcp.list_description") => "組み込みカタログの全アプリとメタデータを一覧表示します。",
        (Zh, "mcp.list_description") => "列出内置目录中的全部应用及元数据。",
        (En, "mcp.plan_description") => "Build a dry-run change preview for an application.",
        (Ja, "mcp.plan_description") => "アプリのドライラン変更プレビューを作成します。",
        (Zh, "mcp.plan_description") => "为应用生成演练模式的变更预览。",
        (En, "mcp.status_description") => "Report supported OS and installed applications.",
        (Ja, "mcp.status_description") => "対応OSとインストール済みアプリを報告します。",
        (Zh, "mcp.status_description") => "报告支持的系统与已安装应用。",

        (En, "proxy.tls.prompt") => "Choose proxy: 1. Let's Encrypt (Auto, 0 API) / 2. Cloudflare Origin Certificate / 3. Skip SSL (HTTP only) / 4. Cloudflare Tunnel (cloudflared)",
        (En, "proxy.tls.cloudflare-tunnel") => "Cloudflare Tunnel (cloudflared; configure tunnel credentials separately)",
        (En, "proxy.tls.cert_path") => "Certificate file",
        (Ja, "proxy.tls.cert_path") => "証明書ファイル",
        (Zh, "proxy.tls.cert_path") => "证书文件",
        (En, "proxy.tls.key_path") => "Private key file",
        (Ja, "proxy.tls.key_path") => "秘密鍵ファイル",
        (Zh, "proxy.tls.key_path") => "私钥文件",
        (En, "proxy.tls.enter_cert_path") => "Type the certificate path and press Enter",
        (Ja, "proxy.tls.enter_cert_path") => "証明書のパスを入力して Enter を押してください",
        (Zh, "proxy.tls.enter_cert_path") => "输入证书路径后按 Enter",
        (En, "proxy.tls.enter_key_path") => "Type the private key path and press Enter",
        (Ja, "proxy.tls.enter_key_path") => "秘密鍵のパスを入力して Enter を押してください",
        (Zh, "proxy.tls.enter_key_path") => "输入私钥路径后按 Enter",
        (Ja, "proxy.tls.prompt") => "プロキシを選択：1. Let's Encrypt（自動、API不要） / 2. Cloudflare Origin Certificate / 3. SSLをスキップ（HTTPのみ） / 4. Cloudflare Tunnel（cloudflared）",
        (Ja, "proxy.tls.cloudflare-tunnel") => "Cloudflare Tunnel（cloudflared、トンネル認証情報は別途設定）",
        (Zh, "proxy.tls.prompt") => "选择代理：1. Let's Encrypt（自动，无需 API） / 2. Cloudflare Origin Certificate / 3. 跳过 SSL（仅 HTTP） / 4. Cloudflare Tunnel（cloudflared）",
        (Zh, "proxy.tls.cloudflare-tunnel") => "Cloudflare Tunnel（cloudflared；隧道凭据需另行配置）",
        (En, "proxy.tls.cert_error") => "The certificate PEM is invalid. Check its exact BEGIN/END markers and base64 body.",
        (Ja, "proxy.tls.cert_error") => "証明書PEMが無効です。BEGIN/ENDマーカーとBase64本文を確認してください。",
        (Zh, "proxy.tls.cert_error") => "证书 PEM 无效。请检查 BEGIN/END 标记和 Base64 正文。",
        (En, "proxy.tls.key_error") => "The private key PEM is invalid. Check its exact BEGIN/END markers and base64 body.",
        (Ja, "proxy.tls.key_error") => "秘密鍵PEMが無効です。BEGIN/ENDマーカーとBase64本文を確認してください。",
        (Zh, "proxy.tls.key_error") => "私钥 PEM 无效。请检查 BEGIN/END 标记和 Base64 正文。",
        (En, "proxy.tls.swapped_error") => "Certificate and private key inputs appear swapped.",
        (Ja, "proxy.tls.swapped_error") => "証明書と秘密鍵の入力が入れ替わっているようです。",
        (Zh, "proxy.tls.swapped_error") => "证书和私钥输入似乎放反了。",
        (En, "proxy.tls.read_error") => "The certificate or key file could not be read. Check the paths.",
        (Ja, "proxy.tls.read_error") => "証明書または秘密鍵ファイルを読み取れません。パスを確認してください。",
        (Zh, "proxy.tls.read_error") => "无法读取证书或私钥文件。请检查路径。",
        (En, "proxy.tls.permissions_error") => "Private key permissions are too broad. Set them to 0600 or stricter.",
        (Ja, "proxy.tls.permissions_error") => "秘密鍵の権限が広すぎます。0600以下にしてください。",
        (Zh, "proxy.tls.permissions_error") => "私钥权限过宽。请设置为 0600 或更严格。",
        (En, "proxy.profile.standard") => "Standard",
        (Ja, "proxy.profile.standard") => "標準",
        (Zh, "proxy.profile.standard") => "标准",
        (En, "proxy.profile.wordpress") => "WordPress Hardened",
        (Ja, "proxy.profile.wordpress") => "WordPress強化",
        (Zh, "proxy.profile.wordpress") => "WordPress 加固",
        (En, "proxy.profile.media") => "Media Streaming",
        (Ja, "proxy.profile.media") => "メディアストリーミング",
        (Zh, "proxy.profile.media") => "媒体流播放",
        (En, "proxy.profile.media_toggle") => "Press m to toggle the media streaming profile.",
        (Ja, "proxy.profile.media_toggle") => "mキーでメディアストリーミングプロファイルを切り替えます。",
        (Zh, "proxy.profile.media_toggle") => "按 m 切换媒体流播放配置。",
        (En, "wp.multisite_hint") => "Multisite is off by default. Enable it explicitly only if you accept the extra maintenance effort.",
        (Ja, "wp.multisite_hint") => "マルチサイトは既定でオフです。追加のメンテナンスを受け入れる場合のみ明示的に有効化してください。",
        (Zh, "wp.multisite_hint") => "多站点默认关闭。仅在接受额外维护负担时才显式启用。",
        (En, "wp.mailer_prompt") => "Optional mailer API key (leave empty to keep the local default):",
        (Ja, "wp.mailer_prompt") => "任意のメール API キー（空欄の場合はローカル既定を維持）:",
        (Zh, "wp.mailer_prompt") => "可选邮件 API 密钥（留空则保持本地默认）：",
        (En, "wp.turnstile_prompt") => "Optional Turnstile keys (leave empty for local-only comment protection):",
        (Ja, "wp.turnstile_prompt") => "任意の Turnstile キー（空欄の場合はローカルのみのコメント保護）:",
        (Zh, "wp.turnstile_prompt") => "可选 Turnstile 密钥（留空则仅启用本地评论保护）：",
        (En, "wp.backup_retention") => "Local backups roll over after 7 days; no backup plugin required.",
        (Ja, "wp.backup_retention") => "ローカルバックアップは7日でローテーションします。バックアッププラグインは不要です。",
        (Zh, "wp.backup_retention") => "本地备份每 7 天滚动保留；无需备份插件。",
        (En, "jellyfin.direct_play_warning") => "Direct play usually needs 150–300 MiB. Software transcoding or real-time subtitle extraction can exceed the 512 MiB container cap and cause an OOM restart; increase memory before enabling them.",
        (En, "preset.vaultwarden_hint") => "Signups start disabled. Temporarily enable signups to create the first account, then disable them again; local backups are retained for seven days.",
        (Ja, "preset.vaultwarden_hint") => "新規登録は初期状態で無効です。最初のアカウントを作成する間だけ登録を有効にし、その後再び無効にしてください。ローカルバックアップは7日間保持します。",
        (Zh, "preset.vaultwarden_hint") => "默认关闭注册。仅在创建首个账户时临时启用注册，然后再次关闭；本地备份保留七天。",
        (En, "preset.uptime_kuma_hint") => "The service uses a loopback-only port and a WebSocket-friendly proxy profile with the Dual-SSL wizard.",
        (En, "preset.adguard_home_warning") => "Public DNS on TCP and UDP port 53 is disabled. Check port 53 before opting into local or VPN DNS; the host resolver must remain recoverable.",
        (Ja, "preset.adguard_home_warning") => "TCP/UDP 53番ポートの公開DNSは無効です。ローカルまたはVPN DNSを有効にする前に53番ポートを確認し、ホストの名前解決を復旧できる状態にしてください。",
        (Zh, "preset.adguard_home_warning") => "默认不开放 TCP/UDP 53 端口。启用本地或 VPN DNS 前请检查 53 端口，并确保主机解析服务可恢复。",
        (En, "preset.n8n_warning") => "Hosts below 2 GiB RAM may run out of memory under heavy workflows. The container is capped at 1 GiB; configure the public HTTPS webhook URL and timezone.",
        (Ja, "preset.n8n_warning") => "2 GiB未満のホストでは、負荷の高いワークフローによりメモリ不足になる可能性があります。コンテナ上限は1 GiBです。公開HTTPS Webhook URLとタイムゾーンを設定してください。",
        (Zh, "preset.n8n_warning") => "低于 2 GiB 内存的主机在运行高负载工作流时可能耗尽内存。容器上限为 1 GiB；请配置公网 HTTPS webhook 地址和时区。",
        (En, "preset.halo_warning") => "Halo requires 4 GiB RAM. Low-memory deployment must be explicitly acknowledged; the container and JVM heap are capped.",
        (Ja, "preset.halo_warning") => "Haloには4 GiBのメモリが必要です。低メモリ環境での導入には明示的な確認が必要です。コンテナとJVMヒープには上限があります。",
        (Zh, "preset.halo_warning") => "Halo 需要 4 GiB 内存。低内存部署必须明确确认；容器和 JVM 堆均设有上限。",
        (En, "preset.immich_warning") => "Immich needs at least 4 GiB RAM and substantial storage. Back up the database and uploads. Machine learning is off by default; consider enabling it only with 6–8 GiB or more RAM.",
        (Ja, "preset.immich_warning") => "Immichには4 GiB以上のメモリと十分なストレージが必要です。データベースとアップロードをバックアップしてください。機械学習は既定で無効です。6～8 GiB以上のメモリがある場合にのみ有効化を検討してください。",
        (Zh, "preset.immich_warning") => "Immich 至少需要 4 GiB 内存和充足存储。请备份数据库与上传内容。机器学习默认关闭；建议仅在内存达到 6–8 GiB 或更高时启用。",
        (En, "preset.large_upload_hint") => "Use the large-upload reverse proxy profile with streaming enabled for photo and video uploads.",
        (Ja, "preset.large_upload_hint") => "写真や動画のアップロードには、ストリーミング対応の大容量アップロード用リバースプロキシ設定を使用してください。",
        (Zh, "preset.large_upload_hint") => "上传照片和视频时，请使用启用流式传输的大文件反向代理配置。",
        (En, "preset.machine_learning_toggle") => "Press e to toggle machine learning (default off; recommended with 6–8 GiB+ RAM).",
        (Ja, "preset.machine_learning_toggle") => "eキーで機械学習を切り替えます（既定はオフ。6～8 GiB以上のRAMを推奨）。",
        (Zh, "preset.machine_learning_toggle") => "按 e 切换机器学习（默认关闭；建议内存达到 6–8 GiB 或更高）。",
        (En, "preset.machine_learning_enabled") => "Machine learning: enabled",
        (Ja, "preset.machine_learning_enabled") => "機械学習：有効",
        (Zh, "preset.machine_learning_enabled") => "机器学习：已启用",
        (En, "preset.machine_learning_disabled") => "Machine learning: disabled",
        (Ja, "preset.machine_learning_disabled") => "機械学習：無効",
        (Zh, "preset.machine_learning_disabled") => "机器学习：已关闭",
        (Ja, "preset.uptime_kuma_hint") => "サービスはループバック限定ポートを使用し、WebSocket対応プロキシとDual-SSLウィザードに接続します。",
        (Zh, "preset.uptime_kuma_hint") => "服务仅绑定本机端口，并使用支持 WebSocket 的代理配置和双 SSL 向导。",
        (En, "preset.ghost_hint") => "SQLite is the default database. External databases and transactional mail settings are optional; mail credentials are not required at install.",
        (Ja, "preset.ghost_hint") => "既定のデータベースはSQLiteです。外部データベースとトランザクションメール設定は任意で、インストール時にメール認証情報は不要です。",
        (Zh, "preset.ghost_hint") => "默认使用 SQLite。外部数据库和事务邮件设置均为可选；安装时无需邮件凭据。",
        (En, "preset.umami_hint") => "A private random application secret is generated on first install and kept in a mode-0600 environment file.",
        (Ja, "preset.umami_hint") => "初回インストール時にランダムな秘密情報を生成し、権限0600の環境ファイルに保存します。",
        (Zh, "preset.umami_hint") => "首次安装时生成随机应用密钥，并保存在权限为 0600 的环境文件中。",
        (En, "preset.loopback_warning") => "This app is reachable through the configured reverse proxy, not directly from the public network.",
        (Ja, "preset.loopback_warning") => "このアプリには設定済みのリバースプロキシ経由でアクセスしてください。公開ネットワークには直接公開されません。",
        (Zh, "preset.loopback_warning") => "请通过已配置的反向代理访问此应用；它不会直接暴露到公网。",
        (Ja, "jellyfin.direct_play_warning") => "ダイレクト再生は通常150～300 MiBを使用します。ソフトウェア変換や字幕のリアルタイム抽出は512 MiBのコンテナ上限を超えてOOM再起動を招くことがあります。有効にする前にメモリを増やしてください。",
        (Zh, "jellyfin.direct_play_warning") => "直连播放通常需要150–300 MiB。软件转码或实时字幕提取可能超过512 MiB容器上限并导致OOM重启；启用前请增加内存。",
        (_, _) => "Unavailable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuxup_catalog::builtin;

    #[test]
    fn proxy_keys_have_complete_locale_parity() {
        for key in [
            "proxy.tls.prompt",
            "proxy.tls.cloudflare-tunnel",
            "proxy.tls.cert_path",
            "proxy.tls.key_path",
            "proxy.tls.enter_cert_path",
            "proxy.tls.enter_key_path",
            "proxy.tls.cert_error",
            "proxy.tls.key_error",
            "proxy.tls.swapped_error",
            "proxy.tls.read_error",
            "proxy.tls.permissions_error",
            "proxy.profile.standard",
            "proxy.profile.wordpress",
            "proxy.profile.media",
            "proxy.profile.media_toggle",
            "ssl.http-only",
            "wp.multisite_hint",
            "wp.mailer_prompt",
            "wp.turnstile_prompt",
            "wp.backup_retention",
            "jellyfin.direct_play_warning",
            "preset.vaultwarden_hint",
            "preset.uptime_kuma_hint",
            "preset.ghost_hint",
            "preset.umami_hint",
            "preset.loopback_warning",
        ] {
            let values = [Lang::En, Lang::Ja, Lang::Zh].map(|lang| I18n::new(lang).t(key));
            assert!(values
                .iter()
                .all(|value| *value != "Unavailable" && !value.contains("???")));
            assert!(values[0] != values[1] && values[0] != values[2]);
        }
    }

    #[test]
    fn unknown_key_fallback_is_language_neutral() {
        for lang in [Lang::En, Lang::Ja, Lang::Zh] {
            assert_eq!(I18n::new(lang).t("unknown.key"), "Unavailable");
        }
    }

    #[test]
    fn default_language_is_english() {
        let i18n = I18n::default();
        assert_eq!(i18n.lang(), Lang::En);
        assert_eq!(i18n.t("cli.plan_header"), "Change preview");
    }

    #[test]
    fn self_update_prompts_are_localized_in_all_languages() {
        let en = I18n::new(Lang::En);
        let ja = I18n::new(Lang::Ja);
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
            assert_ne!(en.t(key), "Unavailable");
            assert_ne!(ja.t(key), "Unavailable");
            assert_ne!(zh.t(key), "Unavailable");
            assert_ne!(en.t(key), ja.t(key));
            assert_ne!(en.t(key), zh.t(key));
        }
    }

    #[test]
    fn parses_languages() {
        assert_eq!(Lang::parse("en").unwrap(), Lang::En);
        assert_eq!(Lang::parse("JA").unwrap(), Lang::Ja);
        assert_eq!(Lang::parse("ZH").unwrap(), Lang::Zh);
        assert_eq!(Lang::En.code(), "en");
        assert_eq!(Lang::Ja.code(), "ja");
        assert_eq!(Lang::Zh.code(), "zh");
        assert!(Lang::parse("fr").is_err());
    }

    #[test]
    fn toggle_switches_language() {
        let mut i18n = I18n::new(Lang::En);
        assert_eq!(i18n.toggle(), Lang::Ja);
        assert_eq!(i18n.toggle(), Lang::Zh);
        assert_eq!(i18n.toggle(), Lang::En);
    }

    #[test]
    fn category_names_are_localized() {
        let en = I18n::new(Lang::En);
        let ja = I18n::new(Lang::Ja);
        let zh = I18n::new(Lang::Zh);
        for category in tuxup_catalog::builtin().categories {
            let id = category.id;

            let en_name = en.category_name(&id);
            let ja_name = ja.category_name(&id);
            let zh_name = zh.category_name(&id);
            assert_ne!(en_name, "Unavailable");
            assert_ne!(ja_name, "Unavailable");
            assert_ne!(zh_name, "Unavailable");
            assert!(!en_name.is_empty());
            assert!(!zh_name.is_empty());
            if id != "web" {
                assert_ne!(en_name, ja_name);
            }
            assert_ne!(en_name, zh_name);
        }
    }

    #[test]
    fn every_declared_ui_key_has_non_placeholder_text_in_all_languages() {
        let source = include_str!("lib.rs");
        for line in source.lines() {
            let Some(rest) = line.trim().strip_prefix("(En, \"") else {
                continue;
            };
            let Some((key, _)) = rest.split_once('"') else {
                continue;
            };
            for lang in [Lang::En, Lang::Ja, Lang::Zh] {
                if key != "tui.unavailable" {
                    assert_ne!(I18n::new(lang).t(key), "Unavailable", "{lang:?} {key}");
                }
            }
        }
    }

    #[test]
    fn guarded_preset_keys_have_full_locale_parity_without_placeholder_text() {
        let keys = [
            "preset.adguard_home_warning",
            "preset.n8n_warning",
            "preset.halo_warning",
            "preset.immich_warning",
            "preset.large_upload_hint",
            "preset.machine_learning_toggle",
            "preset.machine_learning_enabled",
            "preset.machine_learning_disabled",
        ];
        for key in keys {
            let values = [Lang::En, Lang::Ja, Lang::Zh].map(|lang| I18n::new(lang).t(key));
            for value in values {
                assert_ne!(value, "Unavailable", "missing {key}");
                assert!(!value.contains("???"), "placeholder found for {key}");
            }
        }
    }

    #[test]
    fn language_never_hides_apps() {
        let catalog = builtin();
        let en_ids: Vec<String> = visible_apps(&catalog, Lang::En)
            .into_iter()
            .map(|app| app.id.clone())
            .collect();
        let ja_ids: Vec<String> = visible_apps(&catalog, Lang::Ja)
            .into_iter()
            .map(|app| app.id.clone())
            .collect();
        let zh_ids: Vec<String> = visible_apps(&catalog, Lang::Zh)
            .into_iter()
            .map(|app| app.id.clone())
            .collect();
        assert_eq!(en_ids, ja_ids);
        assert_eq!(en_ids, zh_ids);
        assert_eq!(en_ids.len(), catalog.apps.len());
    }
}
