//! WordPress preset templates and optional post-install configuration.

use std::path::PathBuf;

use crate::backup::BackupConfig;
use crate::error::CoreError;

pub const WORDPRESS_BACKUP_RETENTION_DAYS: u32 = 7;
pub const WP_CONFIG_MODE: &str = "0640";
pub const MU_PLUGIN_DIR: &str = "wp-content/mu-plugins/tuxup-modules";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordPressConfig {
    pub multisite: bool,
    pub domain: Option<String>,
    pub backup_retention_days: u32,
}

impl Default for WordPressConfig {
    fn default() -> Self {
        Self {
            multisite: false,
            domain: None,
            backup_retention_days: WORDPRESS_BACKUP_RETENTION_DAYS,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WordPressPostConfig {
    pub mailer_api_key: Option<String>,
    pub mailer_endpoint: Option<String>,
    pub mailer_provider: Option<String>,
    pub turnstile_site_key: Option<String>,
    pub turnstile_secret_key: Option<String>,
    pub turnstile_verify_endpoint: Option<String>,
    pub backup_retention_days: u32,
}

fn validate_key(value: &Option<String>, label: &str) -> Result<(), CoreError> {
    if let Some(value) = value {
        if value.is_empty()
            || !value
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
        validate_key(&self.mailer_api_key, "mailer API key")?;
        validate_key(&self.turnstile_site_key, "Turnstile site key")?;
        validate_key(&self.turnstile_secret_key, "Turnstile secret key")?;
        if self.turnstile_site_key.is_some() != self.turnstile_secret_key.is_some() {
            return Err(CoreError::State(
                "Turnstile site key and secret key must be supplied together".into(),
            ));
        }
        if [
            self.mailer_endpoint.as_ref(),
            self.turnstile_verify_endpoint.as_ref(),
        ]
        .into_iter()
        .flatten()
        .any(|s| {
            !s.starts_with("https://")
                || s.chars().any(char::is_whitespace)
                || s.contains(['\n', '\r', '\0'])
        }) {
            return Err(CoreError::State(
                "mailer endpoint must be an HTTPS URL without whitespace".into(),
            ));
        }
        if self
            .mailer_provider
            .as_ref()
            .is_some_and(|s| !matches!(s.as_str(), "api" | "smtp"))
        {
            return Err(CoreError::State(
                "mailer provider must be api or smtp".into(),
            ));
        }
        if !(1..=365).contains(&self.backup_retention_days) && self.backup_retention_days != 0 {
            return Err(CoreError::State(
                "backup retention must be between 1 and 365 days".into(),
            ));
        }
        Ok(())
    }

    /// Masked output for CLI confirmation. No secret value is returned.
    pub fn render_env(&self) -> String {
        let mut out = String::new();
        for (key, value) in [
            ("TUXUP_MAILER_API_KEY", &self.mailer_api_key),
            ("TUXUP_TURNSTILE_SITE_KEY", &self.turnstile_site_key),
            ("TUXUP_TURNSTILE_SECRET_KEY", &self.turnstile_secret_key),
        ] {
            if value.is_some() {
                out.push_str(&format!("{key}=<configured>\n"));
            }
        }
        out
    }
}

pub fn render_wp_config_defines(config: &WordPressConfig) -> String {
    let mut out = String::from(
        "define( 'DISALLOW_FILE_EDIT', true );\n\
         define( 'DISABLE_WP_CRON', true );\n\
         define( 'WP_CACHE', true );\n",
    );
    if config.multisite {
        let domain = config.domain.as_deref().unwrap_or("example.invalid");
        let safe_domain: String = if domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        {
            domain.to_string()
        } else {
            "example.invalid".to_string()
        };
        out.push_str(&format!(
            "define( 'WP_ALLOW_MULTISITE', true );\n\
             define( 'MULTISITE', true );\n\
             define( 'SUBDOMAIN_INSTALL', false );\n\
             define( 'DOMAIN_CURRENT_SITE', '{safe_domain}' );\n\
             define( 'PATH_CURRENT_SITE', '/' );\n\
             define( 'SITE_ID_CURRENT_SITE', 1 );\n\
             define( 'BLOG_ID_CURRENT_SITE', 1 );\n"
        ));
    }
    out
}

pub fn render_compose_services(_config: &WordPressConfig) -> String {
    "services:\n  wordpress:\n    image: wordpress:php8.3-apache\n    restart: unless-stopped\n    mem_limit: 512m\n    ports: [\"8080:80\"]\n    environment:\n      WORDPRESS_DB_HOST: db\n      WORDPRESS_DB_NAME: wordpress\n      WORDPRESS_DB_USER: wordpress\n      WORDPRESS_DB_PASSWORD: ${WORDPRESS_DB_PASSWORD:?set WORDPRESS_DB_PASSWORD}\n      WORDPRESS_CONFIG_EXTRA: |\n        require '/var/www/html/wp-config-tuxup.php';\n    volumes:\n      - /var/lib/tuxup/wordpress/html:/var/www/html\n    depends_on: [db, redis]\n  db:\n    image: mariadb:11\n    restart: unless-stopped\n    mem_limit: 256m\n    command: --innodb-buffer-pool-size=128M --performance-schema=OFF\n    environment:\n      MARIADB_DATABASE: wordpress\n      MARIADB_USER: wordpress\n      MARIADB_PASSWORD: ${WORDPRESS_DB_PASSWORD:?set WORDPRESS_DB_PASSWORD}\n      MARIADB_ROOT_PASSWORD: ${MYSQL_ROOT_PASSWORD:?set MYSQL_ROOT_PASSWORD}\n    volumes:\n      - /var/lib/tuxup/wordpress/db:/var/lib/mysql\n  redis:\n    image: redis:7-alpine\n    restart: unless-stopped\n    mem_limit: 128m\n    command: redis-server --maxmemory 96mb --maxmemory-policy allkeys-lru\n".to_string()
}

const LOADER_PHP: &str = "<?php\n$tuxup_modules = array( 'cache-purge.php', 'comment-guard.php', 'mailer.php' );\nforeach ( $tuxup_modules as $tuxup_module ) { $tuxup_file = __DIR__ . '/' . $tuxup_module; if ( file_exists( $tuxup_file ) ) { require_once $tuxup_file; } }\n";
const CACHE_PURGE_PHP: &str = "<?php\nadd_action( 'save_post', 'tuxup_purge_fastcgi_cache' );\nadd_action( 'deleted_post', 'tuxup_purge_fastcgi_cache' );\nadd_action( 'post_updated', 'tuxup_purge_fastcgi_cache' );\nfunction tuxup_purge_fastcgi_cache() { $dir = '/var/cache/nginx/wordpress'; if ( ! is_dir( $dir ) ) { return; } foreach ( glob( $dir . '/*' ) ?: array() as $file ) { if ( is_file( $file ) ) { unlink( $file ); } } }\nadd_filter( 'wp_headers', function ( $headers ) { $headers['X-Tuxup-Cache'] = 'fastcgi-local'; return $headers; } );\nadd_filter( 'site_status_tests', function ( $tests ) { $tests['direct']['tuxup_fastcgi_cache'] = array( 'label' => 'Local FastCGI cache', 'test' => function () { return array( 'label' => 'Local FastCGI cache', 'status' => 'good', 'badge' => array( 'label' => 'Local', 'color' => 'blue' ), 'description' => '<p>Local cache is managed by the server.</p>', 'test' => 'tuxup_fastcgi_cache' ); } ); return $tests; } );\n";
const COMMENT_GUARD_PHP: &str = "<?php\nadd_action( 'comment_form_after_fields', function () { echo '<p style=\"position:absolute;left:-9999px\" aria-hidden=\"true\"><label>Website <input name=\"tuxup_website\" type=\"text\" tabindex=\"-1\" autocomplete=\"off\"></label></p>'; echo '<input type=\"hidden\" name=\"tuxup_form_at\" value=\"' . esc_attr( time() ) . '\">'; } );\nadd_filter( 'preprocess_comment', function ( $data ) { if ( ! empty( $_POST['tuxup_website'] ) ) { wp_die( 'Invalid submission.' ); } $at = isset( $_POST['tuxup_form_at'] ) ? absint( $_POST['tuxup_form_at'] ) : 0; if ( ! $at || time() - $at < 3 ) { wp_die( 'Submitted too quickly.' ); } $site = getenv( 'TUXUP_TURNSTILE_SITE_KEY' ); $secret = getenv( 'TUXUP_TURNSTILE_SECRET_KEY' ); $endpoint = getenv( 'TUXUP_TURNSTILE_VERIFY_ENDPOINT' ); if ( $site && $secret && $endpoint ) { $token = isset( $_POST['cf-turnstile-response'] ) ? sanitize_text_field( wp_unslash( $_POST['cf-turnstile-response'] ) ) : ''; $response = wp_remote_post( esc_url_raw( $endpoint ), array( 'body' => array( 'secret' => $secret, 'response' => $token ) ) ); $body = is_wp_error( $response ) ? null : json_decode( wp_remote_retrieve_body( $response ) ); if ( ! $body || empty( $body->success ) ) { wp_die( 'Verification failed.' ); } } return $data; } );\n";
const MAILER_PHP: &str = "<?php\n$provider = getenv( 'TUXUP_MAILER_PROVIDER' );\nif ( ! in_array( $provider, array( 'api', 'smtp' ), true ) ) { return; }\nif ( $provider === 'api' && getenv( 'TUXUP_MAILER_ENDPOINT' ) && getenv( 'TUXUP_MAILER_API_KEY' ) ) {\n add_filter( 'pre_wp_mail', function ( $return, $atts ) { $endpoint = esc_url_raw( getenv( 'TUXUP_MAILER_ENDPOINT' ) ); if ( ! $endpoint || strpos( $endpoint, 'https://' ) !== 0 ) { return false; } $response = wp_remote_post( $endpoint, array( 'headers' => array( 'Authorization' => 'Bearer ' . sanitize_text_field( getenv( 'TUXUP_MAILER_API_KEY' ) ), 'Content-Type' => 'application/json' ), 'body' => wp_json_encode( array( 'to' => $atts['to'], 'subject' => sanitize_text_field( $atts['subject'] ), 'message' => wp_kses_post( $atts['message'] ), 'headers' => $atts['headers'] ) ), 'timeout' => 15 ) ); return ! is_wp_error( $response ) && (int) wp_remote_retrieve_response_code( $response ) < 400; }, 10, 2 );\n}\nif ( $provider === 'smtp' ) { add_action( 'phpmailer_init', function ( $mailer ) { $host = getenv( 'TUXUP_SMTP_HOST' ); if ( ! $host ) { return; } $mailer->isSMTP(); $mailer->Host = sanitize_text_field( $host ); $mailer->Port = absint( getenv( 'TUXUP_SMTP_PORT' ) ) ?: 587; $mailer->SMTPAuth = (bool) getenv( 'TUXUP_SMTP_USER' ); $mailer->Username = sanitize_text_field( getenv( 'TUXUP_SMTP_USER' ) ); $mailer->Password = getenv( 'TUXUP_SMTP_PASSWORD' ); $encryption = sanitize_text_field( getenv( 'TUXUP_SMTP_ENCRYPTION' ) ); $mailer->SMTPSecure = $encryption === 'none' ? '' : $encryption; }, 10, 1 ); }\n";

pub fn mu_plugin_templates() -> Vec<(&'static str, &'static str)> {
    vec![
        ("loader.php", LOADER_PHP),
        ("cache-purge.php", CACHE_PURGE_PHP),
        ("comment-guard.php", COMMENT_GUARD_PHP),
        ("mailer.php", MAILER_PHP),
    ]
}

pub fn render_systemd_service(compose_dir: &str) -> String {
    format!("[Unit]\nDescription=Run due WordPress cron events\nAfter=network.target docker.service\n\n[Service]\nType=oneshot\nExecStart=/usr/bin/flock -n /run/tuxup-wp-cron.lock /usr/bin/docker compose -f {compose_dir}/docker-compose.yml exec -T wordpress wp cron event run --due-now\n")
}
pub fn render_systemd_timer() -> String {
    "[Unit]\nDescription=Periodic WordPress cron runner\n\n[Timer]\nOnBootSec=2min\nOnUnitActiveSec=5min\nUnit=tuxup-wp-cron.service\n\n[Install]\nWantedBy=timers.target\n".into()
}
pub fn render_cron_line(compose_dir: &str) -> String {
    format!("*/5 * * * * root /usr/bin/flock -n /run/tuxup-wp-cron.lock /usr/bin/docker compose -f {compose_dir}/docker-compose.yml exec -T wordpress wp cron event run --due-now\n")
}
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
        retention_days: WORDPRESS_BACKUP_RETENTION_DAYS,
        rolling_archive: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multisite_defaults_off_and_renders_when_enabled() {
        let off = render_wp_config_defines(&WordPressConfig::default());
        assert!(off.contains("DISALLOW_FILE_EDIT") && off.contains("DISABLE_WP_CRON"));
        assert!(!off.contains("WP_ALLOW_MULTISITE"));
        let on = render_wp_config_defines(&WordPressConfig {
            multisite: true,
            domain: Some("site.example".into()),
            ..Default::default()
        });
        for key in [
            "WP_ALLOW_MULTISITE",
            "MULTISITE",
            "SUBDOMAIN_INSTALL",
            "DOMAIN_CURRENT_SITE",
            "PATH_CURRENT_SITE",
            "SITE_ID_CURRENT_SITE",
            "BLOG_ID_CURRENT_SITE",
        ] {
            assert!(on.contains(key));
        }
        assert!(on.contains("site.example"));
    }
    #[test]
    fn compose_bounds_low_memory_services() {
        let text = render_compose_services(&WordPressConfig::default());
        for limit in ["512m", "256m", "128m", "128M", "96mb"] {
            assert!(text.contains(limit));
        }
    }
    #[test]
    fn templates_are_ordered_and_implement_requested_hooks() {
        let templates = mu_plugin_templates();
        assert_eq!(
            templates.iter().map(|x| x.0).collect::<Vec<_>>(),
            vec![
                "loader.php",
                "cache-purge.php",
                "comment-guard.php",
                "mailer.php"
            ]
        );
        assert!(templates.iter().all(|(_, body)| body.starts_with("<?php")));
        assert!(
            templates[1].1.contains("save_post") && templates[1].1.contains("site_status_tests")
        );
        assert!(
            templates[2].1.contains("tuxup_website")
                && templates[2].1.contains("TUXUP_TURNSTILE_VERIFY_ENDPOINT")
        );
        let mailer = templates[3].1;
        for term in [
            "pre_wp_mail",
            "wp_remote_post",
            "TUXUP_MAILER_ENDPOINT",
            "phpmailer_init",
            "isSMTP",
            "TUXUP_SMTP_HOST",
        ] {
            assert!(mailer.contains(term));
        }
        assert!(mailer
            .contains("if ( ! in_array( $provider, array( 'api', 'smtp' ), true ) ) { return; }"));
    }
    #[test]
    fn backup_retention_and_key_validation_are_bounded() {
        let cfg = wordpress_backup_config(
            "/var/lib/tuxup".into(),
            "/var/lib/tuxup/wordpress".into(),
            "/var/backups/wp.tar.gz".into(),
        );
        assert_eq!(cfg.retention_days, 7);
        assert!(cfg.rolling_archive);
        let plan = crate::build_backup_plan(&cfg).unwrap();
        assert!(
            matches!(&plan.steps[0].action, crate::Action::Command { program, args, .. } if program == "sh" && args[1].contains("date -u"))
        );
        assert!(
            matches!(&plan.steps[2].action, crate::Action::Command { args, .. } if args.iter().any(|arg| arg.contains("-*.tar.gz")))
        );
        let bad = WordPressPostConfig {
            mailer_api_key: Some("key bad".into()),
            ..Default::default()
        };
        assert!(bad.validate().is_err());
        let good = WordPressPostConfig {
            mailer_api_key: Some("Abc_123".into()),
            backup_retention_days: 7,
            ..Default::default()
        };
        assert!(good.validate().is_ok());
    }
    #[test]
    fn cron_units_are_flock_guarded_and_scheduled() {
        let service = render_systemd_service("/opt/tuxup/apps/wordpress");
        assert!(service.contains("flock -n /run/tuxup-wp-cron.lock"));
        assert!(service.contains("docker compose") && service.contains("cron event run --due-now"));
        let timer = render_systemd_timer();
        assert!(timer.contains("OnUnitActiveSec=5min"));
        assert!(render_cron_line("/opt/tuxup/apps/wordpress").contains("flock -n"));
    }

    #[test]
    fn hostile_domain_cannot_enter_php_code() {
        let rendered = render_wp_config_defines(&WordPressConfig {
            multisite: true,
            domain: Some("site.example'; system('id'); //".into()),
            ..Default::default()
        });
        assert!(!rendered.contains("system('id')"));
        assert!(rendered.contains("example.invalid"));
    }

    #[test]
    fn endpoints_require_https_and_key_values_reject_whitespace() {
        let insecure = WordPressPostConfig {
            mailer_endpoint: Some("http://endpoint.invalid/send".into()),
            ..Default::default()
        };
        assert!(insecure.validate().is_err());
        let valid = WordPressPostConfig {
            mailer_endpoint: Some("https://endpoint.invalid/send".into()),
            turnstile_verify_endpoint: Some("https://verify.invalid/check".into()),
            turnstile_site_key: Some("site_123".into()),
            turnstile_secret_key: Some("secret_123".into()),
            ..Default::default()
        };
        assert!(valid.validate().is_ok());
    }

    #[test]
    fn invalid_backup_retention_is_rejected() {
        let mut config = wordpress_backup_config(
            "/var/lib/tuxup".into(),
            "/var/lib/tuxup/wordpress".into(),
            "/var/backups/wp.tar.gz".into(),
        );
        config.retention_days = 366;
        assert!(crate::build_backup_plan(&config).is_err());
    }

    #[test]
    fn secrets_are_never_rendered() {
        let c = WordPressPostConfig {
            mailer_api_key: Some("NeverPrint123".into()),
            ..Default::default()
        };
        assert!(!c.render_env().contains("NeverPrint123"));
    }
}
