<p align="right">
  <img src="assets/badges/built-with-ai.svg" alt="Built with Gemini, Claude, Muse, and Codex">
</p>
<p align="center">
  <img src="assets/logo.svg" alt="tuxup >_ logo" width="120">
</p>

# tuxup

**A beginner-friendly Rust TUI and CLI for safely self-hosting apps on a Linux VPS.** Explore a change plan before applying it, with clear setup guidance and low-memory hints for entry-level servers.

`tuxup` supports Debian 12 (bookworm), Ubuntu 22.04 LTS (jammy), and Ubuntu 24.04 LTS (noble) on x86_64 and ARM64. Unsupported operating systems fail closed.

## Quick start

Install the latest stable release:

```sh
curl -fsSL https://sh.horizontech.page | sh
```

Preview the installer without changing the machine:

```sh
curl -fsSL https://sh.horizontech.page | sh -s -- --dry-run
```

## The guided wizard

Run `tuxup` (or `tuxup tui`) for the default single-column novice wizard. Move with `↑` and `↓`, press `Enter` to choose, and press `Esc` to return to the previous screen; `Esc` on the home screen quits. The wizard includes a **Preview / Dry-run** step before an operation is confirmed.

```text
>_ tuxup

What would you like to do?
  Install an app
  Manage installed apps
  Set up this server
  Settings (Language)

↑↓ move · Enter choose · Esc quit
```

For an expert three-pane panel, run `tuxup --advanced`. It provides the classic interface with navigation, app list, and app preview panes. The wizard is the default; the panel is opt-in.

## Supported systems and low-spec VPS

| OS | Status |
| --- | --- |
| Debian 12 (bookworm) | Supported |
| Ubuntu 22.04 LTS (jammy) | Supported |
| Ubuntu 24.04 LTS (noble) | Supported |
| Other distributions/releases | Fail-closed |

The built-in catalog contains 22 applications. Each app shows its recommended memory and a friendly fit warning where relevant. A warning is informational: it does not block a preview. A 1 GiB VPS can run lighter services, while heavier apps may need 1 GiB or more per app and additional headroom. Check the plan and your provider's limits before confirming.

## What it does

- **Beginner-first TUI:** guided host setup and app selection, keyboard help, bilingual labels, and safe previews.
- **Safe plans:** deterministic `Plan → ChangePreview → Apply → Verify → Rollback` transactions; real changes require explicit confirmation.
- **CLI:** `list`, `plan`, `apply`, `status`, `doctor`, `logs`, `self-update`, `rollback`, `docker`, `harden`, `proxy`, `backup`, and `restore` workflows. `tuxup doctor` runs read-only host-readiness checks and offers actionable next steps; `tuxup logs` reads recent logs for a managed installed app without changing it. `list`, `status`, and `self-update --check` support machine-readable `--json` output; `self-update --check` does not apply an update.
- **Language preference:** the selected UI language is saved in `tuxup/config.toml` under `$XDG_CONFIG_HOME`, or `$HOME/.config` when `XDG_CONFIG_HOME` is unset. `--lang en|ja|zh` takes precedence over the saved preference; English is the fallback.
- **Read-only MCP:** stdio JSON-RPC tools for listing apps, planning, checking status, and host diagnostics; MCP tools do not apply changes.
- **Fail-closed OS gate:** only the three listed OS releases are accepted; each catalog entry also declares its supported systems.

## CLI examples

```sh
tuxup list
tuxup list --json
tuxup plan navidrome
tuxup apply navidrome --dry-run
tuxup status
tuxup status --json
tuxup doctor
tuxup logs navidrome --tail 100
tuxup self-update --check
tuxup self-update --check --json
tuxup tui
tuxup --advanced
```

`apply` and other mutating operations print a change preview and require confirmation. `--dry-run` uses a mock executor and does not perform system changes. Unsupported OS releases are rejected before execution.

## Workspace layout

- `crates/tuxup-core`: OS gate, transaction engine, system executor, and state persistence.
- `crates/tuxup-catalog`: validated TOML catalog and built-in app definitions.
- `crates/tuxup-i18n`: English, Japanese, and Chinese UI localization.
- `crates/tuxup-cli`: CLI, guided wizard, and interactive ratatui TUI.
- `crates/tuxup-mcp`: read-only stdio JSON-RPC MCP server.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
sh -n scripts/install.sh
```

Every crate forbids unsafe code. CI runs formatting, clippy, tests, and audit checks. Release binaries are static Linux musl builds for x86_64 and ARM64 and are verified against `SHA256SUMS` by the installer.

## License

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE)) or the MIT license ([LICENSE-MIT](LICENSE-MIT)), at your option.

Documentation: [MCP guide](docs/MCP.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Changelog](CHANGELOG.md)
