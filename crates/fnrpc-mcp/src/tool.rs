//! Tool registry. Tools are RPC procedures marked with `#[rpc_query(tool)]`;
//! calls dispatch through the typed `RpcRouter`.

fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;

use crate::context::McpRequestContext;
use crate::protocol::{CallToolResult, ToolDescriptor};
use fnrpc::Extensions;
use fnrpc::router::RpcRouter;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A registered MCP tool backed by an fnrpc procedure.
pub struct RegisteredTool<Ctx: Send + Sync + 'static> {
    pub descriptor: ToolDescriptor,
    call: Box<
        dyn Fn(Arc<Ctx>, McpRequestContext, Value) -> BoxFuture<'static, CallToolResult>
            + Send
            + Sync,
    >,
}

impl<Ctx: Send + Sync + 'static> RegisteredTool<Ctx> {
    /// Register a tool whose handler receives the per-request MCP context,
    /// enabling server-initiated requests (`ctx.conn.request(...)`) such as
    /// sampling, roots, and elicitation.
    pub fn with_context(
        descriptor: ToolDescriptor,
        call: impl Fn(Arc<Ctx>, McpRequestContext, Value) -> BoxFuture<'static, CallToolResult>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        Self {
            descriptor,
            call: Box::new(call),
        }
    }

    /// Dispatch through an fnrpc RpcRouter by procedure key.
    pub fn from_router(
        name: &str,
        description: Option<&str>,
        schema: Value,
        router: Arc<RpcRouter<Ctx>>,
        key: &'static str,
    ) -> Self {
        let call = move |ctx: Arc<Ctx>,
                         _mctx: McpRequestContext,
                         params: Value|
              -> BoxFuture<'static, CallToolResult> {
            let ctx = ctx.clone();
            let router = Arc::clone(&router);
            Box::pin(async move {
                let input = serde_json::to_vec(&params).unwrap_or_default();
                let mut ext = Extensions::new();
                let result = match router.dispatch_call(&ctx, key, &input, false, &mut ext) {
                    Ok(fnrpc::handler::CallResult::Once(fut)) => fut.await,
                    Ok(_) => Err(fnrpc::error::RpcErr::internal("stream is not a tool")),
                    Err(e) => Err(e),
                };
                match result {
                    Ok(out) => match serde_json::from_slice::<Value>(&out.data) {
                        Ok(Value::String(s)) => CallToolResult::text(s),
                        Ok(v) => CallToolResult::text(v.to_string()),
                        Err(e) => CallToolResult::error(format!("decode: {e}")),
                    },
                    Err(e) => CallToolResult::error(e.message),
                }
            })
        };
        Self {
            descriptor: ToolDescriptor {
                name: name.into(),
                description: description.map(str::to_string),
                input_schema: schema,
            },
            call: Box::new(call),
        }
    }

    pub async fn call(
        &self,
        ctx: Arc<Ctx>,
        mctx: McpRequestContext,
        params: Value,
    ) -> CallToolResult {
        (self.call)(ctx, mctx, params).await
    }
}

pub struct ToolRegistry<Ctx: Send + Sync + 'static> {
    tools: HashMap<String, RegisteredTool<Ctx>>,
}

impl<Ctx: Send + Sync + 'static> Default for ToolRegistry<Ctx> {
    fn default() -> Self {
        Self {
            tools: HashMap::new(),
        }
    }
}

impl<Ctx: Send + Sync + 'static> ToolRegistry<Ctx> {
    pub fn insert(&mut self, tool: RegisteredTool<Ctx>) {
        self.tools.insert(tool.descriptor.name.clone(), tool);
    }
    pub fn list(&self) -> Vec<ToolDescriptor> {
        let mut v: Vec<_> = self.tools.values().map(|t| t.descriptor.clone()).collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }
    pub fn get(&self, name: &str) -> Option<&RegisteredTool<Ctx>> {
        self.tools.get(name)
    }
}
