# Changelog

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
