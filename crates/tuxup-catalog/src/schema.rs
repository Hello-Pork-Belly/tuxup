use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::CatalogError;

/// The 2 GiB VPS RAM baseline used for catalog validation.
pub const MIN_HOST_RAM_MIB: u32 = 2048;
/// Lower bound for a meaningful per-app recommendation.
pub const MIN_APP_RAM_MIB: u32 = 32;
/// Supported OS identifiers shared with the core OS gate.
pub const SUPPORTED_OS_IDS: [&str; 2] = ["debian-12", "ubuntu-24.04"];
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortMapping {
    pub host: u16,
    pub container: u16,
    pub protocol: PortProtocol,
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
        }
    }
}

impl fmt::Display for PortMapping {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.protocol {
            PortProtocol::Tcp => write!(f, "{}:{}", self.host, self.container),
            PortProtocol::Udp => write!(f, "{}:{}/udp", self.host, self.container),
        }
    }
}

impl Serialize for PortMapping {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match (self.host == self.container, self.protocol) {
            (true, PortProtocol::Tcp) => serializer.serialize_u16(self.host),
            (true, PortProtocol::Udp) => serializer.serialize_str(&format!("{}/udp", self.host)),
            (false, PortProtocol::Tcp) => serializer.serialize_str(&self.to_string()),
            (false, PortProtocol::Udp) => serializer.serialize_str(&self.to_string()),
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

                let (host, container) = match port_part.split_once(':') {
                    Some((host, container)) => {
                        if container.contains(':') {
                            return Err(E::custom(format!(
                                "port `{value}` must contain at most one `:`"
                            )));
                        }
                        (host, container)
                    }
                    None if has_protocol => (port_part, port_part),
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
                Ok(PortMapping::new_with_protocol(host, container, protocol))
            }
        }

        deserializer.deserialize_any(PortMappingVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub ram_mib: u32,
    #[serde(default)]
    pub ram_note: Option<String>,
    pub supported_os: Vec<String>,
    #[serde(default)]
    pub ports: Vec<PortMapping>,
    #[serde(default)]
    pub volumes: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub healthcheck: Option<Healthcheck>,
    #[serde(default)]
    pub uninstall: Vec<String>,
    pub image: String,
    #[serde(default)]
    pub sudo: bool,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub hardware_transcoding: bool,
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
            if app.image.trim().is_empty() {
                errors.push(format!("app `{}` must declare an image", app.id));
            }
            if !category_ids.contains(&app.category) {
                errors.push(format!(
                    "app `{}` references unknown category `{}`",
                    app.id, app.category
                ));
            }
            if app.ram_mib < MIN_APP_RAM_MIB {
                errors.push(format!(
                    "app `{}` ram_mib {} is below the {} MiB minimum",
                    app.id, app.ram_mib, MIN_APP_RAM_MIB
                ));
            }
            if app.ram_mib > MIN_HOST_RAM_MIB {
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
            for command in &app.uninstall {
                if command.trim().is_empty() {
                    errors.push(format!("app `{}` has an empty uninstall action", app.id));
                } else if invokes_docker_rm_command(command)
                    && !is_managed_container_remove_command(&app.id, command)
                {
                    errors.push(format!(
                        "app `{}` uninstall command `{command}` must remove the managed container as `docker rm -f {}` or `docker rm --force {}`",
                        app.id, app.id, app.id
                    ));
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

pub(crate) fn invokes_docker_rm_command(command: &str) -> bool {
    let tokens: Vec<&str> = command
        .split_whitespace()
        .map(|token| token.trim_matches(|c| matches!(c, '"' | '\'' | ';' | '(' | ')')))
        .filter(|token| !token.is_empty())
        .collect();
    tokens.iter().enumerate().any(|(index, token)| {
        let program = token.rsplit('/').next().unwrap_or(token);
        program == "docker"
            && tokens[index + 1..]
                .iter()
                .any(|later| *later == "rm" || later.starts_with("rm;"))
    })
}

pub(crate) fn is_managed_container_remove_command(app_id: &str, command: &str) -> bool {
    let tokens: Vec<&str> = command.split_whitespace().collect();
    matches!(
        tokens.as_slice(),
        ["docker", "rm", "-f", target] | ["docker", "rm", "--force", target]
            if *target == app_id
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_app(id: &str, category: &str) -> App {
        App {
            id: id.to_string(),
            name: id.to_string(),
            description: "test app".to_string(),
            category: category.to_string(),
            ram_mib: 128,
            ram_note: None,
            supported_os: vec!["debian-12".to_string()],
            ports: vec![PortMapping::new(8080, 8080)],
            volumes: vec!["/tmp/a:/data".to_string()],
            dependencies: vec!["docker".to_string()],
            healthcheck: Some(Healthcheck {
                command: "true".to_string(),
                interval_seconds: 30,
            }),
            uninstall: vec![format!("docker rm -f {id}")],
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
    fn rejects_nonconforming_docker_rm_uninstall_commands() {
        for bad in [
            "docker rm -f other",
            "docker rm --force other",
            "docker rm demo",
            "docker rm -f demo extra",
            "sudo docker rm -f demo",
            "docker --context local rm -f demo",
            "sh -c \"docker rm -f demo\"",
        ] {
            let mut app = base_app("demo", "web");
            app.uninstall = vec![bad.to_string()];
            let err = base_catalog(vec![app]).validate().unwrap_err().to_string();
            assert!(
                err.contains("docker rm -f demo") || err.contains("managed container"),
                "bad command `{bad}` should be rejected explicitly: {err}"
            );
        }

        for good in [
            "docker rm -f demo",
            "docker rm --force demo",
            "rm -rf /tmp/demo",
        ] {
            let mut app = base_app("demo", "web");
            app.uninstall = vec![good.to_string()];
            assert!(
                base_catalog(vec![app]).validate().is_ok(),
                "valid uninstall command `{good}` should be accepted"
            );
        }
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
