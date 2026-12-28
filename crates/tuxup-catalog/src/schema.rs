use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::de::{self, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::CatalogError;

/// The 2 GiB VPS RAM baseline used for catalog validation.
pub const MIN_HOST_RAM_MIB: u32 = 2048;
/// Lower bound for a meaningful per-app recommendation.
pub const MIN_APP_RAM_MIB: u32 = 32;
/// Supported OS identifiers shared with the core OS gate.
pub const SUPPORTED_OS_IDS: [&str; 3] = ["debian-12", "ubuntu-22.04", "ubuntu-24.04"];
/// System dependencies that may appear alongside catalog app ids.
pub const SYSTEM_DEPENDENCIES: [&str; 3] = ["docker", "systemd", "curl"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub version: u32,
    pub categories: Vec<Category>,
    pub apps: Vec<App>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: String,
}

/// Transport protocol for a published container port.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PortProtocol {
    #[default]
    Tcp,
    Udp,
}

impl fmt::Display for PortProtocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp => f.write_str("tcp"),
            Self::Udp => f.write_str("udp"),
        }
    }
}

/// Host-to-container port mapping.
///
/// TOML accepts an integer shorthand (`8080` maps TCP `8080:8080`), explicit
/// `"host:container"` strings, optional `/tcp` or `/udp` suffixes, and compact
/// single-port protocol strings such as `"41641/udp"`. Serialization keeps the
/// compact form when both port numbers match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortMapping {
    pub host: u16,
    pub container: u16,
    pub protocol: PortProtocol,
    pub host_ip: Option<String>,
}

impl PortMapping {
    pub fn new(host: u16, container: u16) -> Self {
        Self::new_with_protocol(host, container, PortProtocol::Tcp)
    }

    pub fn new_with_protocol(host: u16, container: u16, protocol: PortProtocol) -> Self {
        Self {
            host,
            container,
            protocol,
            host_ip: None,
        }
    }

    pub fn new_with_host_ip(host: u16, container: u16, host_ip: &str) -> Self {
        Self {
            host,
            container,
            protocol: PortProtocol::Tcp,
            host_ip: Some(host_ip.to_string()),
        }
    }
}

impl fmt::Display for PortMapping {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let host_ip = self
            .host_ip
            .as_deref()
            .map(|ip| format!("{ip}:"))
            .unwrap_or_default();
        match self.protocol {
            PortProtocol::Tcp => write!(f, "{host_ip}{}:{}", self.host, self.container),
            PortProtocol::Udp => write!(f, "{host_ip}{}:{}/udp", self.host, self.container),
        }
    }
}

impl Serialize for PortMapping {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match (
            self.host_ip.is_none(),
            self.host == self.container,
            self.protocol,
        ) {
            (true, true, PortProtocol::Tcp) => serializer.serialize_u16(self.host),
            (true, true, PortProtocol::Udp) => {
                serializer.serialize_str(&format!("{}/udp", self.host))
            }
            _ => serializer.serialize_str(&self.to_string()),
        }
    }
}

impl<'de> Deserialize<'de> for PortMapping {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct PortMappingVisitor;

        impl Visitor<'_> for PortMappingVisitor {
            type Value = PortMapping;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(
                    "a port integer or a \"host:container[/tcp|/udp]\" / \"port/udp\" port string",
                )
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                let port = u16::try_from(value)
                    .map_err(|_| E::custom(format!("port {value} is outside 0..=65535")))?;
                Ok(PortMapping::new(port, port))
            }

            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                let port = u16::try_from(value)
                    .map_err(|_| E::custom(format!("port {value} is outside 0..=65535")))?;
                Ok(PortMapping::new(port, port))
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                let (port_part, protocol, has_protocol) = match value.rsplit_once('/') {
                    Some((ports, protocol_name)) => {
                        if ports.contains('/') {
                            return Err(E::custom(format!(
                                "port `{value}` must contain at most one `/`"
                            )));
                        }
                        let protocol = match protocol_name.to_ascii_lowercase().as_str() {
                            "tcp" => PortProtocol::Tcp,
                            "udp" => PortProtocol::Udp,
                            _ => {
                                return Err(E::custom(format!(
                                    "unknown protocol `{protocol_name}` in port `{value}`"
                                )));
                            }
                        };
                        (ports, protocol, true)
                    }
                    None => (value, PortProtocol::Tcp, false),
                };

                let (host_ip, host, container) = match port_part.split_once(':') {
                    Some((first, remainder)) if first.parse::<u16>().is_err() => {
                        let (host, container) = remainder.split_once(':').ok_or_else(|| {
                            E::custom(format!("invalid host IP port mapping `{value}`"))
                        })?;
                        if container.contains(':') {
                            return Err(E::custom(format!(
                                "port `{value}` has too many separators"
                            )));
                        }
                        (Some(first.to_string()), host, container)
                    }
                    Some((host, container)) => {
                        if container.contains(':') {
                            return Err(E::custom(format!(
                                "port `{value}` must contain at most one `:`"
                            )));
                        }
                        (None, host, container)
                    }
                    None if has_protocol => (None, port_part, port_part),
                    None => {
                        return Err(E::custom(format!(
                            "port `{value}` must use host:container form or a /tcp or /udp suffix"
                        )));
                    }
                };
                if host.is_empty() || container.is_empty() {
                    return Err(E::custom(format!(
                        "port `{value}` must have non-empty host and container ports"
                    )));
                }
                let host = host
                    .parse::<u16>()
                    .map_err(|_| E::custom(format!("invalid host port in `{value}`")))?;
                let container = container
                    .parse::<u16>()
                    .map_err(|_| E::custom(format!("invalid container port in `{value}`")))?;
                let mut mapping = PortMapping::new_with_protocol(host, container, protocol);
                if let Some(ip) = host_ip {
                    if ip.parse::<std::net::IpAddr>().is_err() {
                        return Err(E::custom(format!("invalid host IP in port `{value}`")));
                    }
                    mapping.host_ip = Some(ip);
                }
                Ok(mapping)
            }
        }

        deserializer.deserialize_any(PortMappingVisitor)
    }
}

/// Explicit allowlisted uninstall instruction.
///
/// TOML catalogs may use exact canonical strings such as
/// `"docker rm -f <app.id>"`, `"rm -rf <path>"`, or
/// `"systemctl disable --now <unit>"`, or structured entries such as
/// `{ kind = "remove_managed_container" }`. Anything else is preserved as
/// [`UninstallStep::Unsupported`] so catalog validation can fail closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UninstallStep {
    /// Remove the application's managed container by its verified immutable ID.
    RemoveManagedContainer,
    /// Canonical `docker rm -f <target>`; `<target>` must equal `app.id`.
    DockerRmForce { target: String },
    /// Canonical `docker rm --force <target>`; `<target>` must equal `app.id`.
    DockerRmForceLong { target: String },
    /// Canonical `rm -rf <path>`.
    RmRf { path: String },
    /// Canonical `rm -f <path>`.
    RmF { path: String },
    /// Canonical `systemctl disable --now <unit>`.
    SystemctlDisableNow { unit: String },
    /// Canonical `systemctl disable <unit>`.
    SystemctlDisable { unit: String },
    /// Canonical `systemctl stop <unit>`.
    SystemctlStop { unit: String },
    /// Bring down an app's Compose project without deleting volumes.
    DockerComposeDown { compose_file: String },
    /// Raw text that was not an allowlisted canonical uninstall command.
    Unsupported { raw: String },
}

/// Alias for callers that prefer entry-oriented naming.
pub type UninstallEntry = UninstallStep;

const SHELL_METACHARACTERS: [char; 8] = [';', '|', '&', '$', '`', '>', '<', '\n'];

impl UninstallStep {
    /// Canonical command text used in plan step descriptions.
    pub fn canonical_command(&self, app_id: &str) -> String {
        match self {
            Self::RemoveManagedContainer => format!("docker rm -f {app_id}"),
            Self::DockerRmForce { target } => format!("docker rm -f {target}"),
            Self::DockerRmForceLong { target } => format!("docker rm --force {target}"),
            Self::RmRf { path } => format!("rm -rf {path}"),
            Self::RmF { path } => format!("rm -f {path}"),
            Self::SystemctlDisableNow { unit } => format!("systemctl disable --now {unit}"),
            Self::SystemctlDisable { unit } => format!("systemctl disable {unit}"),
            Self::SystemctlStop { unit } => format!("systemctl stop {unit}"),
            Self::DockerComposeDown { compose_file } => {
                format!("docker compose -f {compose_file} down")
            }
            Self::Unsupported { raw } => raw.clone(),
        }
    }

    /// Validate this instruction against its owning application id.
    pub fn validate_for_app(&self, app_id: &str) -> Result<(), String> {
        match self {
            Self::RemoveManagedContainer => Ok(()),
            Self::DockerRmForce { target } | Self::DockerRmForceLong { target } => {
                if target == app_id {
                    Ok(())
                } else {
                    Err(format!(
                        "app `{app_id}` uninstall action `{}` must remove the managed container `{app_id}`, not `{target}`",
                        self.canonical_command(app_id)
                    ))
                }
            }
            Self::RmRf { path } | Self::RmF { path } => {
                validate_uninstall_path(path).map_err(|reason| {
                    format!(
                        "app `{app_id}` uninstall action `{}` {reason}",
                        self.canonical_command(app_id)
                    )
                })
            }
            Self::SystemctlDisableNow { unit }
            | Self::SystemctlDisable { unit }
            | Self::SystemctlStop { unit } => validate_uninstall_unit(unit).map_err(|reason| {
                format!(
                    "app `{app_id}` uninstall action `{}` {reason}",
                    self.canonical_command(app_id)
                )
            }),
            Self::DockerComposeDown { compose_file } => {
                if (app_id == "umami" && compose_file == "/opt/tuxup/apps/umami/docker-compose.yml")
                    || (app_id == "immich"
                        && compose_file == "/opt/tuxup/apps/immich/docker-compose.yml")
                {
                    Ok(())
                } else {
                    Err(format!(
                        "app `{app_id}` uninstall Compose path is not allowlisted"
                    ))
                }
            }
            Self::Unsupported { raw } => {
                if raw.trim().is_empty() {
                    Err(format!("app `{app_id}` has an empty uninstall action"))
                } else if contains_forbidden_shell_metacharacters(raw) {
                    Err(format!(
                        "app `{app_id}` uninstall action `{raw}` contains forbidden shell metacharacters"
                    ))
                } else {
                    Err(format!(
                        "app `{app_id}` uninstall action `{raw}` is not an allowlisted canonical uninstall command"
                    ))
                }
            }
        }
    }
}

impl fmt::Display for UninstallStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RemoveManagedContainer => f.write_str("{ kind = \"remove_managed_container\" }"),
            other => f.write_str(&other.canonical_command("")),
        }
    }
}

fn contains_forbidden_shell_metacharacters(text: &str) -> bool {
    text.chars()
        .any(|c| SHELL_METACHARACTERS.contains(&c) || c == '\r')
}

fn validate_uninstall_path(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("must have a non-empty path".to_string());
    }
    if contains_forbidden_shell_metacharacters(path) {
        return Err("contains forbidden shell metacharacters".to_string());
    }
    if !path.starts_with('/') {
        return Err("must use an absolute path".to_string());
    }
    if !path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+' | '@' | ':'))
    {
        return Err("path contains unsupported characters".to_string());
    }
    if path.split('/').any(|segment| segment == "..") {
        return Err("must not contain relative traversal segments (`..`)".to_string());
    }

    let mut normalized_segments = Vec::new();
    for segment in path.split('/') {
        if !segment.is_empty() && segment != "." {
            normalized_segments.push(segment);
        }
    }
    if normalized_segments.is_empty() {
        return Err("must not remove the filesystem root".to_string());
    }
    Ok(())
}

fn validate_uninstall_unit(unit: &str) -> Result<(), String> {
    if unit.is_empty() {
        return Err("must have a non-empty systemd unit".to_string());
    }
    if contains_forbidden_shell_metacharacters(unit) {
        return Err("contains forbidden shell metacharacters".to_string());
    }
    if unit.starts_with('-') {
        return Err("must not start with `-` (CLI option injection)".to_string());
    }
    let first = unit.chars().next().unwrap_or_default();
    if !(first.is_ascii_alphanumeric() || first == '_') {
        return Err("must start with an ASCII letter, digit, or `_`".to_string());
    }
    if !unit
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '@'))
    {
        return Err("systemd unit contains unsupported characters".to_string());
    }
    if unit.contains("..") {
        return Err("must not contain `..`".to_string());
    }
    Ok(())
}

fn parse_uninstall_string(raw: &str) -> UninstallStep {
    if contains_forbidden_shell_metacharacters(raw) {
        return UninstallStep::Unsupported {
            raw: raw.to_string(),
        };
    }
    let tokens: Vec<&str> = raw.split(' ').collect();
    match tokens.as_slice() {
        ["docker", "rm", "-f", target] if !target.is_empty() => UninstallStep::DockerRmForce {
            target: target.to_string(),
        },
        ["docker", "rm", "--force", target] if !target.is_empty() => {
            UninstallStep::DockerRmForceLong {
                target: target.to_string(),
            }
        }
        ["rm", "-rf", path] if !path.is_empty() => UninstallStep::RmRf {
            path: path.to_string(),
        },
        ["rm", "-f", path] if !path.is_empty() => UninstallStep::RmF {
            path: path.to_string(),
        },
        ["systemctl", "disable", "--now", unit] if !unit.is_empty() => {
            UninstallStep::SystemctlDisableNow {
                unit: unit.to_string(),
            }
        }
        ["systemctl", "disable", unit] if !unit.is_empty() => UninstallStep::SystemctlDisable {
            unit: unit.to_string(),
        },
        ["systemctl", "stop", unit] if !unit.is_empty() => UninstallStep::SystemctlStop {
            unit: unit.to_string(),
        },
        ["docker", "compose", "-f", compose_file, "down"] => UninstallStep::DockerComposeDown {
            compose_file: compose_file.to_string(),
        },
        _ => UninstallStep::Unsupported {
            raw: raw.to_string(),
        },
    }
}

impl<'de> Deserialize<'de> for UninstallStep {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct UninstallStepVisitor;

        impl<'de> Visitor<'de> for UninstallStepVisitor {
            type Value = UninstallStep;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(
                    "a canonical uninstall command string or a structured uninstall entry",
                )
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(parse_uninstall_string(value))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut kind: Option<String> = None;
                let mut path: Option<String> = None;
                let mut unit: Option<String> = None;
                let mut invalid: Option<String> = None;

                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "kind" => {
                            let value: String = map.next_value()?;
                            if kind.replace(value).is_some() {
                                invalid = Some("duplicate `kind` field".to_string());
                            }
                        }
                        "path" => {
                            let value: String = map.next_value()?;
                            if path.replace(value).is_some() {
                                invalid = Some("duplicate `path` field".to_string());
                            }
                        }
                        "unit" => {
                            let value: String = map.next_value()?;
                            if unit.replace(value).is_some() {
                                invalid = Some("duplicate `unit` field".to_string());
                            }
                        }
                        other => {
                            let _: de::IgnoredAny = map.next_value()?;
                            invalid = Some(format!("unknown field `{other}`"));
                        }
                    }
                }

                if let Some(reason) = invalid {
                    return Ok(UninstallStep::Unsupported {
                        raw: format!("invalid structured uninstall entry: {reason}"),
                    });
                }

                let step = match (kind.as_deref(), path, unit) {
                    (Some("remove_managed_container"), None, None) => {
                        UninstallStep::RemoveManagedContainer
                    }
                    (Some("rm_rf"), Some(path), None) => UninstallStep::RmRf { path },
                    (Some("rm_f"), Some(path), None) => UninstallStep::RmF { path },
                    (Some("systemctl_disable_now"), None, Some(unit)) => {
                        UninstallStep::SystemctlDisableNow { unit }
                    }
                    (Some("systemctl_disable"), None, Some(unit)) => {
                        UninstallStep::SystemctlDisable { unit }
                    }
                    (Some("systemctl_stop"), None, Some(unit)) => {
                        UninstallStep::SystemctlStop { unit }
                    }
                    _ => UninstallStep::Unsupported {
                        raw: format!(
                            "invalid structured uninstall entry (kind={:?})",
                            kind.unwrap_or_default()
                        ),
                    },
                };
                Ok(step)
            }
        }

        deserializer.deserialize_any(UninstallStepVisitor)
    }
}

impl Serialize for UninstallStep {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::RemoveManagedContainer => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("kind", "remove_managed_container")?;
                map.end()
            }
            Self::DockerRmForce { target } => {
                serializer.serialize_str(&format!("docker rm -f {target}"))
            }
            Self::DockerRmForceLong { target } => {
                serializer.serialize_str(&format!("docker rm --force {target}"))
            }
            Self::RmRf { path } => serializer.serialize_str(&format!("rm -rf {path}")),
            Self::RmF { path } => serializer.serialize_str(&format!("rm -f {path}")),
            Self::SystemctlDisableNow { unit } => {
                serializer.serialize_str(&format!("systemctl disable --now {unit}"))
            }
            Self::SystemctlDisable { unit } => {
                serializer.serialize_str(&format!("systemctl disable {unit}"))
            }
            Self::SystemctlStop { unit } => {
                serializer.serialize_str(&format!("systemctl stop {unit}"))
            }
            Self::DockerComposeDown { compose_file } => {
                serializer.serialize_str(&format!("docker compose -f {compose_file} down"))
            }
            Self::Unsupported { raw } => serializer.serialize_str(raw),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallMode {
    Docker,
    Host,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub guide_url: Option<String>,
    pub category: String,
    pub ram_mib: u32,
    #[serde(default)]
    pub ram_note: Option<String>,
    #[serde(default)]
    pub deployment_options: Vec<String>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default = "default_install_modes")]
    pub install_modes: Vec<InstallMode>,
    #[serde(default = "default_install_mode")]
    pub default_mode: InstallMode,
    #[serde(default = "default_min_disk_mib")]
    pub min_disk_mib: u32,
    pub supported_os: Vec<String>,
    #[serde(default)]
    pub ports: Vec<PortMapping>,
    #[serde(default)]
    pub volumes: Vec<String>,
    /// Optional numeric uid:gid owner for host-side volume directories.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_owner: Option<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub healthcheck: Option<Healthcheck>,
    #[serde(default)]
    pub uninstall: Vec<UninstallStep>,
    pub image: String,
    #[serde(default)]
    pub sudo: bool,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub hardware_transcoding: bool,
}

fn default_min_disk_mib() -> u32 {
    2048
}
fn default_install_modes() -> Vec<InstallMode> {
    vec![InstallMode::Docker]
}
fn default_install_mode() -> InstallMode {
    InstallMode::Docker
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Healthcheck {
    pub command: String,
    #[serde(default = "default_healthcheck_interval")]
    pub interval_seconds: u32,
}

fn default_healthcheck_interval() -> u32 {
    30
}

impl Catalog {
    pub fn app(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|app| app.id == id)
    }

    pub fn category(&self, id: &str) -> Option<&Category> {
        self.categories.iter().find(|category| category.id == id)
    }

    pub fn apps_in_category(&self, category_id: &str) -> Vec<&App> {
        self.apps
            .iter()
            .filter(|app| app.category == category_id)
            .collect()
    }

    /// Sum of recommended RAM for non-optional applications.
    pub fn total_recommended_ram_mib(&self) -> u32 {
        self.apps
            .iter()
            .filter(|app| !app.optional)
            .map(|app| app.ram_mib)
            .sum()
    }

    /// Validate structural integrity and 2 GiB-baseline constraints.
    pub fn validate(&self) -> Result<(), CatalogError> {
        let mut errors = Vec::new();

        if self.version == 0 {
            errors.push("catalog version must be >= 1".to_string());
        }
        if self.categories.is_empty() {
            errors.push("catalog must define at least one category".to_string());
        }
        if self.apps.is_empty() {
            errors.push("catalog must define at least one app".to_string());
        }

        let mut category_ids = BTreeSet::new();
        for category in &self.categories {
            if category.id.trim().is_empty() {
                errors.push("category id must not be empty".to_string());
            }
            if !category_ids.insert(category.id.clone()) {
                errors.push(format!("duplicate category id `{}`", category.id));
            }
            if category.name.trim().is_empty() {
                errors.push(format!("category `{}` must have a name", category.id));
            }
        }

        let mut app_ids = BTreeSet::new();
        for app in &self.apps {
            if app.id.trim().is_empty() {
                errors.push("app id must not be empty".to_string());
            }
            if !app_ids.insert(app.id.clone()) {
                errors.push(format!("duplicate app id `{}`", app.id));
            }
            if app.name.trim().is_empty() {
                errors.push(format!("app `{}` must have a name", app.id));
            }
            if app.description.trim().is_empty() {
                errors.push(format!("app `{}` must have a description", app.id));
            }
            if let Some(url) = &app.guide_url {
                if !tuxup_core::is_valid_https_url(url) {
                    errors.push(format!(
                        "app `{}` guide_url must be a valid https:// URL",
                        app.id
                    ));
                }
            }
            if app.image.trim().is_empty() {
                errors.push(format!("app `{}` must declare an image", app.id));
            }
            if !category_ids.contains(&app.category) {
                errors.push(format!(
                    "app `{}` references unknown category `{}`",
                    app.id, app.category
                ));
            }
            if app.install_modes.is_empty() || !app.install_modes.contains(&app.default_mode) {
                errors.push(format!(
                    "app `{}` must include its default install mode",
                    app.id
                ));
            }
            if app.min_disk_mib == 0 {
                errors.push(format!("app `{}` min_disk_mib must be nonzero", app.id));
            }
            if app
                .deployment_options
                .iter()
                .any(|option| option.trim().is_empty())
            {
                errors.push(format!("app `{}` has an empty deployment option", app.id));
            }
            if app.ram_mib < MIN_APP_RAM_MIB {
                errors.push(format!(
                    "app `{}` ram_mib {} is below the {} MiB minimum",
                    app.id, app.ram_mib, MIN_APP_RAM_MIB
                ));
            }
            if !app.optional && app.ram_mib > MIN_HOST_RAM_MIB {
                errors.push(format!(
                    "app `{}` ram_mib {} exceeds the {} MiB (2 GiB) baseline",
                    app.id, app.ram_mib, MIN_HOST_RAM_MIB
                ));
            }
            if app.supported_os.is_empty() {
                errors.push(format!("app `{}` must list supported OS ids", app.id));
            }
            for os in &app.supported_os {
                if !SUPPORTED_OS_IDS.contains(&os.as_str()) {
                    errors.push(format!(
                        "app `{}` references unsupported OS `{}`",
                        app.id, os
                    ));
                }
            }

            let mut seen_host_ports = BTreeSet::new();
            for port in &app.ports {
                if port.host == 0 || port.container == 0 {
                    errors.push(format!(
                        "app `{}` declares invalid port mapping {} (ports must be nonzero)",
                        app.id, port
                    ));
                }
                if !seen_host_ports.insert((port.host, port.protocol)) {
                    errors.push(format!(
                        "app `{}` declares duplicate host port {}/{}",
                        app.id, port.host, port.protocol
                    ));
                }
            }

            for volume in &app.volumes {
                match volume.split_once(':') {
                    Some((host, container))
                        if !host.trim().is_empty() && !container.trim().is_empty() => {}
                    _ => errors.push(format!(
                        "app `{}` volume `{}` must use non-empty host:container form",
                        app.id, volume
                    )),
                }
            }

            if let Some(owner) = &app.volume_owner {
                let valid_component = |value: &str| {
                    !value.is_empty()
                        && value.bytes().all(|byte| byte.is_ascii_digit())
                        && value.parse::<u32>().is_ok()
                };
                let valid_owner = owner
                    .split_once(':')
                    .map(|(uid, gid)| valid_component(uid) && valid_component(gid))
                    .unwrap_or(false);
                if !valid_owner {
                    errors.push(format!(
                        "app `{}` volume_owner must use numeric uid:gid form",
                        app.id
                    ));
                }
                if app.volumes.is_empty() {
                    errors.push(format!(
                        "app `{}` volume_owner requires at least one volume",
                        app.id
                    ));
                }
                for volume in &app.volumes {
                    if let Some((host, _)) = volume.split_once(':') {
                        if !std::path::Path::new(host).is_absolute() {
                            errors.push(format!(
                                "app `{}` volume_owner requires absolute host volume paths",
                                app.id
                            ));
                            break;
                        }
                    }
                }
            }

            if let Some(healthcheck) = &app.healthcheck {
                if healthcheck.command.trim().is_empty() {
                    errors.push(format!("app `{}` healthcheck command is empty", app.id));
                }
                if healthcheck.interval_seconds == 0 || healthcheck.interval_seconds > 3600 {
                    errors.push(format!(
                        "app `{}` healthcheck interval_seconds {} must be in 1..=3600",
                        app.id, healthcheck.interval_seconds
                    ));
                }
            }

            if !app.optional && app.uninstall.is_empty() {
                errors.push(format!(
                    "app `{}` must declare clean uninstall actions",
                    app.id
                ));
            }
            for step in &app.uninstall {
                if let Err(reason) = step.validate_for_app(&app.id) {
                    errors.push(reason);
                }
            }
        }

        for app in &self.apps {
            for dependency in &app.dependencies {
                if dependency.trim().is_empty() {
                    errors.push(format!("app `{}` has an empty dependency", app.id));
                    continue;
                }
                if dependency == &app.id {
                    errors.push(format!("app `{}` depends on itself", app.id));
                    continue;
                }
                let known = app_ids.contains(dependency)
                    || SYSTEM_DEPENDENCIES.contains(&dependency.as_str());
                if !known {
                    errors.push(format!(
                        "app `{}` references unknown dependency `{}`",
                        app.id, dependency
                    ));
                }
            }
        }

        detect_dependency_cycles(&self.apps, &app_ids, &mut errors);

        if errors.is_empty() {
            Ok(())
        } else {
            Err(CatalogError::Validation(errors))
        }
    }
}

fn detect_dependency_cycles(apps: &[App], app_ids: &BTreeSet<String>, errors: &mut Vec<String>) {
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for app in apps {
        let deps = app
            .dependencies
            .iter()
            .filter(|dependency| {
                dependency.as_str() != app.id && app_ids.contains(dependency.as_str())
            })
            .cloned()
            .collect();
        edges.insert(app.id.clone(), deps);
    }

    fn visit(
        node: &str,
        edges: &BTreeMap<String, Vec<String>>,
        marks: &mut BTreeMap<String, u8>,
        stack: &mut Vec<String>,
        errors: &mut Vec<String>,
    ) {
        match marks.get(node).copied() {
            Some(2) => return,
            Some(1) => {
                if let Some(position) = stack.iter().position(|entry| entry == node) {
                    let mut cycle: Vec<String> = stack[position..].to_vec();
                    cycle.push(node.to_string());
                    errors.push(format!("dependency cycle detected: {}", cycle.join(" -> ")));
                }
                return;
            }
            _ => {}
        }
        marks.insert(node.to_string(), 1);
        stack.push(node.to_string());
        if let Some(dependencies) = edges.get(node) {
            for dependency in dependencies {
                if edges.contains_key(dependency) {
                    visit(dependency, edges, marks, stack, errors);
                }
            }
        }
        stack.pop();
        marks.insert(node.to_string(), 2);
    }

    let mut marks = BTreeMap::new();
    let mut stack = Vec::new();
    for node in edges.keys() {
        visit(node, &edges, &mut marks, &mut stack, errors);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_app(id: &str, category: &str) -> App {
        App {
            id: id.to_string(),
            name: id.to_string(),
            description: "test app".to_string(),
            guide_url: None,
            category: category.to_string(),
            ram_mib: 128,
            ram_note: None,
            deployment_options: Vec::new(),
            features: Vec::new(),
            install_modes: default_install_modes(),
            default_mode: InstallMode::Docker,
            min_disk_mib: 1024,
            supported_os: vec!["debian-12".to_string()],
            ports: vec![PortMapping::new(8080, 8080)],
            volumes: vec!["/tmp/a:/data".to_string()],
            volume_owner: None,
            dependencies: vec!["docker".to_string()],
            healthcheck: Some(Healthcheck {
                command: "true".to_string(),
                interval_seconds: 30,
            }),
            uninstall: vec![UninstallStep::DockerRmForce {
                target: id.to_string(),
            }],
            image: "example/app:latest".to_string(),
            sudo: false,
            optional: false,
            hardware_transcoding: false,
        }
    }

    fn base_catalog(apps: Vec<App>) -> Catalog {
        Catalog {
            version: 1,
            categories: vec![Category {
                id: "web".to_string(),
                name: "Web".to_string(),
            }],
            apps,
        }
    }

    #[test]
    fn guide_url_requires_https_and_a_host() {
        for invalid in ["http://example.com", "https://", "https://bad host/path"] {
            let mut app = base_app("demo", "web");
            app.guide_url = Some(invalid.to_string());
            assert!(base_catalog(vec![app]).validate().is_err());
        }
        let mut app = base_app("demo", "web");
        app.guide_url = Some("https://example.com/guide".to_string());
        assert!(base_catalog(vec![app]).validate().is_ok());
    }

    #[test]
    fn accepts_valid_catalog() {
        let catalog = base_catalog(vec![base_app("demo", "web")]);
        assert!(catalog.validate().is_ok());
    }

    #[test]
    fn rejects_unknown_category() {
        let catalog = base_catalog(vec![base_app("demo", "missing")]);
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn rejects_ram_above_baseline() {
        let mut app = base_app("demo", "web");
        app.ram_mib = MIN_HOST_RAM_MIB + 1;
        let catalog = base_catalog(vec![app]);
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn rejects_unsupported_os() {
        let mut app = base_app("demo", "web");
        app.supported_os = vec!["arch-linux".to_string()];
        let catalog = base_catalog(vec![app]);
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn rejects_nonconforming_docker_and_shell_uninstall_commands() {
        #[derive(Debug, Deserialize)]
        struct Holder {
            step: UninstallStep,
        }

        for bad in [
            "docker rm -f other",
            "docker rm --force other",
            "docker rm demo",
            "docker rm -f demo extra",
            "sudo docker rm -f demo",
            "docker --context local rm -f demo",
            "sh -c \"docker rm -f demo\"",
            "docker stop demo",
            "docker rm -f demo; echo done",
            "docker rm -f demo | cat",
            "docker rm -f demo && true",
            "docker rm -f demo $HOME",
            "docker rm -f demo `id`",
            "docker rm -f demo > /tmp/out",
            "docker rm -f demo < /tmp/in",
            "docker rm -f demo\necho done",
            "rm -rf /tmp/demo; rm -rf /",
            "rm -rf relative/path",
            "rm -rf /tmp/../etc",
            "systemctl disable --now demo.service; reboot",
        ] {
            let holder: Holder = toml::from_str(&format!("step = {bad:?}")).unwrap();
            let mut app = base_app("demo", "web");
            app.uninstall = vec![holder.step];
            let err = base_catalog(vec![app]).validate().unwrap_err().to_string();
            assert!(
                err.contains("not an allowlisted canonical uninstall command")
                    || err.contains("forbidden shell metacharacters")
                    || err.contains("must remove the managed container")
                    || err.contains("must use an absolute path")
                    || err.contains("must not contain relative traversal segments"),
                "bad command `{bad}` should be rejected explicitly: {err}"
            );
        }

        for good in [
            "docker rm -f demo",
            "docker rm --force demo",
            "rm -rf /tmp/demo",
            "rm -f /tmp/demo",
            "systemctl disable --now demo.service",
            "systemctl disable demo.service",
            "systemctl stop demo.service",
        ] {
            let holder: Holder = toml::from_str(&format!("step = {good:?}")).unwrap();
            let mut app = base_app("demo", "web");
            app.uninstall = vec![holder.step];
            assert!(
                base_catalog(vec![app]).validate().is_ok(),
                "valid uninstall command `{good}` should be accepted"
            );
        }
    }

    #[test]
    fn normalizes_uninstall_paths_and_rejects_root_and_option_like_units() {
        #[derive(Debug, Deserialize)]
        struct Holder {
            step: UninstallStep,
        }

        for bad_path in ["///", "/.", "/var/.."] {
            for (command, kind) in [("rm -rf", "rm_rf"), ("rm -f", "rm_f")] {
                let string_form = format!("step = {:?}", format!("{command} {bad_path}"));
                let holder: Holder = toml::from_str(&string_form).unwrap();
                assert!(
                    holder.step.validate_for_app("demo").is_err(),
                    "string path `{bad_path}` should be rejected"
                );

                let structured_form = format!("step = {{ kind = {kind:?}, path = {bad_path:?} }}");
                let holder: Holder = toml::from_str(&structured_form).unwrap();
                assert!(
                    holder.step.validate_for_app("demo").is_err(),
                    "structured `{kind}` path `{bad_path}` should be rejected"
                );
            }
        }

        for bad_unit in ["-foo", "--now", "demo..service", ".demo"] {
            for (command, kind) in [
                ("systemctl stop", "systemctl_stop"),
                ("systemctl disable", "systemctl_disable"),
                ("systemctl disable --now", "systemctl_disable_now"),
            ] {
                let string_form = format!("step = {:?}", format!("{command} {bad_unit}"));
                let holder: Holder = toml::from_str(&string_form).unwrap();
                assert!(
                    holder.step.validate_for_app("demo").is_err(),
                    "string unit `{bad_unit}` should be rejected"
                );

                let structured_form = format!("step = {{ kind = {kind:?}, unit = {bad_unit:?} }}");
                let holder: Holder = toml::from_str(&structured_form).unwrap();
                assert!(
                    holder.step.validate_for_app("demo").is_err(),
                    "structured `{kind}` unit `{bad_unit}` should be rejected"
                );
            }
        }

        for path in ["/tmp//./demo", "/tmp//demo"] {
            for step in [
                UninstallStep::RmRf {
                    path: path.to_string(),
                },
                UninstallStep::RmF {
                    path: path.to_string(),
                },
            ] {
                assert!(
                    step.validate_for_app("demo").is_ok(),
                    "normalized path `{path}` should be accepted"
                );
            }
        }

        for unit in ["demo.service", concat!("_demo", "@instance-1.service")] {
            for step in [
                UninstallStep::SystemctlStop {
                    unit: unit.to_string(),
                },
                UninstallStep::SystemctlDisable {
                    unit: unit.to_string(),
                },
                UninstallStep::SystemctlDisableNow {
                    unit: unit.to_string(),
                },
            ] {
                assert!(
                    step.validate_for_app("demo").is_ok(),
                    "unit `{unit}` should be accepted"
                );
            }
        }
    }

    #[test]
    fn host_mode_systemd_uninstall_steps_require_allowlisted_units() {
        let allowed = UninstallStep::SystemctlDisableNow {
            unit: "tuxup-sample.service".into(),
        };
        assert!(allowed.validate_for_app("sample").is_ok());
        let injected = UninstallStep::Unsupported {
            raw: "systemctl disable --now sample.service; rm -rf /".into(),
        };
        assert!(injected.validate_for_app("sample").is_err());
        let option_like = UninstallStep::SystemctlDisableNow {
            unit: "--all.service".into(),
        };
        assert!(option_like.validate_for_app("sample").is_err());
    }

    #[test]
    fn accepts_structured_uninstall_entries_and_rejects_invalid_shapes() {
        for (toml, expected) in [
            (
                "step = { kind = \"remove_managed_container\" }",
                UninstallStep::RemoveManagedContainer,
            ),
            (
                "step = { kind = \"rm_rf\", path = \"/tmp/demo\" }",
                UninstallStep::RmRf {
                    path: "/tmp/demo".to_string(),
                },
            ),
            (
                "step = { kind = \"rm_f\", path = \"/tmp/demo\" }",
                UninstallStep::RmF {
                    path: "/tmp/demo".to_string(),
                },
            ),
            (
                "step = { kind = \"systemctl_disable_now\", unit = \"demo.service\" }",
                UninstallStep::SystemctlDisableNow {
                    unit: "demo.service".to_string(),
                },
            ),
            (
                "step = { kind = \"systemctl_disable\", unit = \"demo.service\" }",
                UninstallStep::SystemctlDisable {
                    unit: "demo.service".to_string(),
                },
            ),
            (
                "step = { kind = \"systemctl_stop\", unit = \"demo.service\" }",
                UninstallStep::SystemctlStop {
                    unit: "demo.service".to_string(),
                },
            ),
        ] {
            #[derive(Debug, Deserialize)]
            struct Holder {
                step: UninstallStep,
            }

            let holder: Holder = toml::from_str(toml).unwrap();
            assert_eq!(holder.step, expected);
            let mut app = base_app("demo", "web");
            app.uninstall = vec![holder.step];
            assert!(base_catalog(vec![app]).validate().is_ok(), "{toml}");
        }

        for bad in [
            "step = { kind = \"unknown\" }",
            "step = { kind = \"remove_managed_container\", path = \"/tmp/demo\" }",
            "step = { kind = \"rm_rf\" }",
            "step = { kind = \"rm_rf\", path = \"relative\" }",
            "step = { kind = \"rm_rf\", path = \"/tmp/demo\", extra = true }",
            "step = { kind = \"systemctl_stop\", unit = \"demo;reboot\" }",
            "step = { kind = \"systemctl_stop\" }",
        ] {
            #[derive(Debug, Deserialize)]
            struct Holder {
                step: UninstallStep,
            }

            let holder: Holder = toml::from_str(bad).unwrap();
            let mut app = base_app("demo", "web");
            app.uninstall = vec![holder.step];
            assert!(
                base_catalog(vec![app]).validate().is_err(),
                "structured entry should be rejected: {bad}"
            );
        }
    }

    #[test]
    fn uninstall_steps_serialize_to_canonical_forms_and_roundtrip() {
        #[derive(Debug, Serialize, Deserialize)]
        struct Holder {
            step: UninstallStep,
        }

        for step in [
            UninstallStep::RemoveManagedContainer,
            UninstallStep::DockerRmForce {
                target: "demo".to_string(),
            },
            UninstallStep::RmRf {
                path: "/tmp/demo".to_string(),
            },
            UninstallStep::SystemctlDisableNow {
                unit: "demo.service".to_string(),
            },
        ] {
            let encoded = toml::to_string(&Holder { step: step.clone() }).unwrap();
            let decoded: Holder = toml::from_str(&encoded).unwrap();
            assert_eq!(decoded.step, step);
        }
        let structured = toml::to_string(&Holder {
            step: UninstallStep::RemoveManagedContainer,
        })
        .unwrap();
        assert!(structured.contains("kind = \"remove_managed_container\""));
        let command = toml::to_string(&Holder {
            step: UninstallStep::DockerRmForce {
                target: "demo".to_string(),
            },
        })
        .unwrap();
        assert!(command.contains("step = \"docker rm -f demo\""));
    }

    #[test]
    fn rejects_missing_uninstall() {
        let mut app = base_app("demo", "web");
        app.uninstall.clear();
        let catalog = base_catalog(vec![app]);
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn rejects_duplicate_ids() {
        let catalog = base_catalog(vec![base_app("demo", "web"), base_app("demo", "web")]);
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn rejects_unknown_dependency() {
        let mut app = base_app("demo", "web");
        app.dependencies = vec!["mystery".to_string()];
        let catalog = base_catalog(vec![app]);
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn rejects_volumes_with_empty_side() {
        for bad in [":/data", "/data:", ":", "no-colon"] {
            let mut app = base_app("demo", "web");
            app.volumes = vec![bad.to_string()];
            let catalog = base_catalog(vec![app]);
            assert!(
                catalog.validate().is_err(),
                "volume `{bad}` should be rejected"
            );
        }
    }

    #[test]
    fn accepts_volumes_with_options() {
        let mut app = base_app("demo", "web");
        app.volumes = vec!["/var/run/docker.sock:/var/run/docker.sock:ro".to_string()];
        let catalog = base_catalog(vec![app]);
        assert!(catalog.validate().is_ok());
    }

    #[test]
    fn rejects_self_dependency() {
        let mut app = base_app("demo", "web");
        app.dependencies = vec!["demo".to_string()];
        let catalog = base_catalog(vec![app]);
        let err = catalog.validate().unwrap_err().to_string();
        assert!(err.contains("depends on itself"), "{err}");
    }

    #[test]
    fn rejects_dependency_cycles() {
        let mut a = base_app("a", "web");
        a.dependencies = vec!["b".to_string()];
        let mut b = base_app("b", "web");
        b.dependencies = vec!["a".to_string()];
        let catalog = base_catalog(vec![a, b]);
        let err = catalog.validate().unwrap_err().to_string();
        assert!(err.contains("dependency cycle"), "{err}");
    }

    #[test]
    fn validates_healthcheck_interval_bounds() {
        for (interval, expected_ok) in [(0, false), (1, true), (3600, true), (3601, false)] {
            let mut app = base_app("demo", "web");
            app.healthcheck = Some(Healthcheck {
                command: "true".to_string(),
                interval_seconds: interval,
            });
            let catalog = base_catalog(vec![app]);
            assert_eq!(
                catalog.validate().is_ok(),
                expected_ok,
                "interval {interval}"
            );
        }
    }
    #[test]
    fn port_mappings_accept_loopback_bindings() {
        #[derive(Deserialize, Serialize)]
        struct Holder {
            port: PortMapping,
        }
        let holder: Holder = toml::from_str("port = \"127.0.0.1:3002:3000\"").unwrap();
        assert_eq!(
            holder.port,
            PortMapping::new_with_host_ip(3002, 3000, "127.0.0.1")
        );
        let serialized = toml::to_string(&holder).unwrap();
        let roundtrip: Holder = toml::from_str(&serialized).unwrap();
        assert_eq!(roundtrip.port, holder.port);
    }

    #[test]
    fn port_mappings_accept_integer_and_host_container_forms() {
        #[derive(Debug, Deserialize)]
        struct Holder {
            port: PortMapping,
        }

        let shorthand: Holder = toml::from_str("port = 8080").unwrap();
        assert_eq!(shorthand.port, PortMapping::new(8080, 8080));

        let explicit: Holder = toml::from_str("port = \"8080:80\"").unwrap();
        assert_eq!(explicit.port, PortMapping::new(8080, 80));

        for bad in [
            "port = \"8080\"",
            "port = \"a:80\"",
            "port = \"80:a\"",
            "port = \"80:81:82\"",
            "port = -1",
            "port = 70000",
        ] {
            assert!(
                toml::from_str::<Holder>(bad).is_err(),
                "port mapping should be rejected: {bad}"
            );
        }
    }

    #[test]
    fn port_mappings_serialize_compactly() {
        #[derive(Debug, Serialize)]
        struct Holder {
            port: PortMapping,
        }

        let shorthand = toml::to_string(&Holder {
            port: PortMapping::new(8080, 8080),
        })
        .unwrap();
        assert!(shorthand.contains("port = 8080"), "{shorthand}");

        let explicit = toml::to_string(&Holder {
            port: PortMapping::new(8080, 80),
        })
        .unwrap();
        assert!(explicit.contains("port = \"8080:80\""), "{explicit}");
    }

    #[test]
    fn port_mappings_support_tcp_and_udp_protocols() {
        #[derive(Debug, Deserialize)]
        struct Holder {
            port: PortMapping,
        }

        let udp_compact: Holder = toml::from_str("port = \"41641/udp\"").unwrap();
        assert_eq!(
            udp_compact.port,
            PortMapping::new_with_protocol(41641, 41641, PortProtocol::Udp)
        );

        let udp_explicit: Holder = toml::from_str("port = \"51820:51821/udp\"").unwrap();
        assert_eq!(
            udp_explicit.port,
            PortMapping::new_with_protocol(51820, 51821, PortProtocol::Udp)
        );

        let tcp_suffix: Holder = toml::from_str("port = \"8080/tcp\"").unwrap();
        assert_eq!(
            tcp_suffix.port,
            PortMapping::new_with_protocol(8080, 8080, PortProtocol::Tcp)
        );

        let explicit_tcp_suffix: Holder = toml::from_str("port = \"8080:80/tcp\"").unwrap();
        assert_eq!(explicit_tcp_suffix.port, PortMapping::new(8080, 80));

        for bad in [
            "port = \"8080/sctp\"",
            "port = \"8080/udp/extra\"",
            "port = \"/udp\"",
            "port = \"8080/\"",
            "port = \"8080:/udp\"",
            "port = \"80:81:82/udp\"",
        ] {
            assert!(
                toml::from_str::<Holder>(bad).is_err(),
                "port mapping should be rejected: {bad}"
            );
        }
    }

    #[test]
    fn port_mappings_serialize_protocols_compactly() {
        #[derive(Debug, Serialize)]
        struct Holder {
            port: PortMapping,
        }

        let compact_tcp = toml::to_string(&Holder {
            port: PortMapping::new(8080, 8080),
        })
        .unwrap();
        assert!(compact_tcp.contains("port = 8080"), "{compact_tcp}");

        let explicit_tcp = toml::to_string(&Holder {
            port: PortMapping::new(8080, 80),
        })
        .unwrap();
        assert!(
            explicit_tcp.contains("port = \"8080:80\""),
            "{explicit_tcp}"
        );

        let compact_udp = toml::to_string(&Holder {
            port: PortMapping::new_with_protocol(41641, 41641, PortProtocol::Udp),
        })
        .unwrap();
        assert!(
            compact_udp.contains("port = \"41641/udp\""),
            "{compact_udp}"
        );

        let explicit_udp = toml::to_string(&Holder {
            port: PortMapping::new_with_protocol(8080, 80, PortProtocol::Udp),
        })
        .unwrap();
        assert!(
            explicit_udp.contains("port = \"8080:80/udp\""),
            "{explicit_udp}"
        );
    }

    #[test]
    fn rejects_invalid_and_duplicate_host_port_mappings() {
        let mut app = base_app("demo", "web");
        app.ports = vec![PortMapping::new(8080, 80), PortMapping::new(8080, 81)];
        let catalog = base_catalog(vec![app.clone()]);
        assert!(catalog.validate().is_err());

        app.ports = vec![
            PortMapping::new(8080, 80),
            PortMapping::new_with_protocol(8080, 81, PortProtocol::Udp),
        ];
        assert!(base_catalog(vec![app.clone()]).validate().is_ok());

        app.ports = vec![
            PortMapping::new_with_protocol(8080, 80, PortProtocol::Udp),
            PortMapping::new_with_protocol(8080, 81, PortProtocol::Udp),
        ];
        assert!(base_catalog(vec![app.clone()]).validate().is_err());

        app.ports = vec![PortMapping::new(0, 80)];
        let catalog = base_catalog(vec![app.clone()]);
        assert!(catalog.validate().is_err());

        app.ports = vec![PortMapping::new(80, 0)];
        let catalog = base_catalog(vec![app]);
        assert!(catalog.validate().is_err());
    }
}
