//! Axum integration for fnrpc.
//!
//! Provides a [`handle`] async fn that dispatches an HTTP request through
//! a [`fnrpc::router::RpcRouter`]. Both regular query/mutate and subscribe
//! (SSE) procedures are supported. Subscribe handlers return a streaming
//! `text/event-stream` response.
//!
//! Use it to mount fnrpc endpoints into an Axum application:
//!
//! ```ignore
//! use std::sync::Arc;
//! use axum::{Router, routing::get};
//! use fnrpc::router::RpcRouterBuilder;
//! use fnrpc_axum::{FnrpcState, handle};
//!
//! let router = RpcRouterBuilder::<MyCtx>::new()
//!     .route_fn(my_handler)
//!     .subscribe(my_sub)
//!     .build();
//!
//! let state = FnrpcState::new(router, |_headers| MyCtx { ... });
//!
//! let app = Router::new()
//!     .route("/{*path}", get(handle::<MyCtx>).post(handle::<MyCtx>))
//!     .with_state(Arc::new(state));
//! ```
//!
//! Subscribe handlers are automatically detected by path and served as SSE
//! streams. No separate route configuration is needed.

pub mod ws;

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use fnrpc::error::RpcErr;
use fnrpc::router::RpcRouter;
use futures::StreamExt;
use http_body_util::BodyExt;

/// Application state holding a router and a context factory.
pub struct FnrpcState<Ctx: Send + Sync + 'static> {
    router: Arc<RpcRouter<Ctx>>,
    ctx_factory: Arc<dyn Fn(&HeaderMap) -> Ctx + Send + Sync>,
}

impl<Ctx: Send + Sync + 'static> FnrpcState<Ctx> {
    /// Create a new state with a router and a context factory.
    pub fn new(
        router: RpcRouter<Ctx>,
        ctx_factory: impl Fn(&HeaderMap) -> Ctx + Send + Sync + 'static,
    ) -> Self {
        Self {
            router: Arc::new(router),
            ctx_factory: Arc::new(ctx_factory),
        }
    }

    /// Access the router (e.g. for the WebSocket adapter).
    pub fn router(&self) -> Arc<RpcRouter<Ctx>> {
        Arc::clone(&self.router)
    }

    /// Create a new state from an already-arc'd router (for sharing).
    pub fn from_arc(
        router: Arc<RpcRouter<Ctx>>,
        ctx_factory: impl Fn(&HeaderMap) -> Ctx + Send + Sync + 'static,
    ) -> Self {
        Self {
            router,
            ctx_factory: Arc::new(ctx_factory),
        }
    }
}

/// Dispatch an RPC call through the router stored in Axum application state.
///
/// Regular query/mutate handlers return a buffered JSON response.
/// Subscribe handlers return a streaming SSE (`text/event-stream`) response.
pub async fn handle<Ctx>(
    State(state): State<Arc<FnrpcState<Ctx>>>,
    headers: HeaderMap,
    method: Method,
    Path(path): Path<String>,
    RawQuery(raw_query): RawQuery,
    body: Body,
) -> Response
where
    Ctx: Send + Sync + 'static,
{
    let ctx = (state.ctx_factory)(&headers);

    // Check if this path is a subscribe handler
    if state.router.has_subscribe(&path) {
        let raw_input: Vec<u8> = if method == Method::GET {
            // Extract and URL-decode the "input" query parameter
            raw_query
                .unwrap_or_default()
                .split('&')
                .find_map(|pair| {
                    let mut parts = pair.splitn(2, '=');
                    let key = parts.next()?;
                    let val = parts.next()?;
                    if key == "input" {
                        Some(urlencoding_decode(val))
                    } else {
                        None
                    }
                })
                .unwrap_or_default()
                .into_bytes()
        } else {
            let mut buf = Vec::new();
            let mut body = body;
            while let Some(frame) = body.frame().await {
                match frame {
                    Ok(frame) => {
                        if let Ok(data) = frame.into_data() {
                            buf.extend_from_slice(&data)
                        }
                    }
                    Err(_) => {
                        let err = RpcErr::bad_request("body read error");
                        return (StatusCode::BAD_REQUEST, axum::Json(err)).into_response();
                    }
                }
            }
            buf
        };

        // BigInt fields (sent as strings) are converted to numbers by the
        // handler using its own schema — no client `meta` envelope needed.
        let input = raw_input;

        let mut extensions = fnrpc::Extensions::new();
        match state
            .router
            .dispatch_call(&ctx, &path, &input, false, &mut extensions)
        {
            Ok(fnrpc::handler::CallResult::Stream(stream)) => {
                let sse_stream = stream.map(|item| {
                    let data = match item {
                        Ok(bytes) => format!("data: {}\n\n", String::from_utf8_lossy(&bytes)),
                        Err(e) => format!(
                            "data: {}\n\n",
                            serde_json::to_string(&e).unwrap_or_default()
                        ),
                    };
                    Ok::<_, std::convert::Infallible>(data)
                });
                let body = axum::body::Body::from_stream(sse_stream);
                Response::builder()
                    .status(StatusCode::OK)
                    .header("content-type", "text/event-stream")
                    .header("cache-control", "no-cache")
                    .body(body)
                    .unwrap()
            }
            Ok(fnrpc::handler::CallResult::Once(_)) => {
                let err = RpcErr::internal("subscribe path returned a single value");
                (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(err)).into_response()
            }
            Err(e) => {
                let status = match e.code.as_str() {
                    "NOT_FOUND" => StatusCode::NOT_FOUND,
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                };
                (status, axum::Json(e)).into_response()
            }
        }
    } else {
        let input: Vec<u8> = if method == Method::GET {
            raw_query.unwrap_or_default().into_bytes()
        } else {
            let mut buf = Vec::new();
            let mut body = body;
            while let Some(frame) = body.frame().await {
                match frame {
                    Ok(frame) => {
                        if let Ok(data) = frame.into_data() {
                            buf.extend_from_slice(&data)
                        }
                    }
                    Err(_) => {
                        let err = RpcErr::bad_request("body read error");
                        return (StatusCode::BAD_REQUEST, axum::Json(err)).into_response();
                    }
                }
            }
            buf
        };

        let is_get = method == Method::GET;
        let mut extensions = fnrpc::Extensions::new();
        let result = match state
            .router
            .dispatch_call(&ctx, &path, &input, is_get, &mut extensions)
        {
            Ok(fnrpc::handler::CallResult::Once(future)) => future.await,
            Ok(fnrpc::handler::CallResult::Stream(_)) => {
                Err(RpcErr::internal("unary path returned a stream"))
            }
            Err(e) => Err(e),
        };

        match result {
            Ok(out) => {
                let status = out
                    .http
                    .as_ref()
                    .and_then(|h| h.status)
                    .unwrap_or(StatusCode::OK);
                let mut builder = Response::builder().status(status);
                if let Some(headers) = out.http.as_ref().and_then(|h| h.headers.as_ref()) {
                    for (name, value) in headers.iter() {
                        builder = builder.header(name, value);
                    }
                }
                builder
                    .body(axum::body::Body::from(out.data.into_owned()))
                    .unwrap()
            }
            Err(e) => {
                let status = match e.code.as_str() {
                    "BAD_REQUEST" => StatusCode::BAD_REQUEST,
                    "NOT_FOUND" => StatusCode::NOT_FOUND,
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                };
                (status, axum::Json(e)).into_response()
            }
        }
    }
}

/// Minimal percent-decoding for query values.
///
/// Decoded bytes are accumulated into a `Vec<u8>` and converted to a `String`
/// with UTF-8 in one pass, so multi-byte sequences (e.g. CJK characters) are
/// decoded correctly instead of each byte being cast to a `char`.
fn urlencoding_decode(s: &str) -> String {
    let mut bytes: Vec<u8> = Vec::with_capacity(s.len());
    let mut iter = s.bytes();
    while let Some(b) = iter.next() {
        match b {
            b'+' => bytes.push(b' '),
            b'%' => {
                let hi = iter.next().and_then(|c| hex_val(c));
                let lo = iter.next().and_then(|c| hex_val(c));
                match (hi, lo) {
                    (Some(h), Some(l)) => bytes.push(h << 4 | l),
                    _ => bytes.push(b'%'),
                }
            }
            _ => bytes.push(b),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
