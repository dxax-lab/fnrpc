//! Per-connection identity + outbound byte channel.
//!
//! Transport-agnostic: the WS driver (and any future transport) creates one
//! of these per connection and injects it into request `Extensions`. Server-
//! initiated requests/notifications are skeletons until MCP defines frames.

use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct ConnHandle {
    id: u64,
    tx: mpsc::UnboundedSender<Vec<u8>>,
}

impl ConnHandle {
    pub fn new(id: u64, tx: mpsc::UnboundedSender<Vec<u8>>) -> Self {
        Self { id, tx }
    }

    /// Stable id for this connection (two calls on one connection see the
    /// same id; different connections see different ids).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Send raw bytes to the client. Transport drivers use this today; the
    /// typed `request`/`notify` API will use it once server-initiated frames exist.
    pub fn send_raw(&self, bytes: Vec<u8>) -> Result<(), String> {
        self.tx.send(bytes).map_err(|e| e.to_string())
    }

    /// Server-initiated request awaiting a client reply. Deferred until MCP
    /// fixes the wire frame shape.
    pub async fn request(
        &self,
        _method: &str,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value, fnrpc::error::RpcErr> {
        Err(fnrpc::error::RpcErr::new(
            "UNIMPLEMENTED",
            "server-initiated requests are not wired yet (MCP task)",
        ))
    }

    /// Server-initiated notification (no reply expected). Deferred.
    pub fn notify(
        &self,
        _method: &str,
        _params: serde_json::Value,
    ) -> Result<(), fnrpc::error::RpcErr> {
        Err(fnrpc::error::RpcErr::new(
            "UNIMPLEMENTED",
            "server-initiated notifications are not wired yet (MCP task)",
        ))
    }
}
