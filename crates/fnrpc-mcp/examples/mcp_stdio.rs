//! MCP stdio server. A tool marked only with `#[fnrpc_mcp::tool]` works
//! without any fnrpc router.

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

/// MCP-only tool: no `#[rpc_query]`, no router needed.
#[fnrpc_mcp::tool(description = "Echo text")]
async fn echo(_ctx: &AppState, input: EchoInput) -> Result<String, EchoErr> {
    Ok(input.text)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), String> {
    fnrpc_mcp::Server::from_registry(AppState)
        .serve_stdio()
        .await
}
