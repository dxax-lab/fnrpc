//! Optional transport-semantics middleware: map framework errors to an HTTP
//! status while keeping one error body format.
//!
//! Without this layer, transports use their own default (framework error →
//! 500). Attach it when you want `RpcErr.code` to select a status, e.g.
//! `BAD_REQUEST → 400`, `NOT_FOUND → 404`.

use std::borrow::Cow;
use std::sync::Arc;

use http::StatusCode;

use crate::error::{RpcStatusCode, RpcErr};
use crate::middlewares::hook::HookLayer;
use crate::output::RpcOutput;

/// How an [`RpcErr`] maps to an HTTP status.
pub type StatusMapper = Arc<dyn Fn(&RpcErr) -> StatusCode + Send + Sync>;

/// A layer that rewrites `Err(RpcErr)` into an `Ok(RpcOutput)` carrying the
/// serialized error and an explicit HTTP status. Transport adapters only
/// honour `out.http.status`; they no longer need their own code→status map.
pub fn error_status_layer<Ctx: Send + Sync + 'static>(mapper: StatusMapper) -> HookLayer<Ctx> {
    HookLayer::new().after(move |_ctx, _path, result| {
        if let Err(err) = result {
            let status = mapper(err);
            let body = serde_json::to_vec(err).unwrap_or_default();
            *result = Ok(RpcOutput {
                data: Cow::Owned(body),
                http: Some(crate::output::HttpInfo {
                    status: Some(status),
                    headers: None,
                }),
                content_type: None,
            });
        }
    })
}

/// Default mapper: `BAD_REQUEST → 400`, `NOT_FOUND → 404`, else 500.
pub fn default_status(err: &RpcErr) -> StatusCode {
    match err.code {
        RpcStatusCode::BadRequest => StatusCode::BAD_REQUEST,
        RpcStatusCode::NotFound => StatusCode::NOT_FOUND,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}
