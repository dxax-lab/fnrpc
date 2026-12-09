//! End-to-end MCP Streamable HTTP handshake + tools/call.

fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use serde::Deserialize;
use serde_json::json;

#[derive(Clone)]
struct AppState;

#[derive(Deserialize, specta::Type)]
struct EchoInput {
    text: String,
}

#[derive(Debug, serde::Serialize, specta::Type, fnrpc::RpcError)]
struct EchoErr {
    msg: String,
}
impl std::fmt::Display for EchoErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg)
    }
}

#[fnrpc::rpc_query(tool, description = "Echo text")]
async fn echo(_s: &AppState, input: EchoInput) -> Result<String, EchoErr> {
    Ok(input.text)
}

#[tokio::test]
async fn http_handshake_and_tools_call() {
    let router = std::sync::Arc::new(
        fnrpc::router::RpcRouterBuilder::<AppState>::new()
            .route_fn(__fnrpc_echo_struct)
            .build(),
    );
    let app = fnrpc_mcp::Server::from_router(AppState, router).into_router();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let url = format!("http://{addr}/mcp");
    let init = client.post(&url).json(&json!({
        "jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"1"}}
    })).send().await.unwrap();
    let sid = init
        .headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(
        init.json::<serde_json::Value>().await.unwrap()["result"]["protocolVersion"],
        "2025-11-25"
    );

    let call = client.post(&url)
        .header("mcp-session-id", sid)
        .json(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"echo","arguments":{"text":"hi"}}}))
        .send().await.unwrap();
    let body: serde_json::Value = call.json().await.unwrap();
    assert_eq!(body["result"]["content"][0]["text"], "hi");
}
