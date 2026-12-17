use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// Parsed subset of `/etc/os-release`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsInfo {
    pub id: String,
    pub version_id: String,
    pub pretty_name: String,
}

impl OsInfo {
    /// Parse the raw contents of `/etc/os-release`.
    pub fn parse(contents: &str) -> Result<Self, CoreError> {
        let mut id = None;
        let mut version_id = None;
        let mut pretty_name = None;

        for raw_line in contents.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = unquote(value.trim());
            match key.trim() {
                "ID" => id = Some(value),
                "VERSION_ID" => version_id = Some(value),
                "PRETTY_NAME" => pretty_name = Some(value),
                _ => {}
            }
        }

        let id = id.ok_or_else(|| CoreError::OsReleaseParse("missing ID".to_string()))?;
        let version_id = version_id
            .ok_or_else(|| CoreError::OsReleaseParse("missing VERSION_ID".to_string()))?;
        let pretty_name = pretty_name.unwrap_or_else(|| format!("{id} {version_id}"));

        Ok(Self {
            id,
            version_id,
            pretty_name,
        })
    }
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        if (bytes[0] == b'"' && bytes[value.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'')
        {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.to_string()
}

/// Operating systems supported by this milestone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SupportedOs {
    DebianBookworm,
    UbuntuNoble,
}

impl SupportedOs {
    /// Stable identifier used in catalog metadata.
    pub fn id(self) -> &'static str {
        match self {
            SupportedOs::DebianBookworm => "debian-12",
            SupportedOs::UbuntuNoble => "ubuntu-24.04",
        }
    }

    pub fn pretty_name(self) -> &'static str {
        match self {
            SupportedOs::DebianBookworm => "Debian 12 (bookworm)",
            SupportedOs::UbuntuNoble => "Ubuntu 24.04 LTS (noble)",
        }
    }

    /// Fail-closed gate: only Debian 12 and Ubuntu 24.04 are accepted.
    pub fn from_info(info: &OsInfo) -> Result<Self, CoreError> {
        match (info.id.as_str(), info.version_id.as_str()) {
            ("debian", "12") => Ok(SupportedOs::DebianBookworm),
            ("ubuntu", "24.04") => Ok(SupportedOs::UbuntuNoble),
            _ => Err(CoreError::UnsupportedOs(format!(
                "{} (id={}, version_id={}); supported: Debian 12, Ubuntu 24.04",
                info.pretty_name, info.id, info.version_id
            ))),
        }
    }

    /// Convenience helper that parses raw `/etc/os-release` contents.
    pub fn detect(contents: &str) -> Result<Self, CoreError> {
        let info = OsInfo::parse(contents)?;
        Self::from_info(&info)
    }
}

/// Read and gate the host operating system.
pub fn detect_current() -> Result<SupportedOs, CoreError> {
    let contents = std::fs::read_to_string("/etc/os-release")
        .map_err(|err| CoreError::OsReleaseRead(err.to_string()))?;
    SupportedOs::detect(&contents)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_debian_bookworm() {
        let raw = "ID=debian\nVERSION_ID=\"12\"\nPRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\n";
        assert_eq!(
            SupportedOs::detect(raw).unwrap(),
            SupportedOs::DebianBookworm
        );
    }

    #[test]
    fn accepts_ubuntu_noble() {
        let raw = "ID=ubuntu\nVERSION_ID=\"24.04\"\nPRETTY_NAME=\"Ubuntu 24.04 LTS\"\n";
        assert_eq!(SupportedOs::detect(raw).unwrap(), SupportedOs::UbuntuNoble);
    }

    #[test]
    fn rejects_unsupported_versions() {
        let ubuntu = "ID=ubuntu\nVERSION_ID=\"22.04\"\n";
        assert!(SupportedOs::detect(ubuntu).is_err());

        let debian = "ID=debian\nVERSION_ID=\"11\"\n";
        assert!(SupportedOs::detect(debian).is_err());

        let fedora = "ID=fedora\nVERSION_ID=\"40\"\n";
        assert!(SupportedOs::detect(fedora).is_err());
    }

    #[test]
    fn rejects_missing_fields() {
        assert!(SupportedOs::detect("ID=debian\n").is_err());
        assert!(SupportedOs::detect("VERSION_ID=12\n").is_err());
    }

    #[test]
    fn parses_quoted_values() {
        let info = OsInfo::parse("ID='debian'\nVERSION_ID=12\n").unwrap();
        assert_eq!(info.id, "debian");
        assert_eq!(info.version_id, "12");
        assert_eq!(info.pretty_name, "debian 12");
    }
}
