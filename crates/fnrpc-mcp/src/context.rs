//! Per-request MCP context and connection handle.

use std::sync::Arc;

use crate::pending::PendingRequests;
use tokio::sync::mpsc;

use crate::wire::JsonRpcMessage;

/// A handle to the connection a tool call arrived on.
///
/// `notify` is fire-and-forget; `request` sends a server-initiated request
/// and awaits the client's JSON-RPC response (sampling/roots/elicitation).
#[derive(Debug, Clone)]
pub struct McpConnHandle {
    id: u64,
    tx: mpsc::UnboundedSender<JsonRpcMessage>,
    pending: Arc<PendingRequests>,
}

impl McpConnHandle {
    pub fn new(
        id: u64,
        tx: mpsc::UnboundedSender<JsonRpcMessage>,
        pending: Arc<PendingRequests>,
    ) -> Self {
        Self { id, tx, pending }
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
    /// Server-initiated request awaiting a client reply.
    ///
    /// Sends a JSON-RPC request with a fresh (negative) id and waits for the
    /// client's matching response. The transport must route inbound
    /// `RpcResponse` messages to [`PendingRequests::resolve`].
    pub async fn request(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, fnrpc::error::RpcErr> {
        let (id, rx) = self.pending.register();
        if let Err(e) = self.send(JsonRpcMessage::Request(crate::wire::RpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(id.clone()),
            method: method.into(),
            params: Some(params),
        })) {
            self.pending.cancel(&id);
            return Err(fnrpc::error::RpcErr::new("INTERNAL_ERROR", e));
        }
        match rx.await {
            Ok(result) => result.map_err(|e| {
                fnrpc::error::RpcErr::new(format!("MCP_{}", e.code), e.message)
            }),
            Err(_) => Err(fnrpc::error::RpcErr::new(
                "INTERNAL_ERROR",
                "client disconnected before responding",
            )),
        }
    }

    /// Access the pending request tracker (for transport response routing).
    pub fn pending(&self) -> &Arc<PendingRequests> {
        &self.pending
    }
}

/// Context passed to tool handlers.
#[derive(Debug, Clone)]
pub struct McpRequestContext {
    pub conn: McpConnHandle,
    pub session_id: Option<String>,
    pub state: Arc<()>,
}
