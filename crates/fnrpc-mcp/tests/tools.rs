//! Transport-agnostic tests: dispatch and tool error mapping.

use fnrpc_mcp::dispatch::McpServer;
use fnrpc_mcp::wire::{Id, RpcErrorBody, RpcRequest};
use serde::Deserialize;
use serde_json::json;

#[derive(Clone)]
struct AppState {
    prefix: String,
}

#[derive(Debug, serde::Serialize, fnrpc::RpcError)]
#[rpc_error(code = "ECHO_FAIL")]
struct EchoErr {
    msg: String,
}
impl std::fmt::Display for EchoErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct EchoInput {
    text: String,
}

async fn echo(
    _state: &AppState,
    _ctx: fnrpc_mcp::context::McpRequestContext,
    input: EchoInput,
) -> Result<String, EchoErr> {
    if input.text == "fail" {
        Err(EchoErr { msg: "boom".into() })
    } else {
        Ok(input.text)
    }
}

fn engine() -> McpServer<AppState> {
    let mut e = McpServer::new(AppState { prefix: ">".into() });
    e.tools.insert(fnrpc_mcp::tool::RegisteredTool::new(
        "echo",
        Some("Echo text"),
        json!({"type": "object"}),
        |state: &AppState, ctx, input| {
            Box::pin(echo(state, ctx, input))
                as fnrpc_mcp::tool::BoxFuture<'_, Result<String, EchoErr>>
        },
    ));
    e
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
    fnrpc_mcp::context::McpConnHandle::new(1, tx)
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

// ── role separation: rpc_query without #[tool] is not an MCP tool ────────

#[derive(Deserialize, schemars::JsonSchema, specta::Type)]
struct PingInput {}

#[fnrpc::rpc_query]
async fn rpc_only(_ctx: &AppState2, _input: PingInput) -> Result<String, fnrpc::error::RpcErr> {
    Ok("pong".into())
}

#[derive(Clone)]
struct AppState2;

#[fnrpc_mcp::tool(description = "MCP only")]
#[fnrpc::rpc_query]
async fn both(_ctx: &AppState2, _input: PingInput) -> Result<String, fnrpc::error::RpcErr> {
    Ok("both".into())
}

#[tokio::test]
async fn only_explicit_tools_are_exposed() {
    let router = std::sync::Arc::new(
        fnrpc::router::RpcRouterBuilder::<AppState2>::new()
            .route_fn(__fnrpc_token_rpc_only)
            .route_fn(__fnrpc_token_both)
            .build(),
    );
    let e = fnrpc_mcp::dispatch::McpServer::from_router(AppState2, router);
    let names: Vec<String> = e.tools.list().into_iter().map(|t| t.name).collect();
    assert_eq!(names, vec!["both"], "rpc_only must not leak into MCP tools");
}

// ── MCP-only tool (no #[rpc_query], no router) ───────────────────────────

#[derive(Clone)]
struct ToolOnlyState;

#[derive(Deserialize, schemars::JsonSchema)]
struct ToolOnlyInput {
    text: String,
}

#[derive(Debug, serde::Serialize, fnrpc::RpcError)]
struct ToolOnlyErr {
    msg: String,
}
impl std::fmt::Display for ToolOnlyErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg)
    }
}

#[fnrpc_mcp::tool(description = "MCP-only tool")]
async fn tool_only(_ctx: &ToolOnlyState, input: ToolOnlyInput) -> Result<String, ToolOnlyErr> {
    Ok(input.text)
}

#[tokio::test]
async fn mcp_only_tool_works_without_router() {
    let e = fnrpc_mcp::Server::from_registry(ToolOnlyState).into_engine();
    let names: Vec<String> = e.tools.list().into_iter().map(|t| t.name).collect();
    assert_eq!(names, vec!["tool_only"]);
    let resp = e
        .handle_message(
            req(
                "tools/call",
                json!({"name":"tool_only","arguments":{"text":"hello"}}),
            ),
            conn(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(resp.result.unwrap()["content"][0]["text"], "hello");
}
