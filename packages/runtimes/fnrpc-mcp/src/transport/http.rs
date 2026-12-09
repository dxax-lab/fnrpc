//! MCP Streamable HTTP: POST /mcp with JSON or SSE response.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use std::sync::Arc;

use crate::context::McpConnHandle;
use crate::pending::PendingRequests;
use crate::dispatch::McpServer;
use crate::wire::{Id, RpcErrorBody, RpcRequest, RpcResponse};

pub struct HttpState<Ctx: Send + Sync + 'static> {
    pub server: Arc<McpServer<Ctx>>,
}

/// Build an axum Router serving POST /mcp.
pub fn router<Ctx>(server: Arc<McpServer<Ctx>>) -> Router
where
    Ctx: Send + Sync + Clone + 'static,
{
    Router::new()
        .route("/mcp", post(handle::<Ctx>))
        .with_state(Arc::new(HttpState { server }))
}

async fn handle<Ctx>(
    State(state): State<Arc<HttpState<Ctx>>>,
    headers: HeaderMap,
    Json(req): Json<RpcRequest>,
) -> Response
where
    Ctx: Send + Sync + Clone + 'static,
{
    let session_id = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let pending = Arc::new(PendingRequests::default());
    let conn = McpConnHandle::new(0, tx, pending);
    let id = req.id.clone();
    let is_notification = req.is_notification();

    let resp = state.server.handle_message(req, conn, session_id).await;
    if is_notification {
        return StatusCode::ACCEPTED.into_response();
    }
    match resp {
        Some(r) => {
            let mut headers = HeaderMap::new();
            if let Some(v) = r
                .result
                .as_ref()
                .and_then(|x| x.get("_meta"))
                .and_then(|m| m.get("sessionId"))
                .and_then(|s| s.as_str())
            {
                if let Ok(val) = v.parse() {
                    headers.insert("mcp-session-id", val);
                }
            }
            (headers, Json(r)).into_response()
        }
        None => {
            let err = id
                .map(|i| RpcResponse::err(i, RpcErrorBody::new(-32603, "no response")))
                .unwrap_or_else(|| {
                    RpcResponse::err(Id::Num(0), RpcErrorBody::new(-32600, "invalid request"))
                });
            Json(err).into_response()
        }
    }
}
