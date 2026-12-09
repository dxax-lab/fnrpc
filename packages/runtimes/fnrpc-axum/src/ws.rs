//! WebSocket adapter for axum: serve fnrpc's multiplexed RPC protocol over
//! an axum-upgraded WebSocket, reusing `fnrpc_ws::handle_connection`.
//!
//! ```ignore
//! use axum::{Router, routing::get, extract::ws::WebSocketUpgrade};
//!
//! async fn ws_handler(
//!     ws: WebSocketUpgrade,
//!     State(state): State<Arc<FnrpcState<Ctx>>>,
//! ) -> Response {
//!     let router = Arc::clone(&state.router);
//!     let ctx = /* build Ctx */;
//!     ws.on_upgrade(move |socket| async move {
//!         let _ = fnrpc_ws::handle_connection(router, ctx, AxumWsIo(socket)).await;
//!     })
//! }
//! ```

use axum::extract::ws::{Message, WebSocket};
use fnrpc_ws::WsIo;
use futures::{SinkExt, StreamExt};

/// `WsIo` adapter over axum's `WebSocket`.
pub struct AxumWsIo(pub WebSocket);

impl WsIo for AxumWsIo {
    async fn recv(&mut self) -> Option<Result<Vec<u8>, String>> {
        loop {
            match self.0.next().await {
                Some(Ok(Message::Binary(b))) => return Some(Ok(b.to_vec())),
                Some(Ok(Message::Text(t))) => return Some(Ok(t.as_bytes().to_vec())),
                Some(Ok(Message::Close(_))) | None => return None,
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Some(Err(e.to_string())),
            }
        }
    }
    async fn send(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.0
            .send(Message::Binary(bytes.into()))
            .await
            .map_err(|e| e.to_string())
    }
    async fn close(&mut self) -> Result<(), String> {
        SinkExt::close(&mut self.0).await.map_err(|e| e.to_string())
    }
}
