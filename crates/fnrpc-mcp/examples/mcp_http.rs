//! MCP Streamable HTTP server — POST /mcp with JSON response + session header.

use serde::Deserialize;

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
async fn echo(_ctx: &AppState, input: EchoInput) -> Result<String, EchoErr> {
    Ok(input.text)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let router = std::sync::Arc::new(
        fnrpc::router::RpcRouterBuilder::<AppState>::new()
            .route_fn(__fnrpc_token_echo)
            .build(),
    );
    let app = fnrpc_mcp::Server::from_router(AppState, router).into_router();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000")
        .await
        .unwrap();
    println!("MCP HTTP server at http://127.0.0.1:3000/mcp");
    axum::serve(listener, app).await.unwrap();
}
