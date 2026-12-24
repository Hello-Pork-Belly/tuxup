# Model Context Protocol (MCP)

`tuxup mcp` runs a read-only MCP server over stdio. It reads one JSON-RPC 2.0 request per input line and writes responses as JSON lines to stdout. Notifications receive no response. Tool calls return diagnostics or previews only; they do not apply changes.

## Start the server

Build or install `tuxup`, then configure the client to launch `tuxup mcp`. Keep stdout reserved for protocol messages; diagnostics belong on stderr.

## Tools

The following list matches the server's `tools/list` definitions. Schemas reject additional properties.

| Tool | Purpose | Inputs |
| --- | --- | --- |
| `tuxup_list_apps` | List built-in catalog applications and metadata. | None. |
| `tuxup_plan` | Build a dry-run change preview for a catalog application. | Required `app` (string catalog ID); optional `deployment_option` (string: `lightweight-caddy-nginx` or `openlitespeed-lscache`). |
| `tuxup_doctor` | Run read-only host readiness diagnostics. | None. |
| `tuxup_status` | Report supported OS and installed applications. | None. |
| `tuxup_harden_plan` | Build a dry-run VPS hardening preview. | Required `ssh_port` (integer, 1–65535) and `authorized_keys` (string); optional `os` (`debian-12`, `ubuntu-22.04`, or `ubuntu-24.04`). |
| `tuxup_docker_plan` | Build a dry-run Docker Engine installation preview. | Optional `os` (`debian-12`, `ubuntu-22.04`, or `ubuntu-24.04`). |
| `tuxup_proxy_plan` | Preview a primary proxy and SSL configuration. | Required `domain` and `upstream` (strings); optional `email`, `proxy` (`caddy`, `nginx`, `ols`), `ssl` (`acme`, `cloudflare-origin`), `cert_path`, `key_path`, and `guide_url` (strings). |
| `tuxup_backup_plan` | Build a dry-run snapshot backup preview. | Required `output` (string path). |
| `tuxup_restore_plan` | Build a dry-run checksum-verified restore preview. | Required `archive` (string path) and `sha256` (64 hexadecimal characters). |

## JSON-RPC handshake

The server returns `protocolVersion`, tool capabilities, and server information from `initialize`. Send the initialized notification, then list tools:

```text
→ {"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}
← {"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"tuxup-mcp","version":"<release version>"}}}
→ {"jsonrpc":"2.0","method":"notifications/initialized"}
→ {"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}
← {"jsonrpc":"2.0","id":2,"result":{"tools":[...]}}
→ {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"tuxup_doctor","arguments":{}}}
← {"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"..."}]}}
```

The `[...]` and result text above are abbreviated. The server currently reports protocol version `2024-11-05`. Invalid parameters return JSON-RPC error `-32602`; unknown methods return `-32601`.

## Client configuration

Use the absolute path to the executable if the client does not inherit your shell `PATH`.

Claude Desktop (`claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "tuxup": { "command": "tuxup", "args": ["mcp"] }
  }
}
```

Cursor (`.cursor/mcp.json`):

```json
{
  "mcpServers": {
    "tuxup": { "command": "tuxup", "args": ["mcp"] }
  }
}
```

Generic stdio client configuration:

```json
{
  "command": "/absolute/path/to/tuxup",
  "args": ["mcp"],
  "transport": "stdio"
}
```
