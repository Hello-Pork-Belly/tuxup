use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "tuxup-cli-it-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tuxup"))
            .args(args)
            .env("HOME", self.0.join("home"))
            .env("XDG_CONFIG_HOME", self.0.join("xdg"))
            .env("NO_COLOR", "1")
            .output()
            .unwrap()
    }
    fn config(&self, text: &str) {
        let path = self.0.join("xdg/tuxup/config.toml");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}
fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn binary_read_only_surface_and_json_commands_work_offline() {
    let s = Sandbox::new();
    let help = s.run(&["--help"]);
    assert!(help.status.success());
    assert!(stdout(&help).contains("beginner-friendly Rust TUI and CLI"));
    for args in [&["--version"][..], &["list"], &["status", "--json"]] {
        let out = s.run(args);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
    }
    let doctor = s.run(&["doctor", "--json"]);
    assert!(!doctor.stdout.is_empty());
    let _: serde_json::Value = serde_json::from_slice(&doctor.stdout).unwrap();
    let list = s.run(&["list", "--json"]);
    assert!(list.status.success(), "{}", stderr(&list));
    let parsed: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert!(parsed.is_array() || parsed.is_object());
    for args in [
        &["logs", "unknown-app"][..],
        &["logs", "jellyfin", "--tail", "0"],
        &["logs", "jellyfin", "--tail", "1001"],
    ] {
        assert!(!s.run(args).status.success(), "accepted {args:?}");
    }
}

#[test]
fn language_precedence_and_corrupt_config_fall_back_to_english() {
    let s = Sandbox::new();
    s.config("lang = \"zh\"\n");
    let saved = s.run(&["list", "--json"]);
    let saved_json: serde_json::Value = serde_json::from_slice(&saved.stdout).unwrap();
    assert_eq!(saved_json["language"], "zh");
    let explicit = s.run(&["--lang", "en", "list", "--json"]);
    let explicit_json: serde_json::Value = serde_json::from_slice(&explicit.stdout).unwrap();
    assert_eq!(explicit_json["language"], "en");
    s.config("lang = [broken\n");
    let corrupt = s.run(&["list", "--json"]);
    let corrupt_json: serde_json::Value = serde_json::from_slice(&corrupt.stdout).unwrap();
    assert_eq!(corrupt_json["language"], "en");
}

#[test]
fn beginner_error_hints_are_present() {
    let s = Sandbox::new();
    let unknown = s.run(&["info", "no-such-app"]);
    assert!(!unknown.status.success());
    assert!(format!("{}{}", stdout(&unknown), stderr(&unknown)).contains("tuxup list"));
    // Confirmation-hint formatting is covered by the CLI unit suite; reaching it
    // through the binary requires a supported Linux host, which is not portable.
}
