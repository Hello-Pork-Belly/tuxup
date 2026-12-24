# Changelog

All notable changes to tuxup are documented here. This project follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [v1.2.4] - 2026-12-25

### Added
- Added `--json` parity for `list`, `status`, and `self-update --check`, plus a TUI Settings option to check for updates.
- Added actionable remediation hints to `doctor` and read-only `tuxup logs` output.
- Added offline CLI and MCP end-to-end tests, corrected the MCP unknown-tool error to `-32602`, and synchronized documentation.

## [v1.2.3] - 2026-12-24

### Added
- Added a diagnostics view to the guided wizard.
- Added a verified self-update command with check-only mode.

## [v1.2.2] - 2026-12-24

### Added
- Added read-only `doctor` diagnostics through the CLI and MCP.
- Added persistent language preferences and beginner-oriented CLI hints.

### Fixed
- Corrected Alpine plan smoke-test command handling.

## [v1.2.1] - 2026-12-23

### Fixed
- Improved wizard back-navigation, contextual navigation hints, and selected-option highlighting.
- Added the home-screen brand mark with a compact layout for short terminals.

## [v1.2.0] - 2026-12-22

### Added
- Introduced a single-column, keyboard-guided beginner wizard with English and Chinese language selection; the classic interface remains available with `--advanced`.

## [v1.1.0] - 2026-12-22

### Added
- Added Ubuntu 22.04 LTS support while keeping unsupported systems fail-closed.
- Refreshed the beginner TUI with host-readiness guidance, focused navigation, app search, contextual help, memory-fit hints, and a safe-preview guide.

## [v1.0.0] - 2026-12-22

### Added
- Published the first stable release with a built-in catalog of 22 applications across five categories and support for Debian 12 and Ubuntu 24.04 on x86_64 and ARM64.
- Added complete CLI, interactive TUI, and read-only stdio MCP workflows for server setup, hardening, proxy management, backup, and restore.

### Fixed
- Safely quiesced managed containers that mount restore data while snapshots are staged and extracted, with failure-safe restart compensation.
- Retried SSH daemon verification after reload and retained fail-safe rollback behavior when hardening checks did not pass.

## [v0.4.1] - 2026-12-22

### Fixed
- Quiesced managed containers that mount restore data while staging and extracting snapshots, with failure-safe restart compensation.
- Kept staging rollback separate from container restart rollback and failed closed on archive staging errors.

### Changed
- Synchronized the Cargo workspace package version to `0.4.1`.

## [v0.4.0-m4] - 2026-12-21

### Verified
- Completed the end-to-end validation matrix across Debian 12 and Ubuntu 24.04 ARM64, covering SSH hardening, Docker, reverse-proxy lifecycle, application deployment, backup/restore, and stdio MCP smoke checks.
- Included the SSH hardening verification retry fix released in `v0.3.3-m3`.
- Anchored the `v0.4.0-m4` source tag at the validated baseline.

## [v0.3.2-m3] - 2026-12-21

### Fixed
- Improved SSH hardening compatibility with socket-activated systems and ensured preflight prepared the runtime directory and resolved the daemon path.
- Added non-interactive UFW bootstrap and refreshed package metadata before security package installation.
- Improved default authorized-keys path resolution while preserving explicit path selection.

## [v0.3.1-m3] - 2026-12-19

### Added
- Added a checksums workflow job that publishes a `tuxup-checksums` artifact containing `SHA256SUMS` on manual dispatches and `v*` tags; stable-release gating prevents pre-release and milestone tags from publishing a public release.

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
- Added VPS hardening with anti-lockout SSH checks, automatic rollback, a UFW firewall baseline, `fail2ban`, and `unattended-upgrades` orchestration for Debian 12 and Ubuntu 24.04.
- Added Docker Engine and Compose plugin management, daemon log-rotation defaults, the shared `tuxup-proxy` network, health checks, idempotency probes, and clean uninstall with explicit data-purge control.
- Added declarative Caddy site routing and Let's Encrypt HTTPS with domain/email validation, preflight validation, graceful reload, and automatic rollback on failure.
- Added declarative Docker Compose generation, host-port conflict and environment validation, optional reverse-proxy site registration, and mock-executor test coverage across all four categories.
- Added snapshot archives with SHA-256 manifests and checksum-verified restore with failure rollback.
- Added CLI subcommands for hardening, Docker, proxy, backup, and restore, plus corresponding MCP preview tools.

## [v0.1.0-m1] - 2026-12-17

### Added
- Added the core transaction engine, declarative application catalog, English and Chinese localization, MCP stdio server, and CLI/TUI skeleton.

[Unreleased]: https://github.com/Hello-Pork-Belly/tuxup/compare/v1.2.4...HEAD
[v1.2.4]: https://github.com/Hello-Pork-Belly/tuxup/compare/v1.2.3...v1.2.4
[v1.2.3]: https://github.com/Hello-Pork-Belly/tuxup/compare/v1.2.2...v1.2.3
[v1.2.2]: https://github.com/Hello-Pork-Belly/tuxup/compare/v1.2.1...v1.2.2
[v1.2.1]: https://github.com/Hello-Pork-Belly/tuxup/compare/v1.2.0...v1.2.1
[v1.2.0]: https://github.com/Hello-Pork-Belly/tuxup/compare/v1.1.0...v1.2.0
[v1.1.0]: https://github.com/Hello-Pork-Belly/tuxup/compare/v1.0.0...v1.1.0
[v1.0.0]: https://github.com/Hello-Pork-Belly/tuxup/releases/tag/v1.0.0
