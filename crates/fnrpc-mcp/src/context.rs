//! Per-request MCP context and connection handle.

use std::sync::Arc;
use tokio::sync::mpsc;

use crate::wire::JsonRpcMessage;

/// A handle to the connection a tool call arrived on.
///
/// `notify` is fire-and-forget; `request` is reserved for server-initiated
/// requests (sampling/roots/elicitation) which are deferred to M2.
#[derive(Debug, Clone)]
pub struct McpConnHandle {
    id: u64,
    tx: mpsc::UnboundedSender<JsonRpcMessage>,
}

impl McpConnHandle {
    pub fn new(id: u64, tx: mpsc::UnboundedSender<JsonRpcMessage>) -> Self {
        Self { id, tx }
    }
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn send(&self, msg: JsonRpcMessage) -> Result<(), String> {
        self.tx.send(msg).map_err(|e| e.to_string())
    }
    /// Server-initiated notification (no reply expected). Wired via the
    /// outbound channel; works once a transport pumps the channel.
    pub fn notify(&self, method: &str, params: serde_json::Value) -> Result<(), String> {
        self.send(JsonRpcMessage::Request(crate::wire::RpcRequest {
            jsonrpc: "2.0".into(),
            id: None,
            method: method.into(),
            params: Some(params),
        }))
    }
    /// Server-initiated request awaiting a client reply — deferred to M2.
    pub async fn request(
        &self,
        _method: &str,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value, fnrpc::error::RpcErr> {
        Err(fnrpc::error::RpcErr::new(
            "UNIMPLEMENTED",
            "server-initiated MCP requests are deferred",
        ))
    }
}

/// Context passed to tool handlers.
#[derive(Debug, Clone)]
pub struct McpRequestContext {
    pub conn: McpConnHandle,
    pub session_id: Option<String>,
    pub state: Arc<()>,
}
