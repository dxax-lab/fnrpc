//! Transport-agnostic server assembly for fnrpc.
//!
//! Like Effect's `RpcServer`, this crate is a pure dispatch engine: it holds
//! a router and context, and delegates transport concerns to a [`Protocol`]
//! implementation supplied by the caller. It depends on NO concrete runtime
//! (WS/HTTP/stdio) — those live in their own crates and implement `Protocol`.

use std::sync::Arc;

use fnrpc::router::{RpcRouter, RpcRouterBuilder};

pub mod connection;
pub use connection::ConnHandle;

/// Start a router builder with the default JSON codec.
pub fn router<Ctx: Send + Sync + 'static>() -> RpcRouterBuilder<Ctx, fnrpc::codec::JsonCodecPlugin> {
    RpcRouterBuilder::<Ctx>::new()
}

/// A transport protocol: given a router and app context, serve until done.
///
/// Implemented by transport crates (e.g. `fnrpc-ws`). Generic over `Ctx` so
/// dispatch stays statically dispatched — no trait objects, no boxed futures
/// on the hot path.
pub trait Protocol<Ctx: Send + Sync + 'static>: Sized {
    fn serve(
        self,
        router: Arc<RpcRouter<Ctx>>,
        ctx: Ctx,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;
}

/// Owns a router, application context, and a transport protocol.
pub struct Server<Ctx: Send + Sync + 'static, P> {
    router: Arc<RpcRouter<Ctx>>,
    ctx: Ctx,
    protocol: P,
}

impl<Ctx: Send + Sync + Clone + 'static, P: Protocol<Ctx>> Server<Ctx, P> {
    pub fn new(router: RpcRouter<Ctx>, ctx: Ctx, protocol: P) -> Self {
        Self {
            router: Arc::new(router),
            ctx,
            protocol,
        }
    }

    /// Hand router + context to the protocol; all transport logic lives there.
    pub async fn run(self) -> Result<(), String> {
        self.protocol.serve(self.router, self.ctx).await
    }
}
