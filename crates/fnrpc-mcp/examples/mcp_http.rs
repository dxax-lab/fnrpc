//! MCP Streamable HTTP server — POST /mcp with JSON response + session header.

use serde::Deserialize;

#[derive(Clone)]
struct AppState;

#[derive(Deserialize, schemars::JsonSchema)]
struct EchoInput {
    text: String,
}

#[derive(Debug, serde::Serialize, fnrpc::RpcError)]
struct EchoErr {
    msg: String,
}
impl std::fmt::Display for EchoErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg)
    }
}

#[fnrpc_mcp::tool(description = "Echo text")]
async fn echo(_ctx: &AppState, input: EchoInput) -> Result<String, EchoErr> {
    Ok(input.text)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let app = fnrpc_mcp::Server::from_registry(AppState).into_router();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000")
        .await
        .unwrap();
    println!("MCP HTTP server at http://127.0.0.1:3000/mcp");
    axum::serve(listener, app).await.unwrap();
}
