//! Builder with axum-like ergonomics.

use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::Arc;

use crate::context::McpRequestContext;
use crate::dispatch::McpServer;
use crate::tool::RegisteredTool;
use fnrpc::error::RpcError;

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

    /// Register a typed tool. `input_schema` comes from `schemars::JsonSchema`.
    pub fn tool<I, O, E, F>(mut self, name: &str, description: &str, f: F) -> Self
    where
        I: DeserializeOwned + JsonSchema + Send + 'static,
        O: Serialize + Send + 'static,
        E: RpcError + Send + 'static,
        F: for<'a> Fn(&'a Ctx, McpRequestContext, I) -> crate::tool::BoxFuture<'a, Result<O, E>>
            + Send
            + Sync
            + 'static,
    {
        let schema = schemars::schema_for!(I);
        let schema = serde_json::to_value(schema).unwrap_or(Value::Null);
        self.engine
            .tools
            .insert(RegisteredTool::new(name, Some(description), schema, f));
        self
    }

    /// Register a typed tool by mutable reference (used by `#[mcp_tool]`).
    pub fn register_tool<I, O, E, F>(&mut self, name: &str, description: &str, schema: Value, f: F)
    where
        I: serde::de::DeserializeOwned + schemars::JsonSchema + Send + 'static,
        O: Serialize + Send + 'static,
        E: RpcError + Send + 'static,
        F: for<'a> Fn(&'a Ctx, McpRequestContext, I) -> crate::tool::BoxFuture<'a, Result<O, E>>
            + Send
            + Sync
            + 'static,
    {
        self.engine
            .tools
            .insert(RegisteredTool::new(name, Some(description), schema, f));
    }

    /// Build a server from all `#[fnrpc_mcp::tool]` registrations matching Ctx.
    /// Works for MCP-only tools (no fnrpc router needed).
    pub fn from_registry(ctx: Ctx) -> Self {
        let mut server = Self::new(ctx);
        let wanted = std::any::TypeId::of::<Ctx>();
        for reg in crate::registry::registrations() {
            if (reg.ctx_type)() == wanted {
                (reg.register)(&mut server);
            }
        }
        server
    }

    /// Build a server whose tools are the `#[rpc_query(description = "...")]`
    /// procedures from an fnrpc router. One function = RPC + MCP tool.
    pub fn from_router(ctx: Ctx, router: Arc<fnrpc::router::RpcRouter<Ctx>>) -> Self {
        Self {
            engine: McpServer::from_router(ctx, router),
        }
    }

    pub fn into_engine(self) -> McpServer<Ctx> {
        self.engine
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
