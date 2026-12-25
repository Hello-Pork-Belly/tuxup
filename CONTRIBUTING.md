# Contributing

## Development environment

Install a current stable Rust toolchain (including `rustfmt` and `clippy`), Git, and a POSIX-compatible shell. Docker is needed for the optional OS-matrix smoke test. Clone the repository and work from its root.

## Workspace crates

- `tuxup-core`: operating-system gate, transaction engine, executor, and persisted state.
- `tuxup-catalog`: validated application catalog and change-plan builders.
- `tuxup-i18n`: English, Japanese, and Chinese interface localization.
- `tuxup-cli`: command-line interface, guided wizard, and terminal UI.
- `tuxup-mcp`: read-only stdio MCP server and tool definitions.

## Required local checks

Run these before opening a pull request:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
sh scripts/test-install.sh
sh scripts/smoke-os-matrix.sh
```

The two shell scripts are repository checks; the OS matrix script requires Docker. Report unavailable prerequisites or failures rather than claiming a pass. Avoid running install tests on a machine whose environment you cannot safely isolate.

## Pull requests

Use a focused branch and a descriptive title. Explain the user impact, implementation, and validation commands/results; link related issues. Keep changes scoped, update public documentation when behavior or interfaces change, and do not include secrets, generated artifacts, or unrelated formatting. For behavior changes, add or update tests. Be clear about limitations and compatibility implications.
