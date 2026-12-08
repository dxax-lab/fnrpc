//! MCP message dispatch: initialize / ping / tools/list / tools/call.

use serde_json::Value;
use std::sync::Arc;

use crate::context::{McpConnHandle, McpRequestContext};
use crate::protocol::*;
use crate::session::SessionStore;
use crate::tool::ToolRegistry;
use crate::wire::*;
use fnrpc::router::RpcRouter;

/// The protocol engine: transport-agnostic message handler.
pub struct McpServer<Ctx: Send + Sync + 'static> {
    pub(crate) ctx: Arc<Ctx>,
    pub tools: ToolRegistry<Ctx>,
    pub(crate) sessions: SessionStore,
    pub(crate) server_info: Value,
}

impl<Ctx: Send + Sync + 'static> McpServer<Ctx> {
    pub fn new(ctx: Ctx) -> Self {
        Self {
            ctx: Arc::new(ctx),
            tools: ToolRegistry::default(),
            sessions: SessionStore::default(),
            server_info: serde_json::json!({"name": "fnrpc-mcp", "version": "0.4.6"}),
        }
    }

    /// Build from an fnrpc router, registering every procedure declared with
    /// `#[rpc_query(description = "...")]` as an MCP tool.
    pub fn from_router(ctx: Ctx, router: Arc<RpcRouter<Ctx>>) -> Self {
        let mut server = Self::new(ctx);
        let wanted = std::any::TypeId::of::<Ctx>();
        for reg in fnrpc::registry::registrations() {
            if (reg.ctx_type)() != wanted {
                continue;
            }
            if let Some(desc) = reg.description {
                server
                    .tools
                    .insert(crate::tool::RegisteredTool::from_router(
                        reg.key,
                        Some(desc),
                        serde_json::json!({"type": "object"}),
                        Arc::clone(&router),
                        reg.key,
                    ));
            }
        }
        server
    }

    /// Handle one inbound message. Returns a response for requests, `None`
    /// for notifications. `conn_id`/`tx` come from the transport.
    pub async fn handle_message(
        &self,
        msg: RpcRequest,
        conn: McpConnHandle,
        session_id: Option<String>,
    ) -> Option<RpcResponse> {
        let id = msg.id.clone()?; // notifications: no response
        let result = self
            .dispatch(
                &msg.method,
                msg.params.unwrap_or(Value::Null),
                &conn,
                session_id,
            )
            .await;
        Some(match result {
            Ok(v) => RpcResponse::ok(id, v),
            Err(e) => RpcResponse::err(id, e),
        })
    }

    async fn dispatch(
        &self,
        method: &str,
        params: Value,
        conn: &McpConnHandle,
        session_id: Option<String>,
    ) -> Result<Value, RpcErrorBody> {
        match method {
            method::INITIALIZE => {
                let p: InitializeParams = serde_json::from_value(params)
                    .map_err(|e| RpcErrorBody::new(codes::INVALID_PARAMS, e.to_string()))?;
                let session = self.sessions.create(p.protocol_version.clone());
                // Session id is returned in `_meta` so HTTP transport can also
                // lift it into the Mcp-Session-Id header.
                Ok(serde_json::to_value(InitializeResult {
                    protocol_version: PROTOCOL_VERSION.into(),
                    capabilities: ServerCapabilities {
                        tools: ToolCapabilities {
                            list_changed: false,
                        },
                    },
                    server_info: self.server_info.clone(),
                    instructions: None,
                })
                .unwrap())
                .map(|mut v| {
                    v["_meta"]["sessionId"] = Value::String(session.id);
                    v
                })
            }
            method::INITIALIZED | method::PING => Ok(serde_json::json!({})),
            method::TOOLS_LIST => Ok(serde_json::to_value(ToolsListResult {
                tools: self.tools.list(),
            })
            .unwrap()),
            method::TOOLS_CALL => {
                let p: CallToolParams = serde_json::from_value(params)
                    .map_err(|e| RpcErrorBody::new(codes::INVALID_PARAMS, e.to_string()))?;
                let tool = self.tools.get(&p.name).ok_or_else(|| {
                    RpcErrorBody::new(codes::METHOD_NOT_FOUND, format!("unknown tool: {}", p.name))
                })?;
                let mctx = McpRequestContext {
                    conn: conn.clone(),
                    session_id,
                    state: Arc::new(()),
                };
                let result = tool
                    .call(self.ctx.clone(), mctx, p.arguments.unwrap_or(Value::Null))
                    .await;
                Ok(serde_json::to_value(result).unwrap())
            }
            _ => Err(RpcErrorBody::new(
                codes::METHOD_NOT_FOUND,
                format!("method not found: {method}"),
            )),
        }
    }
}
