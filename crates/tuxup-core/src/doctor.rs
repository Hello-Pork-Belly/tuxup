use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::{os::OsInfo, state::StateFile};

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DoctorStatus {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub id: String,
    pub status: DoctorStatus,
    pub summary: String,
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    pub overall: DoctorStatus,
    pub checks: Vec<DoctorCheck>,
}

pub trait DoctorProbes {
    fn os_info(&self) -> Result<OsInfo, String>;
    fn architecture(&self) -> String;
    fn memory_bytes(&self) -> Result<(u64, u64), String>;
    fn free_disk_bytes(&self) -> Result<u64, String>;
    fn docker_ready(&self) -> Result<(), String>;
    fn authorized_keys_nonempty(&self) -> bool;
    fn state_readable(&self) -> Result<(), String>;
}

pub struct SystemDoctorProbes {
    pub state_path: std::path::PathBuf,
    pub authorized_keys: std::path::PathBuf,
}

impl DoctorProbes for SystemDoctorProbes {
    fn os_info(&self) -> Result<OsInfo, String> {
        std::fs::read_to_string("/etc/os-release")
            .map_err(|e| e.to_string())
            .and_then(|s| OsInfo::parse(&s).map_err(|e| e.to_string()))
    }
    fn architecture(&self) -> String {
        std::env::consts::ARCH.to_string()
    }
    fn memory_bytes(&self) -> Result<(u64, u64), String> {
        let text = std::fs::read_to_string("/proc/meminfo").map_err(|e| e.to_string())?;
        let value = |key: &str| {
            text.lines()
                .find_map(|line| {
                    line.strip_prefix(key)?
                        .split_whitespace()
                        .next()?
                        .parse::<u64>()
                        .ok()
                })
                .map(|kb| kb * 1024)
                .ok_or_else(|| "memory information unavailable".to_string())
        };
        Ok((value("MemTotal:")?, value("MemAvailable:")?))
    }
    fn free_disk_bytes(&self) -> Result<u64, String> {
        let path = if Path::new("/var").exists() {
            "/var"
        } else {
            "/"
        };
        let output = Command::new("df")
            .args(["-Pk", path])
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err("disk information unavailable".into());
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let kb = text
            .lines()
            .nth(1)
            .and_then(|line| line.split_whitespace().nth(3))
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or_else(|| "disk information unavailable".to_string())?;
        Ok(kb * 1024)
    }
    fn docker_ready(&self) -> Result<(), String> {
        let binary = Command::new("docker")
            .arg("--version")
            .output()
            .map_err(|_| "docker binary unavailable".to_string())?;
        if !binary.status.success() {
            return Err("docker binary unavailable".into());
        }
        let compose = Command::new("docker")
            .args(["compose", "version"])
            .output()
            .map_err(|_| "docker compose unavailable".to_string())?;
        if !compose.status.success() {
            return Err("docker compose unavailable".into());
        }
        let daemon = Command::new("docker")
            .args(["info", "--format", "{{.ServerVersion}}"])
            .output()
            .map_err(|_| "docker daemon is not responding".to_string())?;
        if !daemon.status.success() {
            return Err("docker daemon is not responding".into());
        }
        Ok(())
    }
    fn authorized_keys_nonempty(&self) -> bool {
        std::fs::metadata(&self.authorized_keys).is_ok_and(|m| m.is_file() && m.len() > 0)
    }
    fn state_readable(&self) -> Result<(), String> {
        StateFile::load(&self.state_path)
            .map(|_| ())
            .map_err(|_| "state file is missing or damaged".into())
    }
}

fn check(id: &str, status: DoctorStatus, summary: &str, hint: Option<&str>) -> DoctorCheck {
    DoctorCheck {
        id: id.into(),
        status,
        summary: summary.into(),
        hint: hint.map(str::to_string),
        remediation: match status {
            DoctorStatus::Pass => None,
            DoctorStatus::Warn | DoctorStatus::Fail => Some(remediation(id).to_string()),
        },
    }
}

fn remediation(id: &str) -> &'static str {
    match id {
        "os" => "Review supported operating systems before migrating; run tuxup doctor again after the host change.",
        "architecture" => "Use x86_64 or aarch64 for the tested release binaries.",
        "memory" => "Review host memory usage and capacity before installing applications.",
        "disk" => "Review free space on / or /var and free space before installing applications.",
        "docker" => "Review `tuxup docker install --dry-run`; install Docker only after reviewing the plan.",
        "ssh_keys" => "Review SSH access and add a trusted public key before running `tuxup harden`.",
        "state" => "Inspect the tuxup state file and restore a known-good copy before retrying.",
        _ => "Review the check details and verify the host before making changes.",
    }
}

pub fn diagnose(probes: &impl DoctorProbes) -> DoctorReport {
    let os = probes.os_info();
    let os_check = match &os {
        Ok(info) if crate::os::SupportedOs::from_info(info).is_ok() => {
            check("os", DoctorStatus::Pass, "Supported operating system", None)
        }
        Ok(_) => check(
            "os",
            DoctorStatus::Fail,
            "Unsupported operating system",
            Some("Use Debian 12, Ubuntu 22.04, or Ubuntu 24.04."),
        ),
        Err(_) => check(
            "os",
            DoctorStatus::Fail,
            "Operating system information is unavailable",
            Some("Check that /etc/os-release is readable."),
        ),
    };
    let arch = probes.architecture();
    let arch_check = if ["x86_64", "aarch64"].contains(&arch.as_str()) {
        check(
            "architecture",
            DoctorStatus::Pass,
            "Supported CPU architecture",
            None,
        )
    } else {
        check(
            "architecture",
            DoctorStatus::Warn,
            "CPU architecture is not in the tested set",
            Some("Use x86_64 or aarch64 for the best-supported experience."),
        )
    };
    let (memory_check, disk_check) = match probes.memory_bytes() {
        Ok((total, available)) => (
            if total < GIB || available < GIB {
                check(
                    "memory",
                    DoctorStatus::Warn,
                    "Available memory capacity is below 1 GiB",
                    Some("A server with at least 1 GiB RAM is recommended."),
                )
            } else {
                check(
                    "memory",
                    DoctorStatus::Pass,
                    "Memory capacity is sufficient",
                    None,
                )
            },
            check(
                "disk",
                DoctorStatus::Pass,
                "Disk capacity will be checked separately",
                None,
            ),
        ),
        Err(_) => (
            check(
                "memory",
                DoctorStatus::Warn,
                "Memory information is unavailable",
                Some("Check host memory reporting."),
            ),
            check(
                "disk",
                DoctorStatus::Warn,
                "Disk space could not be verified",
                Some("Check free space on / or /var."),
            ),
        ),
    };
    let mut checks = vec![os_check, arch_check, memory_check, disk_check];
    match probes.free_disk_bytes() {
        Ok(bytes) if bytes < 5 * GIB => {
            checks[3] = check(
                "disk",
                DoctorStatus::Warn,
                "Free disk space is below 5 GiB",
                Some("Free disk space on / or /var before installing applications."),
            )
        }
        Ok(_) => {
            checks[3] = check(
                "disk",
                DoctorStatus::Pass,
                "Free disk space is sufficient",
                None,
            )
        }
        Err(_) => {
            checks[3] = check(
                "disk",
                DoctorStatus::Warn,
                "Disk space could not be verified",
                Some("Check free space on / or /var."),
            )
        }
    }
    checks.push(match probes.docker_ready() {
        Ok(()) => check(
            "docker",
            DoctorStatus::Pass,
            "Docker, Compose, and daemon are ready",
            None,
        ),
        Err(_) => check(
            "docker",
            DoctorStatus::Warn,
            "Docker or Compose is unavailable",
            Some("Run tuxup docker install, then check that the daemon is running."),
        ),
    });
    checks.push(if probes.authorized_keys_nonempty() {
        check(
            "ssh_keys",
            DoctorStatus::Pass,
            "A non-empty authorized_keys file is available",
            None,
        )
    } else {
        check(
            "ssh_keys",
            DoctorStatus::Warn,
            "A non-empty authorized_keys file was not found",
            Some("Add a public key before running tuxup harden."),
        )
    });
    checks.push(match probes.state_readable() {
        Ok(()) => check(
            "state",
            DoctorStatus::Pass,
            "State file is readable and undamaged",
            None,
        ),
        Err(_) => check(
            "state",
            DoctorStatus::Fail,
            "State file is missing, unreadable, or damaged",
            Some("Inspect or restore the tuxup state file before continuing."),
        ),
    });
    let overall = if checks.iter().any(|c| c.status == DoctorStatus::Fail) {
        DoctorStatus::Fail
    } else if checks.iter().any(|c| c.status == DoctorStatus::Warn) {
        DoctorStatus::Warn
    } else {
        DoctorStatus::Pass
    };
    DoctorReport { overall, checks }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fake {
        os: Result<OsInfo, String>,
        arch: String,
        memory: Result<(u64, u64), String>,
        disk: Result<u64, String>,
        docker: Result<(), String>,
        keys: bool,
        state: Result<(), String>,
    }
    impl DoctorProbes for Fake {
        fn os_info(&self) -> Result<OsInfo, String> {
            self.os.clone()
        }
        fn architecture(&self) -> String {
            self.arch.clone()
        }
        fn memory_bytes(&self) -> Result<(u64, u64), String> {
            self.memory.clone()
        }
        fn free_disk_bytes(&self) -> Result<u64, String> {
            self.disk.clone()
        }
        fn docker_ready(&self) -> Result<(), String> {
            self.docker.clone()
        }
        fn authorized_keys_nonempty(&self) -> bool {
            self.keys
        }
        fn state_readable(&self) -> Result<(), String> {
            self.state.clone()
        }
    }
    fn healthy() -> Fake {
        Fake {
            os: Ok(OsInfo {
                id: "debian".into(),
                version_id: "12".into(),
                pretty_name: "Debian 12".into(),
            }),
            arch: "x86_64".into(),
            memory: Ok((2 * GIB, GIB)),
            disk: Ok(10 * GIB),
            docker: Ok(()),
            keys: true,
            state: Ok(()),
        }
    }
    #[test]
    fn all_pass_and_aggregate_warn_fail() {
        assert_eq!(diagnose(&healthy()).overall, DoctorStatus::Pass);
        let mut f = healthy();
        f.arch = "riscv64".into();
        assert_eq!(diagnose(&f).overall, DoctorStatus::Warn);
        f.state = Err("bad".into());
        assert_eq!(diagnose(&f).overall, DoctorStatus::Fail);
    }
    #[test]
    fn remediation_is_present_for_warn_fail_and_omitted_for_pass() {
        let healthy_report = diagnose(&healthy());
        assert!(healthy_report
            .checks
            .iter()
            .all(|check| check.remediation.is_none()));
        let pass_json = serde_json::to_value(&healthy_report.checks[0]).unwrap();
        assert!(pass_json.get("remediation").is_none());

        let mut f = healthy();
        f.os = Err("missing".into());
        f.docker = Err("unavailable".into());
        let report = diagnose(&f);
        assert!(report
            .checks
            .iter()
            .filter(|check| check.status != DoctorStatus::Pass)
            .all(|check| check
                .remediation
                .as_ref()
                .is_some_and(|hint| !hint.is_empty())));
        let failed = serde_json::to_value(&report.checks[0]).unwrap();
        assert!(failed["remediation"].as_str().is_some());
    }

    #[test]
    fn each_probe_maps_to_expected_status() {
        let mut f = healthy();
        f.os = Err("missing".into());
        assert_eq!(diagnose(&f).checks[0].status, DoctorStatus::Fail);
        f = healthy();
        f.memory = Ok((GIB - 1, 0));
        assert_eq!(diagnose(&f).checks[2].status, DoctorStatus::Warn);
        f = healthy();
        f.disk = Ok(5 * GIB - 1);
        assert_eq!(diagnose(&f).checks[3].status, DoctorStatus::Warn);
        f = healthy();
        f.docker = Err("offline".into());
        assert_eq!(diagnose(&f).checks[4].status, DoctorStatus::Warn);
        f = healthy();
        f.keys = false;
        assert_eq!(diagnose(&f).checks[5].status, DoctorStatus::Warn);
        f = healthy();
        f.state = Err("bad".into());
        assert_eq!(diagnose(&f).checks[6].status, DoctorStatus::Fail);
    }
}
