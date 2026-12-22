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
    UbuntuJammy,
    UbuntuNoble,
}

impl SupportedOs {
    /// Stable identifier used in catalog metadata.
    pub fn id(self) -> &'static str {
        match self {
            SupportedOs::DebianBookworm => "debian-12",
            SupportedOs::UbuntuJammy => "ubuntu-22.04",
            SupportedOs::UbuntuNoble => "ubuntu-24.04",
        }
    }

    pub fn pretty_name(self) -> &'static str {
        match self {
            SupportedOs::DebianBookworm => "Debian 12 (bookworm)",
            SupportedOs::UbuntuJammy => "Ubuntu 22.04 LTS (jammy)",
            SupportedOs::UbuntuNoble => "Ubuntu 24.04 LTS (noble)",
        }
    }

    /// Fail-closed gate for explicitly supported Debian and Ubuntu releases.
    pub fn from_info(info: &OsInfo) -> Result<Self, CoreError> {
        match (info.id.as_str(), info.version_id.as_str()) {
            ("debian", "12") => Ok(SupportedOs::DebianBookworm),
            ("ubuntu", "22.04") => Ok(SupportedOs::UbuntuJammy),
            ("ubuntu", "24.04") => Ok(SupportedOs::UbuntuNoble),
            _ => Err(CoreError::UnsupportedOs(format!(
                "{} (id={}, version_id={}); supported: Debian 12, Ubuntu 22.04, Ubuntu 24.04",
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

/// Execution gate enforced by every mutating transaction entrypoint.
///
/// Both the host OS (`SupportedOs::from_info`) and the application's declared
/// `supported_os` allowlist must accept the host before any executor call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionGate {
    pub os_info: OsInfo,
    pub app_supported_os: Vec<String>,
}

impl ExecutionGate {
    pub fn new(os_info: OsInfo, app_supported_os: Vec<String>) -> Self {
        Self {
            os_info,
            app_supported_os,
        }
    }

    /// Construct a gate permitting the specified supported OS (used by core plans and tests).
    pub fn allow(os: SupportedOs) -> Self {
        let (id, version_id) = match os {
            SupportedOs::DebianBookworm => ("debian", "12"),
            SupportedOs::UbuntuJammy => ("ubuntu", "22.04"),
            SupportedOs::UbuntuNoble => ("ubuntu", "24.04"),
        };
        Self::new(
            OsInfo {
                id: id.to_string(),
                version_id: version_id.to_string(),
                pretty_name: os.pretty_name().to_string(),
            },
            vec![os.id().to_string()],
        )
    }

    /// Build a gate from raw `/etc/os-release` contents without touching the host.
    pub fn from_release_contents(
        contents: &str,
        app_supported_os: &[String],
    ) -> Result<Self, CoreError> {
        let os_info = OsInfo::parse(contents)?;
        Ok(Self::new(os_info, app_supported_os.to_vec()))
    }

    /// Read `/etc/os-release` for the current host.
    pub fn detect(app_supported_os: &[String]) -> Result<Self, CoreError> {
        let contents = std::fs::read_to_string("/etc/os-release")
            .map_err(|err| CoreError::OsReleaseRead(err.to_string()))?;
        Self::from_release_contents(&contents, app_supported_os)
    }

    /// Validate the host OS and the application allowlist, failing closed.
    pub fn check(&self) -> Result<SupportedOs, CoreError> {
        let os = SupportedOs::from_info(&self.os_info)?;
        if !self
            .app_supported_os
            .iter()
            .any(|supported| supported == os.id())
        {
            return Err(CoreError::UnsupportedAppOs {
                host_os: os.id().to_string(),
                app_supported_os: self.app_supported_os.clone(),
            });
        }
        Ok(os)
    }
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
    fn accepts_ubuntu_jammy_and_execution_gate() {
        let raw = "ID=ubuntu\nVERSION_ID=\"22.04\"\nPRETTY_NAME=\"Ubuntu 22.04 LTS (jammy)\"\n";
        assert_eq!(SupportedOs::detect(raw).unwrap(), SupportedOs::UbuntuJammy);
        let gate =
            ExecutionGate::from_release_contents(raw, &["ubuntu-22.04".to_string()]).unwrap();
        assert_eq!(gate.check().unwrap(), SupportedOs::UbuntuJammy);
    }

    #[test]
    fn rejects_unsupported_versions() {
        let ubuntu = "ID=ubuntu\nVERSION_ID=\"20.04\"\n";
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

    #[test]
    fn gate_accepts_supported_host_and_app_os() {
        let gate = ExecutionGate::from_release_contents(
            "ID=debian\nVERSION_ID=\"12\"\n",
            &["debian-12".to_string(), "ubuntu-24.04".to_string()],
        )
        .unwrap();
        assert_eq!(gate.check().unwrap(), SupportedOs::DebianBookworm);
    }

    #[test]
    fn gate_rejects_unsupported_host_os() {
        let gate = ExecutionGate::from_release_contents(
            "ID=ubuntu\nVERSION_ID=\"20.04\"\n",
            &["ubuntu-24.04".to_string()],
        )
        .unwrap();
        assert!(matches!(gate.check(), Err(CoreError::UnsupportedOs(_))));
    }

    #[test]
    fn gate_rejects_app_os_mismatch() {
        let gate = ExecutionGate::from_release_contents(
            "ID=debian\nVERSION_ID=\"12\"\n",
            &["ubuntu-24.04".to_string()],
        )
        .unwrap();
        assert!(matches!(
            gate.check(),
            Err(CoreError::UnsupportedAppOs { .. })
        ));
    }

    #[test]
    fn gate_rejects_malformed_release() {
        assert!(ExecutionGate::from_release_contents("ID=debian\n", &[]).is_err());
    }
}
