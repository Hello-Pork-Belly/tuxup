use serde_json::{json, Value};
use std::io::{BufReader, Cursor};
use tuxup_mcp::{serve_stdio_io, ServerContext};

struct TempDir(std::path::PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn stdio_protocol_covers_every_read_only_tool_and_fail_closed_errors() {
    let root = std::env::temp_dir().join(format!("tuxup-mcp-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let _cleanup = TempDir(root.clone());
    let state = root.join("state.json");
    let before = std::fs::read(&state).ok();
    let ctx = ServerContext::new(tuxup_catalog::load_builtin().unwrap(), state.clone());
    let requests = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"tuxup_list_apps","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"tuxup_plan","arguments":{"app":"navidrome"}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"tuxup_doctor","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"tuxup_status","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"tuxup_harden_plan","arguments":{"ssh_port":22,"authorized_keys":"/tmp/keys"}}}),
        json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"tuxup_docker_plan","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"tuxup_proxy_plan","arguments":{"domain":"svc.example.invalid","upstream":"localhost:8080","email":"operator@example.invalid","proxy":"caddy","ssl":"acme"}}}),
        json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"tuxup_backup_plan","arguments":{"output":"/tmp/snapshot.tar"}}}),
        json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"tuxup_restore_plan","arguments":{"archive":"/tmp/snapshot.tar","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}}),
        json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"tuxup_plan","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":14,"method":"no/such/method","params":{}}),
    ];
    let mut framed = requests
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    framed.push_str("\n{malformed\n");
    let mut output = Vec::new();
    serve_stdio_io(&ctx, BufReader::new(Cursor::new(framed)), &mut output).unwrap();
    let responses: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 15);
    assert_eq!(
        responses[0]["result"]["protocolVersion"],
        tuxup_mcp::PROTOCOL_VERSION
    );
    assert_eq!(responses[1]["result"]["tools"].as_array().unwrap().len(), 9);
    for response in &responses[2..11] {
        assert!(response.get("result").is_some(), "{response}");
    }
    assert_eq!(responses[11]["error"]["code"], -32602);
    assert_eq!(responses[12]["error"]["code"], -32602);
    assert_eq!(responses[13]["error"]["code"], -32601);
    assert_eq!(responses[14]["error"]["code"], -32700);
    assert_eq!(std::fs::read(&state).ok(), before);
}
