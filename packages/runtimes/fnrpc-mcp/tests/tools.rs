//! Transport-agnostic tests: dispatch and tool error mapping.

fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use fnrpc_mcp::dispatch::McpServer;
use fnrpc_mcp::wire::{Id, RpcErrorBody, RpcRequest};
use serde::Deserialize;
use serde_json::json;

#[derive(Clone)]
struct AppState {
    prefix: String,
}

#[derive(Debug, serde::Serialize, specta::Type, fnrpc::RpcError)]
#[rpc_error(code = "ECHO_FAIL")]
struct EchoErr {
    msg: String,
}
impl std::fmt::Display for EchoErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg)
    }
}

#[derive(Deserialize, specta::Type)]
struct EchoInput {
    text: String,
}

#[fnrpc::rpc(tool, description = "Echo text")]
async fn echo(_state: &AppState, input: EchoInput) -> Result<String, EchoErr> {
    if input.text == "fail" {
        Err(EchoErr { msg: "boom".into() })
    } else {
        Ok(input.text)
    }
}

#[fnrpc::rpc(method = "get")]
async fn rpc_only(_state: &AppState, _input: EchoInput) -> Result<String, EchoErr> {
    Ok("rpc".into())
}

fn engine() -> McpServer<AppState> {
    let router = std::sync::Arc::new(
        fnrpc::router::RpcRouterBuilder::<AppState>::new()
            .route_fn(__fnrpc_echo_struct)
            .route_fn(__fnrpc_rpc_only_struct)
            .build(),
    );
    fnrpc_mcp::Server::from_router(AppState { prefix: ">".into() }, router).into_engine()
}

fn req(method: &str, params: serde_json::Value) -> RpcRequest {
    RpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(Id::Num(1)),
        method: method.into(),
        params: Some(params),
    }
}

fn conn() -> fnrpc_mcp::context::McpConnHandle {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    fnrpc_mcp::context::McpConnHandle::new(1, tx, std::sync::Arc::new(fnrpc_mcp::pending::PendingRequests::default()))
}

#[tokio::test]
async fn initialize_returns_capabilities_and_session() {
    let e = engine();
    let resp = e.handle_message(req("initialize", json!({
        "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name":"t","version":"1"}
    })), conn(), None).await.unwrap();
    let result = resp.result.unwrap();
    assert_eq!(result["protocolVersion"], "2025-11-25");
    assert!(result["_meta"]["sessionId"].is_string());
}

#[tokio::test]
async fn tools_list_and_call() {
    let e = engine();
    let list = e
        .handle_message(req("tools/list", json!({})), conn(), None)
        .await
        .unwrap();
    assert_eq!(list.result.unwrap()["tools"][0]["name"], "echo");
    let call = e
        .handle_message(
            req(
                "tools/call",
                json!({"name":"echo","arguments":{"text":"hi"}}),
            ),
            conn(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(call.result.unwrap()["content"][0]["text"], "hi");
}

#[tokio::test]
async fn tool_error_is_is_error_result() {
    let e = engine();
    let resp = e
        .handle_message(
            req(
                "tools/call",
                json!({"name":"echo","arguments":{"text":"fail"}}),
            ),
            conn(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(resp.result.unwrap()["isError"], true);
}

#[tokio::test]
async fn unknown_tool_is_method_not_found() {
    let e = engine();
    let resp = e
        .handle_message(
            req("tools/call", json!({"name":"nope","arguments":{}})),
            conn(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(resp.error.unwrap().code, -32601);
}

#[tokio::test]
async fn notification_gets_no_response() {
    let e = engine();
    let n = RpcRequest {
        jsonrpc: "2.0".into(),
        id: None,
        method: "notifications/initialized".into(),
        params: None,
    };
    assert!(e.handle_message(n, conn(), None).await.is_none());
    let _ = RpcErrorBody::new(-1, "x");
}

#[tokio::test]
async fn only_marked_procedures_are_tools() {
    let e = engine();
    let list = e
        .handle_message(req("tools/list", json!({})), conn(), None)
        .await
        .unwrap();
    let names: Vec<String> = list.result.unwrap()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert!(names.contains(&"echo".to_string()));
    assert!(!names.contains(&"rpc_only".to_string()));
}

#[tokio::test]
async fn tool_has_generated_input_schema() {
    use fnrpc::registry::registrations;
    let reg = registrations().find(|r| r.key == "echo").unwrap();
    assert!(reg.is_tool);
    assert_eq!(reg.description, Some("Echo text"));
    let found = fnrpc_contract::reflect::find(reg.key).is_some();
    println!("REFLECTION_FOUND={found}");
    let schema = fnrpc_contract::schema_for_type(reg.key);
    assert!(
        schema.is_object(),
        "schema should be a JSON object: {schema}"
    );
    assert!(
        schema.get("properties").is_some() || schema.get("$defs").is_some(),
        "schema has type definitions: {schema}"
    );
}
