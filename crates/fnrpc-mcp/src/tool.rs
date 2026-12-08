//! Tool registry and typed handler binding.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::context::McpRequestContext;
use crate::protocol::{CallToolResult, ToolDescriptor};
use fnrpc::Extensions;
use fnrpc::error::RpcError;
use fnrpc::router::RpcRouter;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A registered MCP tool: descriptor + a boxed call that deserializes JSON
/// params into the handler's typed input.
pub struct RegisteredTool<Ctx: Send + Sync + 'static> {
    pub descriptor: ToolDescriptor,
    call: Box<
        dyn Fn(Arc<Ctx>, McpRequestContext, Value) -> BoxFuture<'static, CallToolResult>
            + Send
            + Sync,
    >,
}

impl<Ctx: Send + Sync + 'static> RegisteredTool<Ctx> {
    pub fn new<I, O, E, F>(name: &str, description: Option<&str>, schema: Value, f: F) -> Self
    where
        I: DeserializeOwned + Send + 'static,
        O: serde::Serialize + Send + 'static,
        E: RpcError + Send + 'static,
        F: for<'a> Fn(&'a Ctx, McpRequestContext, I) -> BoxFuture<'a, Result<O, E>>
            + Send
            + Sync
            + 'static,
    {
        let f = Arc::new(f);
        let call = move |ctx: Arc<Ctx>,
                         mctx: McpRequestContext,
                         params: Value|
              -> BoxFuture<'static, CallToolResult> {
            let input = serde_json::from_value::<I>(params);
            let f = Arc::clone(&f);
            Box::pin(async move {
                let input = match input {
                    Ok(v) => v,
                    Err(e) => return CallToolResult::error(format!("invalid params: {e}")),
                };
                let result = f(&ctx, mctx, input).await;
                match result {
                    Ok(v) => match serde_json::to_value(v) {
                        Ok(Value::String(s)) => CallToolResult::text(s),
                        Ok(v) => CallToolResult::text(v.to_string()),
                        Err(e) => CallToolResult::error(format!("serialize: {e}")),
                    },
                    Err(e) => CallToolResult::error(e.into_rpc_err().message),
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

    /// Build a tool that dispatches through an fnrpc RpcRouter by procedure
    /// key — used by `#[rpc_query(description = "...")]` auto-registration.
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
            let router = Arc::clone(&router);
            let ctx = ctx.clone();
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

/// Registry of tools keyed by name.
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
