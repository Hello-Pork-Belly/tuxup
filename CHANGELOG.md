# Changelog

All notable changes to tuxup are documented in this file.

## [v0.1.0-m1] - 2026-12-17

Initial milestone release.

### Added

- Five-crate Rust workspace (`tuxup-core`, `tuxup-catalog`, `tuxup-i18n`, `tuxup-mcp`, `tuxup-cli`), with `#![forbid(unsafe_code)]` in every crate.
- Fail-closed OS gate for Debian 12 (bookworm) and Ubuntu 24.04 LTS (noble), checked against both the host OS and each application's supported OS allowlist before any executor call.
- Deterministic transaction engine with explicit plan steps, change previews, apply, post-apply verification, reverse-order compensation, and explicit rollback; dry-runs remain side-effect free.
- Built-in TOML application catalog covering four categories (`networking-access`, `web-sites`, `ops-automation`, `media-cloud`), schema validation, and external catalog loading through `--catalog` (local path or HTTP(S)).
- Pure `en` and `zh` interface translations for CLI output and TUI labels.
- Stdio MCP server exposing catalog and transaction capabilities over JSON-RPC.
- `tuxup` CLI plus a ratatui-based TUI shell.

### Reliability and safety

- Managed containers are guarded by ownership labels; uninstall and install compensation remove containers by a verified immutable container ID after re-checking labels and identity.
- Port mappings support TCP and UDP, with validated host/container mappings and duplicate host-port detection per protocol.
- OS gating, state persistence with exclusive locking and atomic saves, bounded verification retries, and fail-closed compensation for irreversible steps.
