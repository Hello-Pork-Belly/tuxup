#![forbid(unsafe_code)]
//! Minimal stdio JSON-RPC 2.0 MCP server exposing read-only tuxup tools.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tuxup_catalog::Catalog;
use tuxup_core::{
    build_backup_plan, build_docker_install_plan, build_harden_plan,
    build_proxy_engine_plan_with_installed, build_proxy_site_plan, build_restore_plan,
    doctor::{diagnose, SystemDoctorProbes},
    preview, BackupConfig, CoreError, DockerConfig, HardenConfig, MockExecutor, ProxyEngine,
    ProxyEngineConfig, ProxySiteConfig, SslMode, StateFile, SupportedOs,
};

pub const PROTOCOL_VERSION: &str = "2024-11-05";
pub const SERVER_NAME: &str = "tuxup-mcp";

/// Shared state for MCP request handling.
#[derive(Debug, Clone)]
pub struct ServerContext {
    pub catalog: Catalog,
    pub state_path: PathBuf,
}

impl ServerContext {
    pub fn new(catalog: Catalog, state_path: PathBuf) -> Self {
        Self {
            catalog,
            state_path,
        }
    }
}

/// Handle a single parsed JSON-RPC request. Returns `None` for notifications.
pub fn handle_request(request: &Value, ctx: &ServerContext) -> Option<Value> {
    let id = request.get("id").cloned();
    let is_notification = id.is_none();
    let id = id.unwrap_or(Value::Null);

    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return if is_notification {
            None
        } else {
            Some(error_response(id, -32600, "invalid JSON-RPC request"))
        };
    }

    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return if is_notification {
            None
        } else {
            Some(error_response(id, -32600, "missing method"))
        };
    };

    if is_notification || method.starts_with("notifications/") {
        return None;
    }

    let response = match method {
        "initialize" => success_response(id, initialize_result()),
        "ping" => success_response(id, json!({})),
        "tools/list" => success_response(id, json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let params = request.get("params").cloned().unwrap_or(Value::Null);
            match call_tool(&params, ctx) {
                Ok(result) => success_response(id, result),
                Err(ToolError::InvalidParams(message)) => error_response(id, -32602, &message),
                Err(ToolError::Tool(message)) => success_response(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": message }],
                        "isError": true
                    }),
                ),
            }
        }
        other => error_response(id, -32601, &format!("method not found: {other}")),
    };

    Some(response)
}

/// Handle a raw JSON-RPC line.
pub fn handle_line(line: &str, ctx: &ServerContext) -> Option<Value> {
    match serde_json::from_str::<Value>(line) {
        Ok(request) => handle_request(&request, ctx),
        Err(err) => Some(error_response(
            Value::Null,
            -32700,
            &format!("parse error: {err}"),
        )),
    }
}

/// Run the stdio MCP server loop until EOF.
pub fn serve_stdio(ctx: &ServerContext) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve_stdio_io(ctx, stdin.lock(), stdout.lock())
}

/// Serve line-delimited requests over any buffered input and output streams.
pub fn serve_stdio_io<R: BufRead, W: Write>(
    ctx: &ServerContext,
    input: R,
    mut out: W,
) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(&line, ctx) {
            serde_json::to_writer(&mut out, &response)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}

fn initialize_result() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": {
            "name": SERVER_NAME,
            "version": env!("CARGO_PKG_VERSION")
        }
    })
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "tuxup_list_apps",
            "description": "List all built-in catalog applications with metadata.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "tuxup_plan",
            "description": "Build a dry-run change preview for an application.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "app": {
                        "type": "string",
                        "description": "Application id from the catalog."
                    },
                    "deployment_option": { "type": "string", "enum": ["lightweight-caddy-nginx"] }
                },
                "required": ["app"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "tuxup_doctor",
            "description": "Run read-only host readiness diagnostics.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "tuxup_status",
            "description": "Report supported OS and installed applications.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "tuxup_harden_plan",
            "description": "Build a dry-run change preview for VPS hardening.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ssh_port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "authorized_keys": { "type": "string" },
                    "os": { "type": "string", "enum": ["debian-12", "ubuntu-22.04", "ubuntu-24.04"] }
                },
                "required": ["ssh_port", "authorized_keys"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "tuxup_docker_plan",
            "description": "Build a dry-run change preview for Docker Engine installation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "os": { "type": "string", "enum": ["debian-12", "ubuntu-22.04", "ubuntu-24.04"] }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "tuxup_proxy_plan",
            "description": "Build a dry-run change preview for a selected primary proxy and SSL mode.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "domain": { "type": "string" },
                    "email": { "type": "string" },
                    "upstream": { "type": "string" },
                    "proxy": { "type": "string", "enum": ["caddy", "nginx", "ols"] },
                    "ssl": { "type": "string", "enum": ["acme", "cloudflare-origin"] },
                    "cert_path": { "type": "string" },
                    "key_path": { "type": "string" },
                    "guide_url": { "type": "string" }
                },
                "required": ["domain", "upstream"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "tuxup_backup_plan",
            "description": "Build a dry-run change preview for snapshot backup.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "output": { "type": "string" }
                },
                "required": ["output"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "tuxup_restore_plan",
            "description": "Build a dry-run change preview for checksum-verified restore.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "archive": { "type": "string" },
                    "sha256": { "type": "string" }
                },
                "required": ["archive", "sha256"],
                "additionalProperties": false
            }
        }),
    ]
}

enum ToolError {
    InvalidParams(String),
    Tool(String),
}

fn call_tool(params: &Value, ctx: &ServerContext) -> Result<Value, ToolError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::InvalidParams("missing tool name".to_string()))?;
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    match name {
        "tuxup_list_apps" => Ok(tool_result(&json!({
            "categories": ctx.catalog.categories,
            "apps": ctx.catalog.apps
        }))),
        "tuxup_plan" => {
            let app_id = arguments
                .get("app")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ToolError::InvalidParams("missing string parameter `app`".to_string())
                })?;
            let app = ctx
                .catalog
                .app(app_id)
                .ok_or_else(|| ToolError::Tool(format!("unknown app `{app_id}`")))?;
            let deployment_option = arguments.get("deployment_option").and_then(Value::as_str);
            let plan = tuxup_catalog::build_compose_plan_with_deployment_option(
                app,
                &[],
                &[],
                None,
                deployment_option,
            )
            .map_err(|err| ToolError::Tool(err.to_string()))?;
            let mut executor = MockExecutor::dry_run();
            let preview =
                preview(&plan, &mut executor).map_err(|err| ToolError::Tool(err.to_string()))?;
            Ok(tool_result(&preview))
        }
        "tuxup_doctor" => {
            let report = diagnose(&SystemDoctorProbes {
                state_path: ctx.state_path.clone(),
                authorized_keys: PathBuf::from("/root/.ssh/authorized_keys"),
            });
            Ok(tool_result(&report))
        }
        "tuxup_status" => {
            let payload = status_payload(ctx);
            let has_error = !payload["state_error"].is_null() || !payload["os_error"].is_null();
            Ok(tool_result_with_error(&payload, has_error))
        }
        "tuxup_harden_plan" => {
            let port = arguments
                .get("ssh_port")
                .and_then(Value::as_u64)
                .and_then(|v| u16::try_from(v).ok())
                .ok_or_else(|| ToolError::InvalidParams("missing valid `ssh_port`".to_string()))?;
            let keys = arguments
                .get("authorized_keys")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ToolError::InvalidParams("missing string `authorized_keys`".to_string())
                })?;
            let os = parse_optional_os(arguments.get("os"))?;
            let plan = build_harden_plan(&HardenConfig::new(port, keys), os)
                .map_err(|e| ToolError::Tool(e.to_string()))?;
            let mut executor = MockExecutor::dry_run();
            let prev = preview(&plan, &mut executor).map_err(|e| ToolError::Tool(e.to_string()))?;
            Ok(tool_result(&prev))
        }
        "tuxup_docker_plan" => {
            let os = parse_optional_os(arguments.get("os"))?;
            let plan = build_docker_install_plan(&DockerConfig::default(), os)
                .map_err(|e| ToolError::Tool(e.to_string()))?;
            let mut executor = MockExecutor::dry_run();
            let prev = preview(&plan, &mut executor).map_err(|e| ToolError::Tool(e.to_string()))?;
            Ok(tool_result(&prev))
        }
        "tuxup_proxy_plan" => {
            let site = ProxySiteConfig {
                domain: arguments
                    .get("domain")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidParams("missing `domain`".to_string()))?
                    .to_string(),
                email: arguments
                    .get("email")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                upstream: arguments
                    .get("upstream")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidParams("missing `upstream`".to_string()))?
                    .to_string(),
                guide_url: arguments
                    .get("guide_url")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            };
            let engine = match arguments
                .get("proxy")
                .and_then(Value::as_str)
                .unwrap_or("caddy")
            {
                "nginx" => ProxyEngine::Nginx,
                "ols" => ProxyEngine::Ols,
                "caddy" => ProxyEngine::Caddy,
                _ => {
                    return Err(ToolError::InvalidParams(
                        "proxy must be caddy, nginx, or ols".into(),
                    ))
                }
            };
            let ssl = match arguments
                .get("ssl")
                .and_then(Value::as_str)
                .unwrap_or("acme")
            {
                "acme" => SslMode::Acme,
                "cloudflare-origin" => SslMode::CloudflareOrigin,
                _ => {
                    return Err(ToolError::InvalidParams(
                        "ssl must be acme or cloudflare-origin".into(),
                    ))
                }
            };
            if ssl == SslMode::Acme && site.email.is_empty() {
                return Err(ToolError::InvalidParams(
                    "`email` is required for ACME SSL".into(),
                ));
            }
            let installed = StateFile::load(&ctx.state_path)
                .map_err(|e| ToolError::Tool(e.to_string()))?
                .proxy_engine;
            let engine_plan = build_proxy_engine_plan_with_installed(
                &ProxyEngineConfig {
                    engine,
                    ssl,
                    certificate_path: arguments
                        .get("cert_path")
                        .and_then(Value::as_str)
                        .map(PathBuf::from),
                    private_key_path: arguments
                        .get("key_path")
                        .and_then(Value::as_str)
                        .map(PathBuf::from),
                    domain: Some(site.domain.clone()),
                    email: Some(site.email.clone()),
                    upstream: Some(site.upstream.clone()),
                    guide_url: site.guide_url.clone(),
                    profile: tuxup_core::ProxyProfile::Standard,
                },
                installed,
            )
            .map_err(|e| ToolError::Tool(e.to_string()))?;
            let mut plan = engine_plan;
            if engine == ProxyEngine::Caddy && ssl == SslMode::Acme {
                let site_plan =
                    build_proxy_site_plan(&site).map_err(|e| ToolError::Tool(e.to_string()))?;
                plan.steps.extend(site_plan.steps);
            }
            let mut executor = MockExecutor::dry_run();
            let prev = preview(&plan, &mut executor).map_err(|e| ToolError::Tool(e.to_string()))?;
            Ok(tool_result(&prev))
        }
        "tuxup_backup_plan" => {
            let output = arguments
                .get("output")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::InvalidParams("missing `output`".to_string()))?;
            let cfg = BackupConfig {
                state_dir: PathBuf::from("/var/lib/tuxup"),
                proxy_dir: PathBuf::from("/etc/caddy"),
                apps_dir: PathBuf::from("/opt/tuxup"),
                output_archive: PathBuf::from(output),
                retention_days: 7,
                rolling_archive: false,
            };
            let plan = build_backup_plan(&cfg).map_err(|e| ToolError::Tool(e.to_string()))?;
            let mut executor = MockExecutor::dry_run();
            let prev = preview(&plan, &mut executor).map_err(|e| ToolError::Tool(e.to_string()))?;
            Ok(tool_result(&prev))
        }
        "tuxup_restore_plan" => {
            let archive = arguments
                .get("archive")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::InvalidParams("missing `archive`".to_string()))?;
            let sha256 = arguments
                .get("sha256")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::InvalidParams("missing `sha256`".to_string()))?;
            let plan = build_restore_plan(Path::new(archive), sha256, Path::new("/"))
                .map_err(|e| ToolError::Tool(e.to_string()))?;
            let mut executor = MockExecutor::dry_run();
            let prev = preview(&plan, &mut executor).map_err(|e| ToolError::Tool(e.to_string()))?;
            Ok(tool_result(&prev))
        }
        other => Err(ToolError::InvalidParams(format!("unknown tool: {other}"))),
    }
}

fn status_payload(ctx: &ServerContext) -> Value {
    let state_result = StateFile::load(&ctx.state_path);
    let detected_result = tuxup_core::detect_current();
    build_status_payload(&ctx.state_path, state_result, detected_result)
}

fn parse_optional_os(value: Option<&Value>) -> Result<SupportedOs, ToolError> {
    match value {
        None | Some(Value::Null) => Ok(SupportedOs::DebianBookworm),
        Some(v) => match v.as_str() {
            Some("debian-12") => Ok(SupportedOs::DebianBookworm),
            Some("ubuntu-22.04") => Ok(SupportedOs::UbuntuJammy),
            Some("ubuntu-24.04") => Ok(SupportedOs::UbuntuNoble),
            _ => Err(ToolError::InvalidParams(
                "invalid `os`: expected `debian-12`, `ubuntu-22.04`, or `ubuntu-24.04`".to_string(),
            )),
        },
    }
}

fn build_status_payload(
    state_path: &Path,
    state_result: Result<StateFile, CoreError>,
    detected_result: Result<SupportedOs, CoreError>,
) -> Value {
    let (installed_apps, state_error, proxy_engine): (Vec<Value>, Value, Value) = match state_result
    {
        Ok(state) => {
            let installed = state
                .apps
                .values()
                .map(|app| {
                    json!({
                        "app_id": app.app_id,
                        "plan_id": app.plan_id,
                        "steps": app.steps,
                        "installed_at_unix": app.installed_at_unix
                    })
                })
                .collect();
            (
                installed,
                Value::Null,
                state
                    .proxy_engine
                    .map(|engine| Value::String(format!("{engine:?}").to_ascii_lowercase()))
                    .unwrap_or(Value::Null),
            )
        }
        Err(err) => (
            Vec::new(),
            json!({ "kind": "state_error", "message": err.to_string() }),
            Value::Null,
        ),
    };

    let (detected_os, os_error): (Value, Value) = match detected_result {
        Ok(os) => (
            json!({
                "id": os.id(),
                "name": os.pretty_name()
            }),
            Value::Null,
        ),
        Err(err) => (
            Value::Null,
            json!({ "kind": "os_error", "message": err.to_string() }),
        ),
    };

    json!({
        "state_path": state_path.display().to_string(),
        "supported_os": tuxup_catalog::SUPPORTED_OS_IDS,
        "detected_os": detected_os,
        "os_error": os_error,
        "state_error": state_error,
        "installed_apps": installed_apps,
        "proxy_engine": proxy_engine
    })
}

fn tool_result(value: &impl serde::Serialize) -> Value {
    tool_result_with_error(value, false)
}

fn tool_result_with_error(value: &impl serde::Serialize, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error
    })
}

fn success_response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuxup_catalog::builtin;

    fn ctx() -> ServerContext {
        let unique = format!(
            "tuxup-mcp-test-{}-{}/state.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        ServerContext::new(builtin(), std::env::temp_dir().join(unique))
    }

    fn call(method: &str, params: Value) -> Value {
        let request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params
        });
        handle_request(&request, &ctx()).unwrap()
    }

    #[test]
    fn initialize_handshake() {
        let response = call("initialize", json!({}));
        let result = &response["result"];
        assert_eq!(result["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(result["serverInfo"]["name"], SERVER_NAME);
        assert!(result["capabilities"]["tools"].is_object());
    }

    #[test]
    fn tools_list_exposes_all_m2_tools() {
        let response = call("tools/list", json!({}));
        let tools = response["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "tuxup_list_apps",
                "tuxup_plan",
                "tuxup_doctor",
                "tuxup_status",
                "tuxup_harden_plan",
                "tuxup_docker_plan",
                "tuxup_proxy_plan",
                "tuxup_backup_plan",
                "tuxup_restore_plan",
            ]
        );
    }

    #[test]
    fn doctor_tool_returns_read_only_report() {
        let response = call(
            "tools/call",
            json!({ "name": "tuxup_doctor", "arguments": {} }),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        let report: Value = serde_json::from_str(text).unwrap();
        assert!(report["overall"].is_string());
        assert_eq!(report["checks"].as_array().unwrap().len(), 7);
    }

    #[test]
    fn doctor_tool_result_serializes_optional_remediation() {
        let report = tuxup_core::doctor::DoctorReport {
            overall: tuxup_core::doctor::DoctorStatus::Warn,
            checks: vec![tuxup_core::doctor::DoctorCheck {
                id: "docker".into(),
                status: tuxup_core::doctor::DoctorStatus::Warn,
                summary: "Docker unavailable".into(),
                hint: Some("Check Docker".into()),
                remediation: Some("Review the dry-run plan".into()),
            }],
        };
        let result = tool_result(&report);
        let text = result["content"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(text).unwrap();
        assert_eq!(
            payload["checks"][0]["remediation"],
            "Review the dry-run plan"
        );
    }

    #[test]
    fn proxy_plan_fails_closed_when_persisted_engine_conflicts() {
        let context = ctx();
        let mut state = StateFile::new();
        state.proxy_engine = Some(ProxyEngine::Caddy);
        state.save(&context.state_path).unwrap();
        let request = json!({ "jsonrpc": "2.0", "id": 77, "method": "tools/call", "params": { "name": "tuxup_proxy_plan", "arguments": { "domain": "app.example.com", "email": "ops@example.invalid", "upstream": "localhost:8080", "proxy": "nginx" } } });
        let response = handle_request(&request, &context).unwrap();
        assert_eq!(response["result"]["isError"], true);
        let _ = std::fs::remove_file(context.state_path);
    }

    #[test]
    fn m2_plan_tools_return_dry_run_previews() {
        let r1 = call(
            "tools/call",
            json!({
                "name": "tuxup_harden_plan",
                "arguments": { "ssh_port": 2222, "authorized_keys": "/root/.ssh/authorized_keys" }
            }),
        );
        assert_eq!(r1["result"]["isError"], false);

        let r2 = call(
            "tools/call",
            json!({ "name": "tuxup_docker_plan", "arguments": {} }),
        );
        assert_eq!(r2["result"]["isError"], false);

        let r3 = call(
            "tools/call",
            json!({
                "name": "tuxup_proxy_plan",
                "arguments": { "domain": "app.example.com", "email": "ops@example.invalid", "upstream": "localhost:8080" }
            }),
        );
        assert_eq!(r3["result"]["isError"], false);

        let r4 = call(
            "tools/call",
            json!({ "name": "tuxup_backup_plan", "arguments": { "output": "/tmp/snap.tar.gz" } }),
        );
        assert_eq!(r4["result"]["isError"], false);

        let r5 = call(
            "tools/call",
            json!({ "name": "tuxup_restore_plan", "arguments": { "archive": "/tmp/snap.tar.gz", "sha256": "a".repeat(64) } }),
        );
        assert_eq!(r5["result"]["isError"], false);
    }

    #[test]
    fn list_apps_tool_returns_catalog() {
        let response = call(
            "tools/call",
            json!({ "name": "tuxup_list_apps", "arguments": {} }),
        );
        let result = &response["result"];
        assert_eq!(result["isError"], false);
        let text = result["content"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(text).unwrap();
        let apps = payload["apps"].as_array().unwrap();
        let ids: Vec<&str> = apps.iter().map(|app| app["id"].as_str().unwrap()).collect();
        assert!(ids.contains(&"tailscale"));
        assert!(ids.contains(&"navidrome"));
        assert!(ids.contains(&"filebrowser"));
        assert!(ids.contains(&"immich"));
        assert!(ids.contains(&"adguard-home"));
        assert_eq!(payload["categories"].as_array().unwrap().len(), 4);
        assert!(
            apps.iter().find(|app| app["id"] == "cloudflared").unwrap()["guide_url"].is_string()
        );
    }

    #[test]
    fn plan_tool_returns_dry_run_preview() {
        let response = call(
            "tools/call",
            json!({ "name": "tuxup_plan", "arguments": { "app": "navidrome" } }),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(text).unwrap();
        assert_eq!(payload["app_id"], "navidrome");
        assert_eq!(payload["plan_id"], "plan-navidrome");
        assert!(!payload["steps"].as_array().unwrap().is_empty());
        assert_eq!(payload["already_satisfied"], false);
    }

    #[test]
    fn plan_tool_rejects_unknown_app() {
        let response = call(
            "tools/call",
            json!({ "name": "tuxup_plan", "arguments": { "app": "nope" } }),
        );
        assert_eq!(response["result"]["isError"], true);
    }

    #[test]
    fn plan_tool_requires_app_parameter() {
        let response = call(
            "tools/call",
            json!({ "name": "tuxup_plan", "arguments": {} }),
        );
        assert_eq!(response["error"]["code"], -32602);
    }

    #[test]
    fn status_tool_reports_installed_apps() {
        let response = call(
            "tools/call",
            json!({ "name": "tuxup_status", "arguments": {} }),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(text).unwrap();
        assert_eq!(payload["installed_apps"].as_array().unwrap().len(), 0);
        assert_eq!(payload["supported_os"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn unknown_method_returns_jsonrpc_error() {
        let response = call("no/such/method", json!({}));
        assert_eq!(response["error"]["code"], -32601);
    }

    #[test]
    fn notifications_get_no_response() {
        let request = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        assert!(handle_request(&request, &ctx()).is_none());
    }

    #[test]
    fn parse_errors_return_minus_32700() {
        let response = handle_line("{not json", &ctx()).unwrap();
        assert_eq!(response["error"]["code"], -32700);
    }

    #[test]
    fn status_surfaces_state_and_os_errors_explicitly() {
        let payload = build_status_payload(
            Path::new("/tmp/state.json"),
            Err(CoreError::State("corrupt state".to_string())),
            Err(CoreError::UnsupportedOs("unsupported host".to_string())),
        );
        assert_eq!(payload["state_error"]["kind"], "state_error");
        assert!(payload["state_error"]["message"]
            .as_str()
            .unwrap()
            .contains("corrupt state"));
        assert_eq!(payload["os_error"]["kind"], "os_error");
        assert!(payload["os_error"]["message"]
            .as_str()
            .unwrap()
            .contains("unsupported host"));
        assert!(payload["detected_os"].is_null());
        assert!(payload["installed_apps"].as_array().unwrap().is_empty());
    }

    #[test]
    fn json_rpc_line_sequence_keeps_schemas_stable_and_exposes_safe_catalog_metadata() {
        let context = ctx();
        let requests = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"tuxup_list_apps","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"tuxup_plan","arguments":{"app":"wordpress"}}}),
        ];
        let responses: Vec<Value> = requests
            .iter()
            .map(|request| {
                let line = serde_json::to_string(request).unwrap();
                let result =
                    handle_line(&line, &context).expect("request returns JSON-RPC response");
                assert_eq!(result["jsonrpc"], "2.0");
                result
            })
            .collect();
        assert_eq!(responses[0]["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(responses[1]["result"]["tools"].as_array().unwrap().len(), 9);
        let catalog_text = responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        let catalog: Value = serde_json::from_str(catalog_text).unwrap();
        assert_eq!(catalog["categories"].as_array().unwrap().len(), 4);
        let apps = catalog["apps"].as_array().unwrap();
        assert!(apps.iter().any(|app| app["guide_url"].is_string()));
        for category in catalog["categories"].as_array().unwrap() {
            let id = category["id"].as_str().unwrap();
            assert!(apps.iter().any(|app| app["category"] == id));
        }
        let plan_text = responses[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        let plan: Value = serde_json::from_str(plan_text).unwrap();
        assert_eq!(plan["app_id"], "wordpress");
        assert!(!plan["steps"].as_array().unwrap().is_empty());
        for proxy in ["caddy", "nginx", "ols"] {
            let response = handle_request(
                &json!({
                    "jsonrpc":"2.0", "id": 20, "method":"tools/call",
                    "params":{"name":"tuxup_proxy_plan","arguments":{
                        "domain":"stream.example.com", "email":"operator@example.invalid",
                        "upstream":"localhost:8080", "proxy":proxy, "ssl":"acme"
                    }}
                }),
                &context,
            )
            .unwrap();
            assert_eq!(response["result"]["isError"], false, "{proxy}: {response}");
        }
        let serialized = serde_json::to_string(&responses).unwrap();
        assert!(!serialized.contains("PRIVATE_KEY_MATERIAL"));
    }

    #[test]
    fn stdio_stream_framing_handles_blank_lines_notifications_and_calls() {
        let context = ctx();
        let dir = std::env::temp_dir().join(format!("mcp-stdio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cert = dir.join("origin.crt");
        let key = dir.join("origin.key");
        std::fs::write(
            &cert,
            "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        std::fs::write(
            &key,
            format!(
                "{}\nYWJj\n{}\n",
                concat!("-----BEGIN ", "PRIVATE KEY-----"),
                concat!("-----END ", "PRIVATE KEY-----")
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let calls = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"tuxup_list_apps","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"tuxup_plan","arguments":{"app":"navidrome"}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"tuxup_proxy_plan","arguments":{"domain":"svc.example.invalid","upstream":"localhost:8080","email":"operator@example.invalid","proxy":"nginx","ssl":"acme"}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"tuxup_proxy_plan","arguments":{"domain":"svc.example.invalid","upstream":"localhost:8080","proxy":"caddy","ssl":"cloudflare-origin","cert_path":cert,"key_path":key}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"tuxup_proxy_plan","arguments":{"domain":"svc.example.invalid","upstream":"localhost:8080","proxy":"caddy","ssl":"cloudflare-origin","cert_path":dir.join("absent.crt"),"key_path":key}}}),
        ];
        let mut framed = String::from("\n  \n");
        for request in &calls {
            framed.push_str(&serde_json::to_string(request).unwrap());
            framed.push('\n');
        }
        let mut output = Vec::new();
        serve_stdio_io(
            &context,
            io::BufReader::new(io::Cursor::new(framed)),
            &mut output,
        )
        .unwrap();
        let output_text = String::from_utf8(output).unwrap();
        let responses: Vec<Value> = output_text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(responses.len(), 7);
        assert_eq!(responses[0]["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(responses[1]["result"]["tools"].as_array().unwrap().len(), 9);
        let catalog: Value = serde_json::from_str(
            responses[2]["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(catalog["categories"].as_array().unwrap().len(), 4);
        assert!(catalog["apps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|app| app["guide_url"].is_string()));
        assert_eq!(responses[3]["result"]["isError"], false);
        assert_eq!(responses[4]["result"]["isError"], false);
        assert_eq!(responses[5]["result"]["isError"], false);
        assert_eq!(responses[6]["result"]["isError"], true);
        assert!(!output_text.contains("PRIVATE_KEY_MATERIAL"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn status_reports_corrupt_state_file_as_tool_error() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "tuxup-mcp-corrupt-{}-{nanos}.json",
            std::process::id()
        ));
        std::fs::write(&path, "{not valid json").unwrap();
        let context = ServerContext::new(builtin(), path.clone());
        let request = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "tuxup_status", "arguments": {} }
        });
        let response = handle_request(&request, &context).unwrap();
        assert_eq!(response["result"]["isError"], true);
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(text).unwrap();
        assert_eq!(payload["state_error"]["kind"], "state_error");
        assert!(payload["state_error"]["message"]
            .as_str()
            .unwrap()
            .contains("parse"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn status_includes_installed_apps_without_errors() {
        let mut state = StateFile::new();
        state
            .record_app("caddy", "plan-caddy", vec!["install-caddy".to_string()])
            .unwrap();
        let payload = build_status_payload(
            Path::new("/tmp/state.json"),
            Ok(state),
            Err(CoreError::UnsupportedOs("unsupported host".to_string())),
        );
        assert!(payload["state_error"].is_null());
        assert_eq!(payload["installed_apps"].as_array().unwrap().len(), 1);
        assert_eq!(payload["installed_apps"][0]["app_id"], "caddy");
        assert_eq!(payload["os_error"]["kind"], "os_error");
    }
}
