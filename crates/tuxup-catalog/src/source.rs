use std::path::PathBuf;

use crate::error::CatalogError;
use crate::schema::Catalog;

/// External catalog reference parsed from `--catalog <path_or_url>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogSource {
    Path(PathBuf),
    Url(String),
}

impl CatalogSource {
    /// Parse the user-supplied value, validating URL schemes.
    pub fn parse(input: &str) -> Result<Self, CatalogError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(CatalogError::Io {
                path: String::new(),
                source: std::io::Error::new(std::io::ErrorKind::InvalidInput, "empty catalog path"),
            });
        }

        if let Some((scheme, rest)) = trimmed.split_once("://") {
            let scheme_lower = scheme.to_ascii_lowercase();
            if scheme_lower != "http" && scheme_lower != "https" {
                return Err(CatalogError::UnsupportedScheme(scheme_lower));
            }
            if rest.is_empty() || rest.starts_with('/') {
                return Err(CatalogError::InvalidUrl(trimmed.to_string()));
            }
            return Ok(CatalogSource::Url(trimmed.to_string()));
        }

        Ok(CatalogSource::Path(PathBuf::from(trimmed)))
    }

    /// Load and validate a catalog from this source.
    ///
    /// Local paths are read and parsed. Remote URLs are validated but fetching
    /// is intentionally left as an interface for a later milestone.
    pub fn load(&self) -> Result<Catalog, CatalogError> {
        match self {
            CatalogSource::Path(path) => load_file(path),
            CatalogSource::Url(url) => Err(CatalogError::RemoteFetchUnsupported(url.clone())),
        }
    }
}

/// Read, parse and validate a catalog from a local TOML file.
pub fn load_file(path: &std::path::Path) -> Result<Catalog, CatalogError> {
    let raw = std::fs::read_to_string(path).map_err(|source| CatalogError::Io {
        path: path.display().to_string(),
        source,
    })?;
    Catalog::from_toml_str(&raw)
}

impl Catalog {
    pub fn from_toml_str(raw: &str) -> Result<Self, CatalogError> {
        let catalog: Catalog =
            toml::from_str(raw).map_err(|err| CatalogError::Parse(err.to_string()))?;
        catalog.validate()?;
        Ok(catalog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
version = 1

[[categories]]
id = "web-sites"
name = "Web & Sites"

[[apps]]
id = "demo"
name = "Demo"
description = "Demo app"
category = "web-sites"
ram_mib = 128
supported_os = ["debian-12"]
ports = [8080]
volumes = ["/srv/demo:/data"]
dependencies = ["docker"]
image = "example/demo:latest"
healthcheck = { command = "true", interval_seconds = 30 }
uninstall = ["docker rm -f demo"]
"#;

    #[test]
    fn parses_local_paths() {
        let source = CatalogSource::parse("/tmp/catalog.toml").unwrap();
        assert_eq!(
            source,
            CatalogSource::Path(PathBuf::from("/tmp/catalog.toml"))
        );
        let source = CatalogSource::parse("catalog.toml").unwrap();
        assert_eq!(source, CatalogSource::Path(PathBuf::from("catalog.toml")));
    }

    #[test]
    fn validates_http_urls() {
        assert!(matches!(
            CatalogSource::parse("https://example.com/catalog.toml").unwrap(),
            CatalogSource::Url(_)
        ));
        assert!(matches!(
            CatalogSource::parse("http://example.com/catalog.toml").unwrap(),
            CatalogSource::Url(_)
        ));
        assert!(matches!(
            CatalogSource::parse("https://example.com").unwrap().load(),
            Err(CatalogError::RemoteFetchUnsupported(_))
        ));
    }

    #[test]
    fn rejects_bad_schemes_and_urls() {
        assert!(matches!(
            CatalogSource::parse("ftp://example.com/catalog.toml"),
            Err(CatalogError::UnsupportedScheme(_))
        ));
        assert!(matches!(
            CatalogSource::parse("https:///catalog.toml"),
            Err(CatalogError::InvalidUrl(_))
        ));
    }

    #[test]
    fn loads_external_file() {
        let unique = format!(
            "tuxup-catalog-test-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let path = std::env::temp_dir().join(unique);
        std::fs::write(&path, MINIMAL).unwrap();

        let source = CatalogSource::parse(path.to_str().unwrap()).unwrap();
        let catalog = source.load().unwrap();
        assert_eq!(catalog.apps.len(), 1);
        assert!(catalog.app("demo").is_some());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn parses_and_validates_numeric_volume_owner() {
        let valid = MINIMAL.replace(
            "image = \"example/demo:latest\"",
            "volume_owner = \"1000:1000\"\nimage = \"example/demo:latest\"",
        );
        let catalog = Catalog::from_toml_str(&valid).unwrap();
        assert_eq!(
            catalog.app("demo").unwrap().volume_owner.as_deref(),
            Some("1000:1000")
        );

        for owner in [
            "1000",
            "uid:1000",
            "1000:gid",
            "1000:1000:1000",
            "-1:1000",
            ":1000",
        ] {
            let raw = MINIMAL.replace(
                "image = \"example/demo:latest\"",
                &format!("volume_owner = \"{owner}\"\nimage = \"example/demo:latest\""),
            );
            assert!(
                matches!(
                    Catalog::from_toml_str(&raw),
                    Err(CatalogError::Validation(_))
                ),
                "invalid volume_owner should be rejected: {owner}"
            );
        }
    }

    #[test]
    fn rejects_invalid_external_file() {
        let unique = format!(
            "tuxup-catalog-bad-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let path = std::env::temp_dir().join(unique);
        std::fs::write(&path, MINIMAL.replace("ram_mib = 128", "ram_mib = 9999")).unwrap();

        let source = CatalogSource::parse(path.to_str().unwrap()).unwrap();
        assert!(matches!(source.load(), Err(CatalogError::Validation(_))));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rejects_non_allowlisted_external_uninstall_entries() {
        for bad in [
            "uninstall = [\"docker rm -f other\"]",
            "uninstall = [\"docker ps\"]",
            "uninstall = [\"sudo docker rm -f demo\"]",
            "uninstall = [\"docker rm -f demo; echo done\"]",
            "uninstall = [\"rm -rf /tmp/demo | cat\"]",
        ] {
            let raw = MINIMAL.replace("uninstall = [\"docker rm -f demo\"]", bad);
            assert!(
                matches!(
                    Catalog::from_toml_str(&raw),
                    Err(CatalogError::Validation(_))
                ),
                "external catalog entry should be rejected at validation: {bad}"
            );
        }

        let structured = MINIMAL.replace(
            "uninstall = [\"docker rm -f demo\"]",
            "uninstall = [{ kind = \"remove_managed_container\" }, { kind = \"rm_rf\", path = \"/tmp/demo\" }]",
        );
        assert!(Catalog::from_toml_str(&structured).is_ok());
    }
}
