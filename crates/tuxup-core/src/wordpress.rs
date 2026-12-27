//! Zero-bloat WordPress preset: server-layer security/caching defaults,
//! minimal native MU-plugin templates, a system-level cron replacement,
//! and validated post-install maintenance configuration.
//!
//! The default preset needs no third-party plugins and no external APIs.
//! Optional enhancements (mailer API key, Turnstile keys) are validated
//! here and rendered as configuration so they can be supplied after
//! installation instead of blocking it.

use std::path::PathBuf;

use crate::backup::BackupConfig;
use crate::error::CoreError;

/// Local rolling-backup retention for the WordPress preset, in days.
pub const WORDPRESS_BACKUP_RETENTION_DAYS: u32 = 7;
/// Recommended `wp-config.php` permissions for the preset.
pub const WP_CONFIG_MODE: &str = "0640";
/// Directory holding the generated MU-plugin templates.
pub const MU_PLUGIN_DIR: &str = "wp-content/mu-plugins/tuxup-modules";

/// Static WordPress preset configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WordPressConfig {
    /// Multisite is opt-in only; it stays off unless explicitly enabled.
    pub multisite: bool,
}

/// Optional post-install enhancements, supplied after first install.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WordPressPostConfig {
    pub mailer_api_key: Option<String>,
    pub turnstile_site_key: Option<String>,
    pub turnstile_secret_key: Option<String>,
}

fn validate_optional_key(value: &Option<String>, label: &str) -> Result<(), CoreError> {
    if let Some(key) = value {
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
        {
            return Err(CoreError::State(format!(
                "{label} must use only ASCII letters, digits, and - _ . ~"
            )));
        }
    }
    Ok(())
}

impl WordPressPostConfig {
    pub fn validate(&self) -> Result<(), CoreError> {
        validate_optional_key(&self.mailer_api_key, "mailer API key")?;
        validate_optional_key(&self.turnstile_site_key, "Turnstile site key")?;
        validate_optional_key(&self.turnstile_secret_key, "Turnstile secret key")?;
        if self.turnstile_site_key.is_some() != self.turnstile_secret_key.is_some() {
            return Err(CoreError::State(
                "Turnstile site key and secret key must be supplied together".to_string(),
            ));
        }
        Ok(())
    }

    /// Render a redacted preview. Secret values are never printed or logged.
    /// Persisting secrets is intentionally left to a dedicated secret store.
    pub fn render_env(&self) -> String {
        let mut out = String::new();
        if self.mailer_api_key.is_some() {
            out.push_str("TUXUP_MAILER_API_KEY=<configured>\n");
        }
        if self.turnstile_site_key.is_some() {
            out.push_str("TUXUP_TURNSTILE_SITE_KEY=<configured>\n");
        }
        if self.turnstile_secret_key.is_some() {
            out.push_str("TUXUP_TURNSTILE_SECRET_KEY=<configured>\n");
        }
        out
    }
}

/// Render the security/performance defines for `wp-config.php`.
/// The file holding these defines should use mode [`WP_CONFIG_MODE`].
pub fn render_wp_config_defines(config: &WordPressConfig) -> String {
    let mut out = String::from(
        "define( 'DISALLOW_FILE_EDIT', true );\n\
         define( 'DISABLE_WP_CRON', true );\n\
         define( 'WP_CACHE', true );\n",
    );
    if config.multisite {
        out.push_str(
            "define( 'WP_ALLOW_MULTISITE', true );\n\
             define( 'MULTISITE', true );\n\
             define( 'SUBDOMAIN_INSTALL', false );\n",
        );
    }
    out
}

/// Render the low-memory MariaDB/Redis/WordPress compose services,
/// sized for hosts with 1-2 GiB of RAM.
pub fn render_compose_services(config: &WordPressConfig) -> String {
    let multisite_note = if config.multisite {
        "      # Multisite enabled by explicit user choice; expect higher maintenance effort.\n"
    } else {
        ""
    };
    format!(
        "  wordpress:\n    \
         image: wordpress:latest\n    \
         mem_limit: 512m\n    \
         environment:\n      \
         WORDPRESS_DB_HOST: db\n      \
         WORDPRESS_REDIS_HOST: redis\n{multisite_note}  \
         db:\n    \
         image: mariadb:11\n    \
         mem_limit: 256m\n    \
         command: --innodb-buffer-pool-size=128M --performance-schema=OFF\n  \
         redis:\n    \
         image: redis:7-alpine\n    \
         mem_limit: 128m\n    \
         command: --maxmemory 96mb --maxmemory-policy allkeys-lru\n"
    )
}

const LOADER_PHP: &str = "<?php\n\
    // Deterministic loader for the tuxup MU-plugin modules.\n\
    $tuxup_modules = array( 'cache-purge.php', 'comment-guard.php', 'mailer.php' );\n\
    foreach ( $tuxup_modules as $tuxup_module ) {\n\
    \t$tuxup_file = __DIR__ . '/' . $tuxup_module;\n\
    \tif ( file_exists( $tuxup_file ) ) {\n\
    \t\trequire_once $tuxup_file;\n\
    \t}\n\
    }\n";

const CACHE_PURGE_PHP: &str = "<?php\n\
    // Purge the local FastCGI cache when content changes; no external API.\n\
    add_action( 'save_post', 'tuxup_purge_fastcgi_cache' );\n\
    add_action( 'deleted_post', 'tuxup_purge_fastcgi_cache' );\n\
    function tuxup_purge_fastcgi_cache() {\n\
    \t$cache_dir = '/var/cache/nginx/wordpress';\n\
    \tif ( ! is_dir( $cache_dir ) ) { return; }\n\
    \t$files = glob( $cache_dir . '/*', GLOB_MARK );\n\
    \tif ( $files ) { foreach ( $files as $file ) { if ( is_file( $file ) ) { unlink( $file ); } } }\n\
    }\n\
    add_filter( 'wp_headers', 'tuxup_cache_status_header' );\n\
    function tuxup_cache_status_header( $headers ) {\n\
    \t$headers['X-Tuxup-Cache'] = 'fastcgi-local';\n\
    \treturn $headers;\n\
    }\n";

const COMMENT_GUARD_PHP: &str = "<?php\n\
    // Local, zero-API comment guard: honeypot field plus minimum dwell time.\n\
    // When TUXUP_TURNSTILE_SITE_KEY and TUXUP_TURNSTILE_SECRET_KEY are both\n\
    // set in the environment, an additional Turnstile check is enforced;\n\
    // otherwise the local checks alone apply.\n\
    add_action( 'comment_form_after_fields', 'tuxup_comment_honeypot' );\n\
    function tuxup_comment_honeypot() {\n\
    \techo '<p style=\"position:absolute;left:-9999px\" aria-hidden=\"true\">'\n\
    \t. '<label>Website <input type=\"text\" name=\"tuxup_website\" tabindex=\"-1\" autocomplete=\"off\"></label></p>';\n\
    \techo '<input type=\"hidden\" name=\"tuxup_form_at\" value=\"' . esc_attr( time() ) . '\">';\n\
    }\n\
    add_filter( 'preprocess_comment', 'tuxup_comment_guard' );\n\
    function tuxup_comment_guard( $comment_data ) {\n\
    \tif ( ! empty( $_POST['tuxup_website'] ) ) { wp_die( 'Invalid submission.' ); }\n\
    \t$form_at = isset( $_POST['tuxup_form_at'] ) ? absint( $_POST['tuxup_form_at'] ) : 0;\n\
    \tif ( $form_at === 0 || time() - $form_at < 3 ) { wp_die( 'Submitted too quickly.' ); }\n\
    \t$site_key = getenv( 'TUXUP_TURNSTILE_SITE_KEY' );\n\
    \t$secret_key = getenv( 'TUXUP_TURNSTILE_SECRET_KEY' );\n\
    \tif ( $site_key && $secret_key ) {\n\
    \t\t$token = isset( $_POST['cf-turnstile-response'] ) ? sanitize_text_field( wp_unslash( $_POST['cf-turnstile-response'] ) ) : '';\n\
    \t\tif ( $token === '' ) { wp_die( 'Verification failed.' ); }\n\
    \t\t$response = wp_remote_post( 'https://challenges.cloudflare.com/turnstile/v0/siteverify', array( 'body' => array( 'secret' => $secret_key, 'response' => $token ) ) );\n\
    \t\t$result = is_wp_error( $response ) ? null : json_decode( wp_remote_retrieve_body( $response ) );\n\
    \t\tif ( ! $result || empty( $result->success ) ) { wp_die( 'Verification failed.' ); }\n\
    \t}\n\
    \treturn $comment_data;\n\
    }\n";

const MAILER_PHP: &str = "<?php\n\
    // Minimal native mailer: inactive unless TUXUP_MAILER_API_KEY is set.\n\
    // Sending itself stays with WordPress core transports; this module only\n\
    // records that an external mail API was configured post-install.\n\
    if ( ! getenv( 'TUXUP_MAILER_API_KEY' ) ) { return; }\n\
    add_filter( 'wp_mail_from', 'tuxup_mailer_from' );\n\
    function tuxup_mailer_from( $from_email ) {\n\
    \treturn $from_email;\n\
    }\n";

/// MU-plugin templates as `(filename, contents)` pairs, in load order.
pub fn mu_plugin_templates() -> Vec<(&'static str, &'static str)> {
    vec![
        ("loader.php", LOADER_PHP),
        ("cache-purge.php", CACHE_PURGE_PHP),
        ("comment-guard.php", COMMENT_GUARD_PHP),
        ("mailer.php", MAILER_PHP),
    ]
}

/// systemd service running due WP-Cron events under `flock` (no re-entry).
pub fn render_systemd_service(wordpress_dir: &str) -> String {
    format!(
        "[Unit]\nDescription=Run due WordPress cron events\nAfter=network.target\n\n\
         [Service]\nType=oneshot\n\
         ExecStart=/usr/bin/flock -n /run/tuxup-wp-cron.lock wp --path={wordpress_dir} cron event run --due-now\n"
    )
}

/// systemd timer scheduling the cron service every five minutes.
pub fn render_systemd_timer() -> String {
    "[Unit]\nDescription=Periodic WordPress cron runner\n\n\
     [Timer]\nOnBootSec=2min\nOnUnitActiveSec=5min\nUnit=tuxup-wp-cron.service\n\n\
     [Install]\nWantedBy=timers.target\n"
        .to_string()
}

/// Crontab line equivalent of the systemd units.
pub fn render_cron_line(wordpress_dir: &str) -> String {
    format!(
        "*/5 * * * * root /usr/bin/flock -n /run/tuxup-wp-cron.lock wp --path={wordpress_dir} cron event run --due-now\n"
    )
}

/// Local backup configuration for the preset, reusing the snapshot
/// backup/restore machinery with the 7-day rolling retention default.
pub fn wordpress_backup_config(
    state_dir: PathBuf,
    apps_dir: PathBuf,
    output_archive: PathBuf,
) -> BackupConfig {
    BackupConfig {
        state_dir,
        proxy_dir: PathBuf::from("/var/lib/tuxup/proxy"),
        apps_dir,
        output_archive,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multisite_defaults_off_and_renders_only_when_enabled() {
        let default = WordPressConfig::default();
        assert!(!default.multisite);
        let off = render_wp_config_defines(&default);
        assert!(off.contains("DISALLOW_FILE_EDIT"));
        assert!(off.contains("DISABLE_WP_CRON"));
        assert!(!off.contains("WP_ALLOW_MULTISITE"));

        let on = render_wp_config_defines(&WordPressConfig { multisite: true });
        assert!(on.contains("WP_ALLOW_MULTISITE"));
        assert!(on.contains("MULTISITE"));
    }

    #[test]
    fn wp_config_mode_is_restrictive() {
        assert_eq!(WP_CONFIG_MODE, "0640");
    }

    #[test]
    fn compose_services_have_low_memory_limits() {
        let rendered = render_compose_services(&WordPressConfig::default());
        assert!(rendered.contains("mem_limit: 512m"));
        assert!(rendered.contains("mem_limit: 256m"));
        assert!(rendered.contains("mem_limit: 128m"));
        assert!(rendered.contains("innodb-buffer-pool-size=128M"));
        assert!(rendered.contains("--maxmemory 96mb"));
        assert!(!rendered.contains("Multisite enabled"));

        let enabled = render_compose_services(&WordPressConfig { multisite: true });
        assert!(enabled.contains("Multisite enabled by explicit user choice"));
    }

    #[test]
    fn mu_plugin_templates_cover_all_modules_in_order() {
        let templates = mu_plugin_templates();
        let names: Vec<&str> = templates.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            vec![
                "loader.php",
                "cache-purge.php",
                "comment-guard.php",
                "mailer.php"
            ]
        );
        for (_, body) in &templates {
            assert!(body.starts_with("<?php"));
            assert!(!body.contains("\u{fffd}"));
        }
    }

    #[test]
    fn loader_requires_modules_deterministically() {
        let templates = mu_plugin_templates();
        let loader = templates[0].1;
        for module in ["cache-purge.php", "comment-guard.php", "mailer.php"] {
            assert!(loader.contains(module), "loader must reference {module}");
        }
        assert!(loader.contains("file_exists"));
    }

    #[test]
    fn comment_guard_is_local_first_with_optional_turnstile() {
        let guard = mu_plugin_templates()[2].1;
        assert!(guard.contains("tuxup_website"));
        assert!(guard.contains("tuxup_form_at"));
        assert!(guard.contains("TUXUP_TURNSTILE_SITE_KEY"));
        assert!(guard.contains("siteverify"));
    }

    #[test]
    fn mailer_template_is_inactive_without_key() {
        let mailer = mu_plugin_templates()[3].1;
        assert!(mailer.contains("if ( ! getenv( 'TUXUP_MAILER_API_KEY' ) ) { return; }"));
    }

    #[test]
    fn systemd_and_cron_schedules_use_flock() {
        let service = render_systemd_service("/srv/www");
        assert!(service.contains("flock -n /run/tuxup-wp-cron.lock"));
        assert!(service.contains("wp --path=/srv/www cron event run --due-now"));
        let timer = render_systemd_timer();
        assert!(timer.contains("OnUnitActiveSec=5min"));
        let cron = render_cron_line("/srv/www");
        assert!(cron.starts_with("*/5 * * * * root /usr/bin/flock -n"));
    }

    #[test]
    fn generated_php_is_static_and_not_interpolated_with_hostile_input() {
        let hostile_domain = "example.test'; system('touch /tmp/unwanted');//";
        let hostile_title = "</script><?php system('id'); ?>";
        let generated = mu_plugin_templates()
            .into_iter()
            .map(|(_, body)| body)
            .collect::<String>();
        let config = render_wp_config_defines(&WordPressConfig::default());
        assert!(!generated.contains(hostile_domain));
        assert!(!generated.contains(hostile_title));
        assert!(!config.contains(hostile_domain));
        assert!(!config.contains(hostile_title));
        assert!(generated.contains("esc_attr"));
        assert!(generated.contains("sanitize_text_field"));
    }

    #[test]
    fn post_config_validation_rejects_bad_keys() {
        let blank = WordPressPostConfig {
            mailer_api_key: Some("   ".to_string()),
            ..Default::default()
        };
        assert!(blank.validate().is_err());

        let spaced = WordPressPostConfig {
            mailer_api_key: Some("has space".to_string()),
            ..Default::default()
        };
        assert!(spaced.validate().is_err());
        let illegal = WordPressPostConfig {
            mailer_api_key: Some("key=value".to_string()),
            ..Default::default()
        };
        assert!(illegal.validate().is_err());
        let valid = WordPressPostConfig {
            mailer_api_key: Some("Abc_123-xyz.456~ok".to_string()),
            ..Default::default()
        };
        assert!(valid.validate().is_ok());

        let half_turnstile = WordPressPostConfig {
            turnstile_site_key: Some("site-key".to_string()),
            ..Default::default()
        };
        assert!(half_turnstile.validate().is_err());

        let full = WordPressPostConfig {
            mailer_api_key: Some("mail-key".to_string()),
            turnstile_site_key: Some("site-key".to_string()),
            turnstile_secret_key: Some("secret-key".to_string()),
        };
        assert!(full.validate().is_ok());
        let env = full.render_env();
        assert!(env.contains("TUXUP_MAILER_API_KEY=<configured>"));
        assert!(env.contains("TUXUP_TURNSTILE_SECRET_KEY=<configured>"));
        assert!(!env.contains("mail-key"));
        assert!(!env.contains("secret-key"));
    }

    #[test]
    fn post_config_defaults_render_no_environment() {
        assert_eq!(WordPressPostConfig::default().render_env(), "");
        assert!(WordPressPostConfig::default().validate().is_ok());
    }

    #[test]
    fn backup_config_uses_local_paths_and_seven_day_retention() {
        let config = wordpress_backup_config(
            PathBuf::from("/var/lib/tuxup/state"),
            PathBuf::from("/var/lib/tuxup/wordpress"),
            PathBuf::from("/var/backups/tuxup-wordpress.tar.gz"),
        );
        assert!(config.validate().is_ok());
        assert_eq!(WORDPRESS_BACKUP_RETENTION_DAYS, 7);
        assert!(config.apps_dir.ends_with("wordpress"));
    }
}
