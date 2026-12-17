# tuxup

One-command Linux workstation bootstrap and environment orchestrator written in Rust.

`tuxup` targets a 2 GiB RAM VPS baseline and supports **Debian 12 (bookworm)** and
**Ubuntu 24.04 LTS (noble)**. Unsupported operating systems fail closed with a clear error.

## Workspace Layout

- `crates/tuxup-core`: OS gate, deterministic `Plan -> ChangePreview -> Apply -> Verify -> Rollback`
  transaction engine, replaceable `SystemExecutor` trait with `MockExecutor` for offline tests,
  and XDG/home state persistence.
- `crates/tuxup-catalog`: declarative TOML catalog schema, validator (RAM, OS, ports, volumes,
  dependencies, healthcheck, clean uninstall), built-in embedded catalog and external catalog loading.
- `crates/tuxup-i18n`: pure UI localization (`en` default, `zh`) that never filters or hides
  catalog apps based on language.
- `crates/tuxup-mcp`: read-only stdio JSON-RPC 2.0 MCP server exposing `tuxup_list_apps`,
  `tuxup_plan` and `tuxup_status`.
- `crates/tuxup-cli`: primary `tuxup` binary with subcommands and an interactive `ratatui` TUI.

## Built-in Catalog

The built-in catalog defines four categories:

1. **Networking & Access**: `tailscale`, `wg-easy`, `cloudflared`
2. **Web & Sites**: `wordpress`, `caddy`, `vaultwarden`
3. **Ops & Automation**: `uptime-kuma`, `beszel`, `dozzle`, `n8n`, `homepage`
4. **Media & Cloud**: `navidrome`, `filebrowser`, plus the optional `jellyfin` entry
   (hardware transcoding disabled by default)

Each entry declares supported operating systems, recommended RAM, ports, volumes, dependencies,
a healthcheck and clean uninstall actions. `Immich` is intentionally not part of the built-in catalog.

## CLI Usage

Global flags may be placed before or after the subcommand:

- `--lang en|zh`: UI language (default `en`)
- `--catalog <path_or_url>`: load an external TOML catalog (local paths are parsed and validated;
  `http://` and `https://` URLs are scheme-validated and reserved as a fetch interface)
- `--json`: emit machine-readable JSON
- `--yes`: skip interactive confirmation

```sh
tuxup list                          # list applications by category
tuxup list --lang zh --json         # localized, machine-readable output
tuxup plan navidrome                # preview changes without applying them
tuxup apply caddy --dry-run         # dry-run apply
tuxup apply caddy --yes             # apply for real
tuxup status                        # OS gate + installed applications from state
tuxup rollback caddy --dry-run      # preview clean uninstall actions
tuxup mcp                           # run the stdio MCP server
tuxup tui                           # launch the interactive TUI (also the default)
```

In the TUI: `←`/`→` switch category, `↑`/`↓` select an app, `l` toggles language,
`Enter` toggles the change preview, and `q` quits with terminal state restored.

Safety behavior:

- `apply` and `rollback` fail closed unless the host is Debian 12 or Ubuntu 24.04
  and the selected application declares support for that OS.
- `plan`, `preview`, and all `--dry-run` paths use static idempotency checks only
  and never spawn catalog shell commands.
- Real `apply` and `rollback` print a change preview and require confirmation
  unless `--yes` is passed. Rollback additionally requires an installed state
  record for the application and refuses unmanaged resources.
- Failed applies compensate only the steps executed in that run, in reverse
  order, and report partial or failed rollback distinctly.
- Container installs bind the immutable 64-character lowercase hex container ID
  printed by `docker run -d` directly; uninstall and install compensation
  re-check ownership labels and that bound ID before removing the exact
  container ID. Empty, malformed, uppercase, or non-hex start output fails
  closed with an explicit manual-recovery error and retains no binding.
- External catalog uninstall entries must use the explicit allowlist: exact
  canonical `docker rm -f <app-id>`, `docker rm --force <app-id>`,
  `rm -rf <absolute-path>`, `rm -f <absolute-path>`,
  `systemctl disable --now <unit>`, `systemctl disable <unit>`, or
  `systemctl stop <unit>` strings, or structured entries such as
  `{ kind = "remove_managed_container" }`. Other `docker` invocations, unsafe
  paths or units, and shell metacharacters are rejected during validation.
- State is persisted atomically in the XDG state directory via temp file,
  `sync_all`, and `rename`.

## Development

```sh
export CARGO_BUILD_JOBS=2
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo audit
```

Every crate forbids unsafe code with `#![forbid(unsafe_code)]`. Continuous integration runs
formatting, clippy, tests and `cargo audit` on pull requests and `v*` tag pushes.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.
