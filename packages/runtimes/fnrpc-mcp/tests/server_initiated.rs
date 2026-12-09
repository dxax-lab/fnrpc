//! Server-initiated MCP requests (sampling/roots/elicitation primitive).

use std::sync::Arc;

use fnrpc_mcp::context::McpConnHandle;
use fnrpc_mcp::pending::PendingRequests;
use fnrpc_mcp::wire::{Id, JsonRpcMessage, RpcResponse};

#[tokio::test]
async fn request_sends_and_resolves_client_response() {
    let pending = Arc::new(PendingRequests::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<JsonRpcMessage>();
    let conn = McpConnHandle::new(1, tx, pending.clone());

    let task = tokio::spawn(async move { conn.request("sampling/createMessage", serde_json::json!({"maxTokens": 10})).await });

    // Server sent a request with a negative id.
    let sent = rx.recv().await.unwrap();
    let JsonRpcMessage::Request(req) = sent else { panic!("expected request") };
    assert_eq!(req.method, "sampling/createMessage");
    let id = req.id.unwrap();
    assert!(matches!(id, Id::Num(n) if n < 0), "server ids must not collide with client ids");
    assert_eq!(pending.len(), 1);

    // Client replies; transport routes it to the pending map.
    let resp = RpcResponse::ok(id.clone(), serde_json::json!({"content": {"type": "text", "text": "hi"}}));
    assert!(pending.resolve(resp));
    assert!(pending.is_empty());

    let result = task.await.unwrap().unwrap();
    assert_eq!(result["content"]["text"], "hi");
}

#[tokio::test]
async fn request_propagates_client_error() {
    let pending = Arc::new(PendingRequests::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<JsonRpcMessage>();
    let conn = McpConnHandle::new(1, tx, pending.clone());

    let task = tokio::spawn(async move { conn.request("elicitation/create", serde_json::json!({})).await });
    let JsonRpcMessage::Request(req) = rx.recv().await.unwrap() else { panic!() };
    let id = req.id.unwrap();

    let resp = RpcResponse::err(id, fnrpc_mcp::wire::RpcErrorBody::new(-32602, "invalid params"));
    pending.resolve(resp);
    let err = task.await.unwrap().unwrap_err();
    assert_eq!(err.message, "invalid params");
}

#[tokio::test]
async fn unsolicited_response_is_ignored() {
    let pending = Arc::new(PendingRequests::default());
    assert!(!pending.resolve(RpcResponse::ok(Id::Num(999), serde_json::json!({}))));
}

#[test]
fn stdio_tool_can_request_client_sampling() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_mcp_sampling"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut line = String::new();
    let mut read_json = |line: &mut String| -> serde_json::Value {
        line.clear();
        stdout.read_line(line).unwrap();
        serde_json::from_str(line.trim()).unwrap()
    };

    // initialize
    writeln!(stdin, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-11-25","capabilities":{{}},"clientInfo":{{"name":"t","version":"1"}}}}}}"#).unwrap();
    let _ = read_json(&mut line);

    // call the summarizing tool
    writeln!(stdin, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"summarize","arguments":{{"text":"hello world"}}}}}}"#).unwrap();

    // server sends a sampling/createMessage request with a negative id
    let sampling = read_json(&mut line);
    assert_eq!(sampling["method"], "sampling/createMessage", "{sampling}");
    let sampling_id = sampling["id"].clone();

    // client responds to the server-initiated request
    writeln!(stdin, "{}", serde_json::json!({
        "jsonrpc": "2.0",
        "id": sampling_id,
        "result": {"content": {"type": "text", "text": "a summary"}}
    })).unwrap();

    // tool result arrives after the sampling reply
    let tool_result = read_json(&mut line);
    assert_eq!(tool_result["id"], 2, "{tool_result}");
    assert_eq!(tool_result["result"]["content"][0]["text"], "a summary", "{tool_result}");

    drop(stdin);
    let _ = child.kill();
}
