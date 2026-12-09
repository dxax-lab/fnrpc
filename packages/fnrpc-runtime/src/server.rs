//! Thin server wrapper with axum-like wiring.

use std::sync::Arc;

use fnrpc::codec::JsonCodecPlugin;
use fnrpc::router::{RpcRouter, RpcRouterBuilder};
use fnrpc_ws::{TungsteniteIo, handle_connection};

/// Start a router builder with the default JSON codec.
pub fn router<Ctx: Send + Sync + 'static>() -> RpcRouterBuilder<Ctx, JsonCodecPlugin> {
    RpcRouterBuilder::<Ctx>::new()
}

/// Owns a router and application context, and serves it over a transport.
///
/// No runtime `Any` map, no trait objects: the context type is concrete and
/// every dependency is resolved at compile time (`Provider` / `BorrowState`).
pub struct Server<Ctx: Send + Sync + 'static> {
    router: Arc<RpcRouter<Ctx>>,
    ctx: Ctx,
}

impl<Ctx: Send + Sync + Clone + 'static> Server<Ctx> {
    pub fn new(router: RpcRouter<Ctx>, ctx: Ctx) -> Self {
        Self {
            router: Arc::new(router),
            ctx,
        }
    }

    /// Serve over WebSocket on the given address. One task per connection;
    /// the loop is the same as `examples/with-ws`.
    pub async fn serve_ws(self, addr: String) -> Result<(), String> {
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .map_err(|e| e.to_string())?;
        loop {
            let (socket, _) = listener.accept().await.map_err(|e| e.to_string())?;
            let ws = tokio_tungstenite::accept_async(socket)
                .await
                .map_err(|e| e.to_string())?;
            let router = Arc::clone(&self.router);
            let ctx = self.ctx.clone();
            tokio::spawn(async move {
                let _ = handle_connection(router, ctx, TungsteniteIo(ws)).await;
            });
        }
    }
}
