use crate::{Action, IdempotencyCheck, Plan, Step};
use std::path::PathBuf;

pub const JELLYFIN_MEMORY_LIMIT_MIB: u32 = 512;

pub fn render_compose_service() -> String {
    "services:\n  jellyfin:\n    image: jellyfin/jellyfin:latest\n    container_name: jellyfin\n    restart: unless-stopped\n    labels:\n      managed-by: tuxup\n      tuxup.app: jellyfin\n    mem_limit: 512m\n    memswap_limit: 512m\n    oom_score_adj: 100\n    environment:\n      MALLOC_TRIM_THRESHOLD_: \"131072\"\n    ports:\n      - \"127.0.0.1:8096:8096\"\n    volumes:\n      - /var/lib/tuxup/jellyfin/config:/config\n      - /var/lib/tuxup/jellyfin/cache:/cache\n".into()
}

pub fn render_system_config() -> String {
    "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ServerConfiguration>\n  <HardwareAccelerationType>none</HardwareAccelerationType>\n  <EnableHardwareEncoding>false</EnableHardwareEncoding>\n  <EnableTrickplayImageExtraction>false</EnableTrickplayImageExtraction>\n</ServerConfiguration>\n".into()
}

pub fn render_network_config() -> String {
    "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<NetworkConfiguration>\n  <KnownProxies>\n    <string>127.0.0.1</string>\n    <string>::1</string>\n    <string>172.16.0.0/12</string>\n  </KnownProxies>\n</NetworkConfiguration>\n".into()
}

fn create_config_if_missing(id: &str, path: PathBuf, contents: String, description: &str) -> Step {
    let marker = format!("{}.tuxup-created", path.display());
    Step::new(
        id,
        description,
        Action::Command {
            program: "sh".into(),
            args: vec![
                "-c".into(),
                "set -eu; target=\"$1\"; body=\"$2\"; marker=\"$3\"; if [ ! -e \"$target\" ]; then printf '%s' \"$body\" > \"$target\"; : > \"$marker\"; fi".into(),
                "_".into(),
                path.display().to_string(),
                contents,
                marker.clone(),
            ],
            sudo: true,
        },
        IdempotencyCheck::Always,
    )
    .with_rollback(Action::Command {
        program: "sh".into(),
        args: vec![
            "-c".into(),
            "set -eu; target=\"$1\"; marker=\"$2\"; if [ -f \"$marker\" ]; then rm -f -- \"$target\" \"$marker\"; fi".into(),
            "_".into(),
            path.display().to_string(),
            marker,
        ],
        sudo: true,
    })
    .with_sudo(true)
}

pub fn build_jellyfin_preset_plan() -> Plan {
    let config_dir = PathBuf::from("/var/lib/tuxup/jellyfin/config/config");
    let system_path = config_dir.join("system.xml");
    let network_path = config_dir.join("network.xml");
    let system_marker = format!("{}.tuxup-created", system_path.display());
    let network_marker = format!("{}.tuxup-created", network_path.display());
    let steps = vec![
        Step::new(
            "jellyfin-config-directory",
            "Create Jellyfin configuration directory",
            Action::Command {
                program: "install".into(),
                args: vec![
                    "-d".into(),
                    "-m".into(),
                    "0755".into(),
                    config_dir.display().to_string(),
                ],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_sudo(true),
        create_config_if_missing(
            "jellyfin-direct-play-system-config",
            system_path,
            render_system_config(),
            "Set direct-play defaults and disable thumbnail extraction when no server config exists",
        ),
        create_config_if_missing(
            "jellyfin-known-proxies-config",
            network_path,
            render_network_config(),
            "Trust loopback and the local proxy network when no network config exists",
        ),
        Step::new(
            "jellyfin-config-marker-cleanup",
            "Remove temporary preset markers after successful verification",
            Action::Command {
                program: "rm".into(),
                args: vec!["-f".into(), system_marker, network_marker],
                sudo: true,
            },
            IdempotencyCheck::Always,
        )
        .with_sudo(true)
        .with_post_verify_cleanup(),
    ];
    Plan::new("jellyfin-preset", "Jellyfin direct-play preset", steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_play_config_bounds_memory_and_trusts_proxy() {
        let compose = render_compose_service();
        assert!(compose.contains("mem_limit: 512m"));
        assert!(compose.contains("memswap_limit: 512m"));
        assert!(compose.contains("MALLOC_TRIM_THRESHOLD_: \"131072\""));
        let system = render_system_config();
        assert!(system.contains("<HardwareAccelerationType>none</HardwareAccelerationType>"));
        assert!(system
            .contains("<EnableTrickplayImageExtraction>false</EnableTrickplayImageExtraction>"));
        let network = render_network_config();
        for proxy in ["127.0.0.1", "::1", "172.16.0.0/12"] {
            assert!(network.contains(proxy));
        }
        assert_eq!(JELLYFIN_MEMORY_LIMIT_MIB, 512);
    }

    #[test]
    fn preset_plan_preserves_existing_config_and_dry_run_is_safe() {
        let plan = build_jellyfin_preset_plan();
        assert_eq!(plan.steps.len(), 4);
        assert!(plan.steps[1..3].iter().all(|step| step.rollback.is_some()));
        let mut executor = crate::MockExecutor::dry_run();
        let report = crate::apply(
            &plan,
            &mut executor,
            &crate::ExecutionGate::allow(crate::SupportedOs::DebianBookworm),
        )
        .unwrap();
        assert_eq!(report.status, crate::ApplyStatus::DryRun);
        assert!(report.dry_run);
    }
}
