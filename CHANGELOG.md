# Changelog

All notable changes to tuxup are documented here. This project follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- Nothing yet.

## [1.2.2] - 2026-12-24

### Added
- Added read-only `doctor` diagnostics through the CLI and MCP, and a diagnostics view in the guided wizard.
- Added persistent language preferences and beginner-oriented CLI hints.
- Added a verified self-update command with a check-only mode.

### Fixed
- Corrected Alpine plan smoke-test command handling.

## [1.2.1] - 2026-12-23

### Fixed
- Improved wizard back-navigation, contextual navigation hints, and selected-option highlighting.
- Added the home-screen brand mark with a compact layout for short terminals.

## [1.2.0] - 2026-12-22

### Added
- Introduced a single-column, keyboard-guided beginner wizard with English and Chinese language selection; the classic interface remains available with `--advanced`.

## [1.1.0] - 2026-12-22

### Added
- Added Ubuntu 22.04 LTS support while keeping unsupported systems fail-closed.
- Refreshed the beginner TUI with host-readiness guidance, focused navigation, app search, contextual help, memory-fit hints, and a safe-preview guide.

## [1.0.0] - 2026-12-22

### Added
- Published the first stable release with a built-in catalog of 22 applications across five categories.
- Added CLI, interactive TUI, and read-only stdio MCP workflows for server setup, hardening, proxy management, backup, and restore.
- Supported Debian 12 and Ubuntu 24.04 on x86_64 and ARM64.

[Unreleased]: https://github.com/Hello-Pork-Belly/tuxup/compare/fed7edb78d318ff6b957c88301a215615787c311...HEAD
[1.2.2]: https://github.com/Hello-Pork-Belly/tuxup/compare/v1.2.1...fed7edb78d318ff6b957c88301a215615787c311
[1.2.1]: https://github.com/Hello-Pork-Belly/tuxup/compare/v1.2.0...v1.2.1
[1.2.0]: https://github.com/Hello-Pork-Belly/tuxup/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/Hello-Pork-Belly/tuxup/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/Hello-Pork-Belly/tuxup/releases/tag/v1.0.0
