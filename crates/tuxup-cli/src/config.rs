use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tuxup_i18n::Lang;

#[derive(Serialize, Deserialize)]
struct UserConfig {
    lang: Lang,
}

pub fn config_path() -> Option<PathBuf> {
    config_path_from(
        std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()),
        std::env::var_os("HOME"),
    )
}

fn config_path_from(
    xdg: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    xdg.map(PathBuf::from)
        .or_else(|| home.map(|value| PathBuf::from(value).join(".config")))
        .map(|root| root.join("tuxup/config.toml"))
}

pub fn read_lang(path: &Path) -> Lang {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| toml::from_str::<UserConfig>(&text).ok())
        .map(|config| config.lang)
        .unwrap_or(Lang::En)
}

pub fn saved_lang() -> Lang {
    config_path().map_or(Lang::En, |path| read_lang(&path))
}

pub fn has_saved_lang() -> bool {
    config_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| toml::from_str::<UserConfig>(&text).ok())
        .is_some()
}

pub fn write_lang(path: &Path, lang: Lang) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "config path has no parent",
        )
    })?;
    fs::create_dir_all(parent)?;
    let temporary = path.with_extension(format!("toml.{}.tmp", std::process::id()));
    let contents = format!("lang = \"{}\"\n", lang.code());
    fs::write(&temporary, contents)?;
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

#[cfg(not(test))]
pub fn save_lang(lang: Lang) {
    if let Some(path) = config_path() {
        let _ = write_lang(&path, lang);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        std::env::temp_dir().join(format!(
            "tuxup-config-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ))
    }

    #[test]
    fn round_trip_languages_and_create_directories_atomically() {
        let path = temp_dir("roundtrip").join("nested/tuxup/config.toml");
        assert_eq!(read_lang(&path), Lang::En);
        write_lang(&path, Lang::Ja).unwrap();
        assert_eq!(read_lang(&path), Lang::Ja);
        write_lang(&path, Lang::Zh).unwrap();
        assert_eq!(read_lang(&path), Lang::Zh);
        write_lang(&path, Lang::En).unwrap();
        assert_eq!(read_lang(&path), Lang::En);
        assert_eq!(fs::read_to_string(&path).unwrap(), "lang = \"en\"\n");
        let _ = fs::remove_dir_all(path.ancestors().nth(3).unwrap());
    }

    #[test]
    fn xdg_precedes_home_and_home_is_fallback() {
        let xdg = config_path_from(Some("/tmp/xdg-test".into()), Some("/tmp/home-test".into()));
        assert_eq!(
            xdg.unwrap(),
            PathBuf::from("/tmp/xdg-test/tuxup/config.toml")
        );
        let home = config_path_from(None, Some("/tmp/home-test".into()));
        assert_eq!(
            home.unwrap(),
            PathBuf::from("/tmp/home-test/.config/tuxup/config.toml")
        );
        assert!(config_path_from(None, None).is_none());
    }

    #[test]
    fn corrupt_or_unreadable_config_falls_back_to_english() {
        let path = temp_dir("corrupt").join("config.toml");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "lang = [broken").unwrap();
        assert_eq!(read_lang(&path), Lang::En);
        assert_eq!(read_lang(&path.with_extension("missing")), Lang::En);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
