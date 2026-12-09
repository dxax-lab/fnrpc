//! MCP stdio server. Tools are `#[rpc_query(tool)]` functions.

fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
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
async fn main() -> Result<(), String> {
    let router = std::sync::Arc::new(fnrpc::router!(AppState));
    fnrpc_mcp::Server::from_router(AppState, router)
        .serve_stdio()
        .await
}
