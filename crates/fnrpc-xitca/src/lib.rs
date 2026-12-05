//! xitca-web integration for fnrpc.
//!
//! Provides a [`handle`] function that dispatches an HTTP request through
//! a [`fnrpc::router::RpcRouter`]. Use it to mount fnrpc endpoints into
//! a xitca-web application:
//!
//! ```ignore
//! use fnrpc::router::RpcRouterBuilder;
//! use fnrpc_xitca::{FnrpcState, handle};
//! use xitca_web::{App, route::get, service::fn_service};
//!
//! let router = RpcRouterBuilder::<MyCtx>::new()
//!     .route_fn(my_handler)
//!     .build();
//!
//! let state = FnrpcState::new(router, |_headers| MyCtx { ... });
//!
//! App::new()
//!     .with_state(state)
//!     .at("/{*path}", get(fn_service(handle)).post(fn_service(handle)))
//!     .serve()
//!     .bind("0.0.0.0:3000")?
//!     .run()
//!     .wait()
//!     .unwrap();
//! ```

pub mod ws;

use std::borrow::Cow;
use std::sync::Arc;

use fnrpc::error::RpcErr;
use fnrpc::router::RpcRouter;
use futures::StreamExt;
use xitca_web::WebContext;
use xitca_web::body::{BodyExt, Frame, ResponseBody, StreamBody};
use xitca_web::bytes::Bytes;
use xitca_web::http::HeaderMap;
use xitca_web::http::header::{CONTENT_TYPE, HeaderValue};
use xitca_web::http::{Method, StatusCode, WebResponse};

/// Application state holding a router and a context factory.
///
/// Pass this to `App::with_state(state)` when setting up the xitca-web application.
pub struct FnrpcState<Ctx: Send + Sync + 'static> {
    router: Arc<RpcRouter<Ctx>>,
    ctx_factory: Arc<dyn Fn(&HeaderMap) -> Ctx + Send + Sync>,
}

impl<Ctx: Send + Sync + 'static> Clone for FnrpcState<Ctx> {
    fn clone(&self) -> Self {
        Self {
            router: Arc::clone(&self.router),
            ctx_factory: Arc::clone(&self.ctx_factory),
        }
    }
}

impl<Ctx: Send + Sync + 'static> FnrpcState<Ctx> {
    /// Create a new state with a router and a context factory.
    ///
    /// The context factory receives the request headers and returns the
    /// application context (e.g., database connection, auth info).
    pub fn new(
        router: RpcRouter<Ctx>,
        ctx_factory: impl Fn(&HeaderMap) -> Ctx + Send + Sync + 'static,
    ) -> Self {
        Self {
            router: Arc::new(router),
            ctx_factory: Arc::new(ctx_factory),
        }
    }
}

/// Dispatch an RPC call through the router stored in xitca-web's application state.
///
/// The application state must be a [`FnrpcState<Ctx>`](FnrpcState). Pass it via
/// `App::with_state(state)`.
///
/// Regular query/mutate handlers return a buffered JSON response.
/// Subscribe handlers return a streaming SSE (`text/event-stream`) response.
pub async fn handle<Ctx>(
    mut ctx: WebContext<'_, FnrpcState<Ctx>>,
) -> Result<WebResponse, xitca_web::error::Error>
where
    Ctx: Send + Sync + 'static,
{
    let (path, method, input) = {
        let req = ctx.req();
        let method = req.method().clone();
        let path = req.uri().path().strip_prefix('/').unwrap_or("").to_string();
        let input: Cow<'_, [u8]> = if method == Method::GET {
            req.uri().query().unwrap_or("").as_bytes().into()
        } else {
            let body = ctx.body_get_mut();
            let mut buf = Vec::new();
            while let Some(chunk) = body.data().await {
                let chunk = chunk.map_err(|_| {
                    xitca_web::error::Error::from(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "body read error",
                    ))
                })?;
                buf.extend_from_slice(chunk.as_ref());
            }
            buf.into()
        };
        (path, method, input)
    };

    let state: &FnrpcState<Ctx> = ctx.state();
    let app_ctx = (state.ctx_factory)(ctx.req().headers());

    // Check if this path is a subscribe handler
    if state.router.has_subscribe(&path) {
        // For subscribe, re-parse input from query string on GET to extract
        // the URL-decoded "input" parameter, matching dispatch's behavior.
        let raw_input = if method == Method::GET {
            std::str::from_utf8(&input)
                .unwrap_or("")
                .split('&')
                .find_map(|pair| {
                    let mut parts = pair.splitn(2, '=');
                    let key = parts.next()?;
                    let val = parts.next()?;
                    if key == "input" {
                        Some(percent_decode(val))
                    } else {
                        None
                    }
                })
                .unwrap_or_default()
                .into_bytes()
        } else {
            input.to_vec()
        };
        // BigInt fields (sent as strings) are converted to numbers by the
        // handler using its own schema — no client `meta` envelope needed.
        let sub_input = raw_input;
        let mut extensions = fnrpc::Extensions::new();
        match state
            .router
            .dispatch_call(&app_ctx, &path, &sub_input, false, &mut extensions)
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
                    Ok::<_, std::convert::Infallible>(Frame::Data(Bytes::from(data)))
                });
                let body = ResponseBody::body(StreamBody::new(sse_stream)).into_boxed();
                Ok(xitca_web::http::Response::builder()
                    .status(StatusCode::OK)
                    .header(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"))
                    .header("cache-control", HeaderValue::from_static("no-cache"))
                    .body(body)
                    .unwrap())
            }
            Ok(fnrpc::handler::CallResult::Once(_)) => {
                let err = RpcErr::internal("subscribe path returned a single value");
                let body = serde_json::to_vec(&err).unwrap_or_default();
                Ok(xitca_web::http::Response::builder()
                    .status(StatusCode::INTERNAL_SERVER_ERROR)
                    .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
                    .body(ResponseBody::bytes(Bytes::from(body)))
                    .unwrap())
            }
            Err(e) => {
                let status = match e.code.as_str() {
                    "NOT_FOUND" => StatusCode::NOT_FOUND,
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                };
                let body = serde_json::to_vec(&e).unwrap_or_default();
                Ok(xitca_web::http::Response::builder()
                    .status(status)
                    .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
                    .body(ResponseBody::bytes(Bytes::from(body)))
                    .unwrap())
            }
        }
    } else {
        let is_get = method == Method::GET;
        let mut extensions = fnrpc::Extensions::new();
        let result =
            match state
                .router
                .dispatch_call(&app_ctx, &path, &input, is_get, &mut extensions)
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
                let mut builder = xitca_web::http::Response::builder().status(status);
                if let Some(headers) = out.http.as_ref().and_then(|h| h.headers.as_ref()) {
                    for (name, value) in headers.iter() {
                        builder = builder.header(name, value);
                    }
                }
                let resp_body = match &out.data {
                    Cow::Borrowed(b"null") => ResponseBody::bytes(Bytes::from_static(b"null")),
                    Cow::Borrowed(slice) => ResponseBody::bytes(Bytes::from_static(*slice)),
                    Cow::Owned(vec) => ResponseBody::bytes(Bytes::copy_from_slice(vec)),
                };
                Ok(builder.body(resp_body).unwrap())
            }
            Err(e) => {
                let status = match e.code.as_str() {
                    "BAD_REQUEST" => StatusCode::BAD_REQUEST,
                    "NOT_FOUND" => StatusCode::NOT_FOUND,
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                };
                let body = serde_json::to_vec(&e).unwrap_or_default();
                Ok(xitca_web::http::Response::builder()
                    .status(status)
                    .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
                    .body(ResponseBody::bytes(Bytes::from(body)))
                    .unwrap())
            }
        }
    }
}

/// Minimal percent-decoding for query values.
fn percent_decode(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'+' => result.push(' '),
            b'%' => {
                let hi = bytes.next().and_then(|c| hex_val(c));
                let lo = bytes.next().and_then(|c| hex_val(c));
                match (hi, lo) {
                    (Some(h), Some(l)) => result.push((h << 4 | l) as char),
                    _ => result.push('%'),
                }
            }
            _ => result.push(b as char),
        }
    }
    result
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
