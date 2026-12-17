#![forbid(unsafe_code)]
//! Minimal stdio JSON-RPC 2.0 MCP server exposing read-only tuxup tools.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use serde_json::{json, Value};
use tuxup_catalog::{plan_for, Catalog};
use tuxup_core::{preview, MockExecutor, StateFile};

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
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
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
                    }
                },
                "required": ["app"],
                "additionalProperties": false
            }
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
            let plan =
                plan_for(&ctx.catalog, app_id).map_err(|err| ToolError::Tool(err.to_string()))?;
            let mut executor = MockExecutor::dry_run();
            let preview =
                preview(&plan, &mut executor).map_err(|err| ToolError::Tool(err.to_string()))?;
            Ok(tool_result(&preview))
        }
        "tuxup_status" => Ok(tool_result(&status_payload(ctx))),
        other => Err(ToolError::Tool(format!("unknown tool: {other}"))),
    }
}

fn status_payload(ctx: &ServerContext) -> Value {
    let state = StateFile::load(&ctx.state_path).unwrap_or_default();
    let installed: Vec<Value> = state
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
    let detected_os = tuxup_core::detect_current().ok().map(|os| {
        json!({
            "id": os.id(),
            "name": os.pretty_name()
        })
    });

    json!({
        "state_path": ctx.state_path.display().to_string(),
        "supported_os": tuxup_catalog::SUPPORTED_OS_IDS,
        "detected_os": detected_os,
        "installed_apps": installed
    })
}

fn tool_result(value: &impl serde::Serialize) -> Value {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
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
    fn tools_list_exposes_three_tools() {
        let response = call("tools/list", json!({}));
        let tools = response["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["tuxup_list_apps", "tuxup_plan", "tuxup_status"]);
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
        assert!(!ids.contains(&"immich"));
        assert_eq!(payload["categories"].as_array().unwrap().len(), 4);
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
        assert_eq!(payload["supported_os"].as_array().unwrap().len(), 2);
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
}
