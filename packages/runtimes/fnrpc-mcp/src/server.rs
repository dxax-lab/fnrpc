//! Builder with axum-like ergonomics.

fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use std::sync::Arc;

use crate::dispatch::McpServer;

/// Public server builder. `Ctx` is the application state, extracted by tool
/// handlers via `BorrowState`/`StateRef` (fNRPC core, no DI mechanism here).
pub struct Server<Ctx: Send + Sync + 'static> {
    engine: McpServer<Ctx>,
}

impl<Ctx: Send + Sync + Clone + 'static> Server<Ctx> {
    pub fn new(ctx: Ctx) -> Self {
        Self {
            engine: McpServer::new(ctx),
        }
    }

    /// Build from `#[rpc_query(tool)]` registrations matching Ctx.
    /// Requires a router to dispatch calls (tools are RPC procedures).
    pub fn from_router(ctx: Ctx, router: Arc<fnrpc::router::RpcRouter<Ctx>>) -> Self {
        let mut engine = McpServer::new(ctx);
        let wanted = std::any::TypeId::of::<Ctx>();
        for reg in fnrpc::registry::registrations() {
            if !reg.is_tool || (reg.ctx_type)() != wanted {
                continue;
            }
            engine
                .tools
                .insert(crate::tool::RegisteredTool::from_router(
                    reg.key,
                    reg.description,
                    fnrpc_contract::schema_for_type(reg.key),
                    Arc::clone(&router),
                    reg.key,
                ));
        }
        Self { engine }
    }

    pub fn into_engine(self) -> McpServer<Ctx> {
        self.engine
    }

    /// Mutable access to the engine, for registering custom tools that need
    /// the per-request MCP context (e.g. server-initiated sampling).
    pub fn engine_mut(&mut self) -> &mut McpServer<Ctx> {
        &mut self.engine
    }

    /// Build an axum Router for Streamable HTTP (feature `http`).
    #[cfg(feature = "http")]
    pub fn into_router(self) -> axum::Router {
        crate::transport::http::router(Arc::new(self.engine))
    }

    /// Serve MCP over stdio (NDJSON). Requires feature `stdio`.
    #[cfg(feature = "stdio")]
    pub async fn serve_stdio(self) -> Result<(), String> {
        crate::transport::stdio::serve_stdio(Arc::new(self.engine)).await
    }
}
