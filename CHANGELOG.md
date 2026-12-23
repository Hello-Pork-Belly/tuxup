# Changelog

## [v1.2.1] - 2026-12-23

### Fixed
- Return through the wizard's actual navigation history with contextual root/back footer hints, expose the bilingual language entry on Home, and visibly highlight the selected option.
- Add the official `>_` Home brand placeholder, with a compact layout on short terminals.

### Changed
- Bumped the workspace version to `1.2.1`.

## [v1.2.0] - 2026-12-22

### Added
- Added a single-column, keyboard-guided first-run interface with English and Chinese language selection and a retained `--advanced` classic interface.

### Changed
- Bumped the workspace version to `1.2.0`.

## [v1.1.0] - 2026-12-22

### Added
- Added Ubuntu 22.04 LTS (jammy) support across the OS gate, application catalog, Docker setup, CLI, and MCP schemas while keeping unsupported systems fail-closed.
- Refreshed the TUI for first-time users with host readiness, focused navigation, app search, contextual help, memory-fit hints, and an explicit safe-preview guide in English and Chinese.

### Changed
- Updated the beginner-focused README, supported-platform matrix, installer quick start, and TUI preview.
- Bumped the workspace version to `1.1.0`.

## [v1.0.0] - 2026-12-22

### Added
- Published the stable release with a built-in catalog of 22 applications across five categories and support for Debian 12 and Ubuntu 24.04 on x86_64 and ARM64.
- Added complete CLI, interactive TUI, and read-only stdio MCP workflows for server setup, hardening, proxy management, backup, and restore.

### Fixed
- Safely quiesce managed containers that mount restore data while snapshots are staged and extracted, with failure-safe restart compensation.
- Retry SSH daemon verification after reload and retain fail-safe rollback behavior when hardening checks do not pass.

## [v0.4.1] - 2026-12-22

### Fixed
- Quiesce managed containers that mount restore data while staging and extracting snapshots, with failure-safe restart compensation.
- Keep staging rollback separate from container restart rollback and fail closed on archive staging errors.

### Changed
- Synchronized the Cargo workspace package version to `0.4.1`.

## [v0.4.0-m4] - 2026-12-21

### Verified
- Completed the M4 end-to-end validation matrix across Debian 12 and Ubuntu 24.04 ARM64, covering SSH hardening, Docker, reverse-proxy lifecycle, application deployment, backup/restore, and stdio MCP smoke checks.
- Includes the SSH hardening verification retry fix released in `v0.3.3-m3`.
- The `v0.4.0-m4` source tag is anchored at the validated baseline.

## [v0.3.2-m3] - 2026-12-21

### Fixed
- Improved SSH hardening compatibility with socket-activated systems and ensured preflight prepares the runtime directory and resolves the daemon path.
- Added non-interactive UFW bootstrap and refreshed package metadata before security package installation.
- Improved default authorized-keys path resolution while preserving explicit path selection.

## [v0.3.1-m3] - 2026-12-19

### Added
- Added a checksums GitHub Actions job that publishes a `tuxup-checksums` artifact containing `SHA256SUMS` on manual dispatches and `v*` tags; stable-release gating prevents pre-release and milestone tags from publishing a public release.

## [v0.3.0-m3] - 2026-12-18

### Added
- Completed the interactive terminal interface and application detail workflow.
- Added non-interactive CLI and MCP integration coverage, plus a verified Linux musl release installer and tagged release workflow.

## [v0.2.5-m2] - 2026-12-18

### Added
- Expanded the built-in catalog to five categories with new networking, publishing, media, and operations services; added container memory limits, health checks, and clean uninstall actions.
- Added Caddy, Nginx, and OpenLiteSpeed primary proxy selection with a fail-closed port ownership guard, configuration preflight, and rollback snapshots.
- Added ACME and Cloudflare Origin SSL proxy modes, PEM and private-key permission validation, and HTTPS-only optional guide links.
- Added CLI application details, MCP proxy configuration inputs, and localized category and guide labels.
- Added WordPress stack option metadata and Direct Play recommendations for media servers.

## [v0.2.0-m2] - 2026-12-18

### Added
- **VPS Hardening (`tuxup-core::harden`)**: Anti-lockout SSH hardening (`authorized_keys` non-empty verification, `sshd -t` preflight, automatic rollback), UFW firewall baseline, `fail2ban`, and `unattended-upgrades` declarative orchestration for Debian 12 and Ubuntu 24.04.
- **Docker Engine Management (`tuxup-core::docker`)**: Official apt repository installation for Docker Engine and Compose plugin, daemon log rotation defaults, shared `tuxup-proxy` network, healthcheck, idempotency probes, and clean uninstall with explicit data purge control.
- **Reverse Proxy & Auto SSL (`tuxup-core::proxy`)**: Declarative Caddy site routing and Let's Encrypt HTTPS with domain/email validation, `caddy validate` preflight, graceful reload, and automatic rollback on failure.
- **Application Compose & Proxy Wiring (`tuxup-catalog::plans`)**: Declarative Docker Compose generation, host port conflict and environment validation, optional reverse-proxy site registration, and `MockExecutor` test coverage across all four categories.
- **Backup & Restore (`tuxup-core::backup`)**: Snapshot `tar` + SHA-256 manifest generation and checksum-verified restore with failure rollback.
- **CLI & MCP Integration (`tuxup-cli`, `tuxup-mcp`)**: Added `harden`, `docker`, `proxy`, `backup`, and `restore` subcommands (`--dry-run`, `--yes`, `--json`) and corresponding MCP preview tools.

## [v0.1.0-m1] - 2026-12-17

### Added
- Core transaction engine, declarative application catalog, i18n (`en`/`zh`), MCP stdio server, and CLI/TUI skeleton.
