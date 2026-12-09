//! WebSocket adapter for xitca-web.
//!
//! xitca's WebSocket uses a callback model (`on_msg`) rather than a
//! Stream/Sink. This adapter bridges it to fnrpc's transport-neutral
//! `WsIo` so the same multiplexed call/subscription logic is reused:
//!
//! ```ignore
//! use xitca_web::handler::{handler_service, websocket::WebSocket};
//! use fnrpc_xitca::ws::serve_ws;
//!
//! async fn ws_handler(mut ws: WebSocket) -> WebSocket {
//!     let sender = ws.msg_sender().downgrade();
//!     let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
//!     ws.on_msg(move |_, msg| {
//!         let tx = tx.clone();
//!         Box::pin(async move { let _ = tx.send(msg); })
//!     });
//!     tokio::spawn(serve_ws(router, ctx, sender, rx));
//!     ws
//! }
//! ```

use std::sync::Arc;

use fnrpc::router::RpcRouter;
use fnrpc_ws::WsIo;
use tokio::sync::mpsc;
use xitca_web::handler::websocket::{Message, ResponseSender, ResponseWeakSender};

/// `WsIo` implementation bridging xitca's callback-style WebSocket to fnrpc.
pub struct XitcaWsIo {
    rx: mpsc::UnboundedReceiver<Message>,
    sender: ResponseWeakSender,
}

impl WsIo for XitcaWsIo {
    async fn recv(&mut self) -> Option<Result<Vec<u8>, String>> {
        loop {
            match self.rx.recv().await {
                Some(Message::Binary(b)) => return Some(Ok(b.to_vec())),
                Some(Message::Text(t)) => return Some(Ok(t.as_bytes().to_vec())),
                Some(Message::Continuation(_)) => continue,
                None => return None,
            }
        }
    }

    async fn send(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        let sender = self
            .sender
            .upgrade()
            .ok_or_else(|| "websocket sender closed".to_string())?;
        sender.binary(bytes).await.map_err(|e| e.to_string())
    }

    async fn close(&mut self) -> Result<(), String> {
        // Dropping the weak sender is enough; xitca owns the connection.
        Ok(())
    }
}

/// Serve fnrpc over an xitca WebSocket connection.
pub async fn serve_ws<Ctx: Send + Sync + Clone + 'static>(
    router: Arc<RpcRouter<Ctx>>,
    ctx: Ctx,
    sender: ResponseWeakSender,
    rx: mpsc::UnboundedReceiver<Message>,
) {
    let _ = fnrpc_ws::handle_connection(router, ctx, XitcaWsIo { rx, sender }).await;
}

/// Convenience re-export of the sender type for handler setup.
pub type Sender = ResponseSender;
