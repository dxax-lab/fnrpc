//! Example MCP server over stdio.

use serde::Deserialize;
use serde_json::json;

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

async fn echo(
    _s: &AppState,
    _c: fnrpc_mcp::context::McpRequestContext,
    input: EchoInput,
) -> Result<String, EchoErr> {
    Ok(input.text)
}

#[tokio::main]
async fn main() -> Result<(), String> {
    fnrpc_mcp::Server::new(AppState)
        .tool("echo", "Echo text", |s, c, i| {
            Box::pin(echo(s, c, i)) as fnrpc_mcp::tool::BoxFuture<'_, Result<String, EchoErr>>
        })
        .serve_stdio()
        .await
}
