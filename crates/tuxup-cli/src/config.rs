use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tuxup_i18n::Lang;

#[derive(Serialize, Deserialize)]
struct UserConfig {
    lang: Lang,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WordPressUserConfig {
    pub mailer_provider: Option<String>,
    pub mailer_endpoint: Option<String>,
    pub mailer_api_key: Option<String>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_user: Option<String>,
    pub smtp_password: Option<String>,
    pub smtp_encryption: Option<String>,
    pub turnstile_site_key: Option<String>,
    pub turnstile_secret_key: Option<String>,
    pub turnstile_verify_endpoint: Option<String>,
    pub backup_retention_days: u32,
}

pub fn wordpress_config_path() -> Option<PathBuf> {
    config_path().and_then(|path| path.parent().map(|parent| parent.join("wordpress.toml")))
}

pub fn write_wordpress_config(path: &Path, config: &WordPressUserConfig) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "config path has no parent",
        )
    })?;
    fs::create_dir_all(parent)?;
    let temp = path.with_extension(format!("toml.{}.tmp", std::process::id()));
    let contents = toml::to_string(config)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    use std::io::Write as _;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    drop(file);
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

pub fn persist_wordpress_config(
    path: &Path,
    config: &WordPressUserConfig,
    dry_run: bool,
) -> std::io::Result<()> {
    if dry_run {
        return Ok(());
    }
    write_wordpress_config(path, config)
}

pub fn read_wordpress_config(path: &Path) -> WordPressUserConfig {
    fs::read_to_string(path)
        .ok()
        .and_then(|contents| toml::from_str(&contents).ok())
        .unwrap_or_default()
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
    fn wordpress_config_persists_atomically_with_private_permissions() {
        let path = temp_dir("wordpress").join("nested/wordpress.toml");
        let config = WordPressUserConfig {
            mailer_provider: Some("api".into()),
            mailer_endpoint: Some("https://mailer.invalid/send".into()),
            mailer_api_key: Some("valid-key_123".into()),
            turnstile_site_key: Some("site-key".into()),
            turnstile_secret_key: Some("secret-key".into()),
            backup_retention_days: 7,
            ..Default::default()
        };
        write_wordpress_config(&path, &config).unwrap();
        assert_eq!(read_wordpress_config(&path), config);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn wordpress_dry_run_does_not_create_or_modify_config() {
        let path = temp_dir("wordpress-dry-run").join("wordpress.toml");
        let config = WordPressUserConfig {
            mailer_api_key: Some("hidden-value".into()),
            ..Default::default()
        };
        persist_wordpress_config(&path, &config, true).unwrap();
        assert!(!path.exists());
        persist_wordpress_config(&path, &config, false).unwrap();
        let before = fs::read(&path).unwrap();
        persist_wordpress_config(&path, &WordPressUserConfig::default(), true).unwrap();
        assert_eq!(fs::read(&path).unwrap(), before);
        let _ = fs::remove_dir_all(path.parent().unwrap());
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
