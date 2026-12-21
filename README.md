# tuxup

A Rust-based Linux server bootstrap and self-hosting tool with a catalog, safety-first operations, an interactive terminal interface, and a read-only MCP server.

## Quick install

Install the latest stable release:

```sh
curl -fsSL https://sh.horizontech.page/install.sh | sh
```

To select a release explicitly, pass the installer option after the pipe. The installer accepts a `v`-prefixed tag (or a version without the prefix):

```sh
curl -fsSL https://sh.horizontech.page/install.sh | sh -s -- --version v1.0.0
```

Preview the resolved release asset and destination without downloading or installing:

```sh
curl -fsSL https://sh.horizontech.page/install.sh | sh -s -- --version v1.0.0 --dry-run
```

The installer supports `--version TAG`, `--install-dir DIR`, and `--dry-run`. `TUXUP_VERSION` and `TUXUP_INSTALL_DIR` can also set defaults. It verifies the selected archive against the matching entry in the release's `SHA256SUMS` before installation.

For manual verification, download the appropriate release archive and `SHA256SUMS` from the [v1.0.0 release](https://github.com/Hello-Pork-Belly/tuxup/releases/tag/v1.0.0), place them in the same directory, then run:

```sh
test -f tuxup-x86_64-unknown-linux-musl.tar.gz -o -f tuxup-aarch64-unknown-linux-musl.tar.gz && sha256sum -c --ignore-missing SHA256SUMS
```

This skips the checksum entry for the other architecture. It fails if neither release archive is present or if a present archive does not match its checksum.

## Features

The built-in catalog contains 22 applications in five categories:

| Category | Applications |
| --- | --- |
| Networking & Access | Tailscale, wg-easy, Cloudflared, Headscale, FRP |
| Web & Publishing | WordPress, Halo, Ghost, Static Site |
| Ops & Security | Vaultwarden, Uptime Kuma, Beszel, Dozzle, Homepage, Dockge |
| Media & Personal Cloud | Navidrome, File Browser, Jellyfin, Plex, Emby, Audiobookshelf |
| Automation | n8n |

Catalog entries describe supported operating systems, resource needs, ports, persistent volumes, dependencies, health checks, and uninstall behavior. Optional applications and resource requirements are identified in the catalog. Planning and dry-run paths do not execute catalog shell commands; state updates are persisted atomically.

`tuxup` also provides VPS hardening, Docker Engine management, reverse-proxy and HTTPS configuration, application backup and checksum-verified restore, and an interactive TUI. The MCP server exposes read-only tools for listing applications, reporting status, and generating operation previews.

## Supported operating systems

| Distribution | Release | x86_64 | ARM64 |
| --- | --- | --- | --- |
| Debian | 12 (Bookworm) | Supported | Supported |
| Ubuntu | 24.04 LTS (Noble) | Supported | Supported |

The installer supports Linux on x86_64 and ARM64. Operations fail closed on unsupported operating systems or when an application does not declare support for the detected system.

## CLI

Global options include `--lang en|zh` (default: `en`), `--catalog PATH_OR_URL`, `--json`, and `--yes`. With no subcommand, the interactive TUI starts.

```sh
tuxup status
tuxup list
tuxup info navidrome
tuxup plan navidrome
tuxup apply navidrome --dry-run
tuxup harden --dry-run
tuxup docker install --dry-run
tuxup proxy add --domain example.org --upstream localhost:8080 --dry-run
tuxup backup --dry-run
tuxup restore --archive backup.tar.gz --sha256 HEX_DIGEST --dry-run
tuxup rollback navidrome --dry-run
tuxup mcp
tuxup tui
```

Available commands are `list`, `info`, `plan`, `apply`, `status`, `rollback`, `harden`, `docker`, `proxy`, `backup`, `restore`, `mcp`, `tui`, and the generated `help` command. Docker has `install` and `uninstall` actions; proxy has `add` and `remove` actions. Use `tuxup --help` or `tuxup COMMAND --help` for complete options. Apply and rollback operations show a change preview and require confirmation unless `--yes` is supplied; use `--dry-run` to preview supported changes.

## TUI

Run `tuxup` or `tuxup tui` to open the terminal interface. Use the arrow keys to navigate categories and applications, `l` to change language, `Enter` to toggle the change preview, and `q` to quit.

## MCP

Run `tuxup mcp` as a stdio JSON-RPC 2.0 Model Context Protocol server. Configure an MCP client to launch the installed binary with the `mcp` argument. The server provides these read-only tools:

- `tuxup_list_apps` — list catalog applications and metadata.
- `tuxup_plan` — preview an application's change plan.
- `tuxup_status` — report the supported OS and recorded installed applications.
- `tuxup_harden_plan`, `tuxup_docker_plan`, `tuxup_proxy_plan`, `tuxup_backup_plan`, and `tuxup_restore_plan` — preview supported operations without applying them.

## Self-hosting

For self-hosting and VPS guidance, visit [horizontech.page](https://horizontech.page).

## Development

```sh
cargo fmt --all -- --check
CARGO_BUILD_JOBS=2 cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## License

Licensed under either the Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE)) or the MIT license ([LICENSE-MIT](LICENSE-MIT)), at your option.
