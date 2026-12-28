//! Read-only host fit checks used before an application plan is confirmed.
use std::collections::BTreeSet;
use std::fs;

/// Hardware and platform facts required for an application fit check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSnapshot {
    pub ram_mib: u64,
    pub swap_mib: u64,
    pub disk_free_mib: u64,
    pub architecture: String,
    pub supported_os: bool,
    pub listening_ports: BTreeSet<u16>,
}

/// Injectable source of host facts, allowing deterministic offline tests.
pub trait HostProbe {
    fn snapshot(&self) -> Result<HostSnapshot, String>;
}

/// Probe the current Linux host without changing it.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemHostProbe;

impl HostProbe for SystemHostProbe {
    fn snapshot(&self) -> Result<HostSnapshot, String> {
        let meminfo = fs::read_to_string("/proc/meminfo").map_err(|e| e.to_string())?;
        let value = |name: &str| -> u64 {
            meminfo
                .lines()
                .find_map(|line| {
                    let (key, rest) = line.split_once(':')?;
                    (key == name)
                        .then(|| rest.split_whitespace().next()?.parse::<u64>().ok())
                        .flatten()
                })
                .unwrap_or(0)
                / 1024
        };
        let disk = std::process::Command::new("df")
            .args(["-Pm", "/", "/var"])
            .output()
            .map_err(|e| e.to_string())?;
        if !disk.status.success() {
            return Err("unable to read free disk space".into());
        }
        let disk_free_mib = String::from_utf8_lossy(&disk.stdout)
            .lines()
            .skip(1)
            .filter_map(|line| line.split_whitespace().nth(3)?.parse::<u64>().ok())
            .min()
            .unwrap_or(0);
        let mut listening_ports = BTreeSet::new();
        for path in [
            "/proc/net/tcp",
            "/proc/net/tcp6",
            "/proc/net/udp",
            "/proc/net/udp6",
        ] {
            if let Ok(contents) = fs::read_to_string(path) {
                for line in contents.lines().skip(1) {
                    let fields: Vec<_> = line.split_whitespace().collect();
                    if fields
                        .get(3)
                        .is_some_and(|state| *state == "0A" || *state == "07")
                    {
                        if let Some(port) = fields
                            .get(1)
                            .and_then(|local| local.rsplit_once(':'))
                            .and_then(|(_, p)| u16::from_str_radix(p, 16).ok())
                        {
                            listening_ports.insert(port);
                        }
                    }
                }
            }
        }
        let os_release = fs::read_to_string("/etc/os-release").unwrap_or_default();
        let os_id = os_release_value(&os_release, "ID");
        let version_id = os_release_value(&os_release, "VERSION_ID");
        let supported_os = supported_release(&os_id, &version_id);
        Ok(HostSnapshot {
            ram_mib: value("MemAvailable"),
            swap_mib: value("SwapFree"),
            disk_free_mib,
            architecture: std::env::consts::ARCH.to_string(),
            supported_os,
            listening_ports,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitTier {
    Recommended,
    Warning,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FitReport {
    pub tier: FitTier,
    pub reasons: Vec<String>,
}

fn os_release_value(contents: &str, key: &str) -> String {
    contents
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then(|| {
                let value = value.trim();
                value
                    .strip_prefix('"')
                    .and_then(|value| value.strip_suffix('"'))
                    .or_else(|| {
                        value
                            .strip_prefix('\'')
                            .and_then(|value| value.strip_suffix('\''))
                    })
                    .unwrap_or(value)
                    .to_string()
            })
        })
        .unwrap_or_default()
}

/// Supported releases mirror the catalog and execution gate exactly.
pub fn supported_release(os_id: &str, version_id: &str) -> bool {
    matches!(
        (os_id, version_id),
        ("debian", "12") | ("ubuntu", "22.04") | ("ubuntu", "24.04")
    )
}

/// Evaluate host fit using app-specific guarded minimums for heavy presets.
pub fn check_app_fit(
    host: &HostSnapshot,
    app_id: &str,
    ram_mib: u64,
    min_disk_mib: u64,
    ports: &[u16],
) -> FitReport {
    let mut report = check_fit(host, ram_mib, min_disk_mib, ports);
    let required_ram = match app_id {
        "n8n" => 2048,
        "halo" | "immich" => 4096,
        _ => 0,
    };
    if required_ram > 0 && host.ram_mib < required_ram {
        report.reasons.push(format!(
            "{app_id} recommends at least {required_ram} MiB host RAM"
        ));
        if report.tier == FitTier::Recommended {
            report.tier = FitTier::Warning;
        }
    }
    report
}

/// Evaluate available host resources against an application's recommendations.
pub fn check_fit(
    host: &HostSnapshot,
    recommended_ram_mib: u64,
    min_disk_mib: u64,
    ports: &[u16],
) -> FitReport {
    let mut reasons = Vec::new();
    if !host.supported_os {
        reasons.push("unsupported operating system".into());
    }
    if !matches!(host.architecture.as_str(), "x86_64" | "aarch64") {
        reasons.push("unsupported CPU architecture".into());
    }
    if host.disk_free_mib < min_disk_mib {
        reasons.push("disk space is below the application minimum".into());
    }
    let blocked = !reasons.is_empty();
    if host.ram_mib.saturating_add(host.swap_mib) < recommended_ram_mib {
        reasons.push(format!(
            "available memory plus swap is {} MiB; recommended is {} MiB",
            host.ram_mib.saturating_add(host.swap_mib),
            recommended_ram_mib
        ));
    }
    if host.disk_free_mib < min_disk_mib.saturating_mul(2) {
        reasons.push("disk space is tight; stability may be affected".into());
    }
    let conflicts: Vec<_> = ports
        .iter()
        .filter(|port| host.listening_ports.contains(port))
        .collect();
    if !conflicts.is_empty() {
        reasons.push(format!("application ports may be occupied: {conflicts:?}"));
    }
    FitReport {
        tier: if blocked {
            FitTier::Blocked
        } else if !reasons.is_empty() {
            FitTier::Warning
        } else {
            FitTier::Recommended
        },
        reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct MockProbe(HostSnapshot);
    impl HostProbe for MockProbe {
        fn snapshot(&self) -> Result<HostSnapshot, String> {
            Ok(self.0.clone())
        }
    }
    fn host() -> HostSnapshot {
        HostSnapshot {
            ram_mib: 4096,
            swap_mib: 1024,
            disk_free_mib: 20000,
            architecture: "x86_64".into(),
            supported_os: true,
            listening_ports: BTreeSet::new(),
        }
    }
    #[test]
    fn probe_is_injectable_and_recommended() {
        let p = MockProbe(host());
        assert_eq!(
            check_fit(&p.snapshot().unwrap(), 2048, 1024, &[8080]).tier,
            FitTier::Recommended
        );
    }
    #[test]
    fn heavy_presets_warn_below_host_ram_recommendation_even_with_swap() {
        let mut h = host();
        h.ram_mib = 1536;
        h.swap_mib = 8192;
        assert_eq!(
            check_app_fit(&h, "n8n", 1024, 1024, &[]).tier,
            FitTier::Warning
        );
        assert_eq!(
            check_app_fit(&h, "halo", 4096, 1024, &[]).tier,
            FitTier::Warning
        );
        h.ram_mib = 4096;
        assert_eq!(
            check_app_fit(&h, "halo", 4096, 1024, &[]).tier,
            FitTier::Recommended
        );
    }

    #[test]
    fn low_memory_and_conflict_warn() {
        let mut h = host();
        h.ram_mib = 256;
        h.listening_ports.insert(8080);
        assert_eq!(check_fit(&h, 2048, 1024, &[8080]).tier, FitTier::Warning);
    }
    #[test]
    fn os_release_values_trim_whitespace_and_both_quote_styles() {
        let contents = "ID = 'ubuntu'\nVERSION_ID=\"24.04\"\n";
        assert_eq!(os_release_value(contents, "ID"), "ubuntu");
        assert_eq!(os_release_value(contents, "VERSION_ID"), "24.04");
    }

    #[test]
    fn supported_release_rules_are_exact() {
        assert!(supported_release("debian", "12"));
        assert!(supported_release("ubuntu", "22.04"));
        assert!(supported_release("ubuntu", "24.04"));
        assert!(!supported_release("debian", "13"));
        assert!(!supported_release("ubuntu", "25.04"));
        assert!(!supported_release("fedora", "40"));
    }

    #[test]
    fn unsupported_architecture_blocks() {
        let mut h = host();
        h.architecture = "riscv64".into();
        assert_eq!(check_fit(&h, 2048, 1024, &[]).tier, FitTier::Blocked);
    }

    #[test]
    fn unsupported_and_absolute_disk_shortage_block() {
        let mut h = host();
        h.supported_os = false;
        h.disk_free_mib = 10;
        assert_eq!(check_fit(&h, 2048, 1024, &[]).tier, FitTier::Blocked);
    }
}
