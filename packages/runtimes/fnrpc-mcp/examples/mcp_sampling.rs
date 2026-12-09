//! MCP stdio server with a tool that uses server-initiated sampling.

use std::sync::Arc;

use fnrpc_mcp::context::McpRequestContext;
use fnrpc_mcp::protocol::{CallToolResult, ToolDescriptor};
use fnrpc_mcp::tool::{BoxFuture, RegisteredTool};
use fnrpc_mcp::Server;
use serde_json::json;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), String> {
    let mut server = Server::new(());
    server.engine_mut().tools.insert(RegisteredTool::with_context(
        ToolDescriptor {
            name: "summarize".into(),
            description: Some("Ask the client LLM to summarize text".into()),
            input_schema: json!({"type": "object", "properties": {"text": {"type": "string"}}}),
        },
        |_: Arc<()>, mctx: McpRequestContext, params: serde_json::Value| -> BoxFuture<'static, CallToolResult> {
            Box::pin(async move {
                match mctx.conn.request("sampling/createMessage", json!({
                    "messages": [{"role": "user", "content": {"type": "text", "text": params["text"]}}],
                    "maxTokens": 64,
                })).await {
                    Ok(v) => CallToolResult::text(v["content"]["text"].as_str().unwrap_or("").to_string()),
                    Err(e) => CallToolResult::error(e.message),
                }
            })
        },
    ));
    server.serve_stdio().await
}
