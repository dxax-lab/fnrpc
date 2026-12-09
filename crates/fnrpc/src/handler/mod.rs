//! Handler traits for RPC functions.
//!
//! - [`RpcFn`] for typed query & mutate procedures.
//! - [`RawRpcFn`] for raw byte-buffer handlers.
//! - [`RpcSubscribe`] for subscriptions.

use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;

use futures::StreamExt;
use futures::stream::Stream;
pub mod bytes_handler;
pub mod rpc_output;
use crate::{error::RpcErr, handler::bytes_handler::BytesHandlerFn, output::RpcOutput};
pub use rpc_output::{RpcOutputFn, RpcOutputHandlerFn};

/// TypeScript type reference info for a single type (input or output).
#[cfg(feature = "contract-gen")]
#[derive(Debug, Clone)]
pub struct TsTypeInfo {
    /// TypeScript type reference name (e.g. `"HealthCheckOutput"`) or inline expression.
    pub ts_ref: String,
}

/// TypeScript type reference info for a single type (input/output/error).
/// This is a plain string holder — no specta dependency in core.
#[derive(Debug, Clone)]
pub struct TsTypeInfo {
    pub ts_ref: String,
}

/// Marker trait for procedure input/output types.
#[cfg(feature = "bigint-schema")]
pub trait RpcType: specta::Type + 'static {}
#[cfg(feature = "bigint-schema")]
impl<T: specta::Type + 'static> RpcType for T {}

#[cfg(not(feature = "bigint-schema"))]
pub trait RpcType: 'static {}
#[cfg(not(feature = "bigint-schema"))]
impl<T: 'static> RpcType for T {}

/// Typed RPC function trait using serde serialization.
///
/// # Defaults
///
/// - [`METHOD`](Self::METHOD) = `"POST"`
///
/// There is no query/mutate split — one procedure is one thing. Override
/// `METHOD` with `#[rpc(method = "get")]` when GET semantics are wanted.
pub trait RpcFn<Ctx>: Send + Sync {
    type Input: RpcType;
    type Output: RpcType;
    const KEY: &'static str;
    /// HTTP method: "POST" (default, input from body) or "GET" (query string).
    const METHOD: &'static str = "POST";

    /// Decode wire bytes into the typed input. Emitted by `#[rpc]` using the
    /// crate-wide codec from `set_codec!` — serde is NOT required here.
    fn decode_input(bytes: &[u8], is_get: bool) -> Result<Self::Input, RpcErr>;

    /// Encode the typed output into wire bytes. Also codec-owned.
    fn encode_output(output: &Self::Output) -> Result<Vec<u8>, RpcErr>;

    fn call(
        ctx: &Ctx,
        input: Self::Input,
    ) -> Pin<Box<dyn Future<Output = Result<Self::Output, RpcErr>> + Send + '_>>;
}

// ── RawRpcFn (zero-serialization byte handlers) ───────────

/// A raw RPC function that operates directly on byte buffers.
///
/// Unlike [`RpcFn`], this trait bypasses serde serialization entirely.
/// Raw handlers are not included in contract generation.
pub trait RawRpcFn<Ctx>: Send + Sync {
    const KEY: &'static str;
    fn call<'a>(
        ctx: &'a Ctx,
        input: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'a>>;
}

// ── Subscription traits ────────────────────────────────────

/// Typed RPC subscribe trait.
pub trait RpcSubscribe<Ctx>: Send + Sync {
    type Input: RpcType;
    type Output: RpcType;
    const KEY: &'static str;
    const METHOD: &'static str = "GET";

    fn decode_input(bytes: &[u8]) -> Result<Self::Input, RpcErr>;
    fn encode_item(item: &Self::Output) -> Result<Vec<u8>, RpcErr>;

    fn call(
        ctx: &Ctx,
        input: Self::Input,
    ) -> Pin<Box<dyn Stream<Item = Result<Self::Output, RpcErr>> + Send + 'static>>;
}

// ── Unified dispatch result ────────────────────────────────

/// The result of dispatching any procedure, whether single-value or streaming.
///
/// This enum is the single abstraction transport layers see. The `Once`
/// variant reuses the already-boxed future from the existing fast path, so
/// unifying dispatch does **not** add an allocation to query/mutate calls.
/// Only streaming procedures take the `Stream` variant, which was already
/// boxed on the old `dispatch_subscribe` path.
pub enum CallResult<'a> {
    /// A single response (query / mutate). Zero extra boxing vs. the
    /// pre-unification `HandlerFn::call` path.
    Once(Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>>),
    /// A stream of responses (subscribe / any future streaming procedure).
    Stream(Pin<Box<dyn Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>>),
}

impl<'a> CallResult<'a> {
    /// Kind of this result, for transports that need to pick a response shape.
    pub fn is_stream(&self) -> bool {
        matches!(self, CallResult::Stream(_))
    }

    /// Consume a single-value result. Panics on a streaming result.
    pub async fn into_once(self) -> Result<RpcOutput, RpcErr> {
        match self {
            CallResult::Once(f) => f.await,
            CallResult::Stream(_) => panic!("fnrpc: expected a single-value call result"),
        }
    }

    /// Consume a streaming result. Panics on a single-value result.
    pub fn into_stream(
        self,
    ) -> Pin<Box<dyn Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>> {
        match self {
            CallResult::Stream(s) => s,
            CallResult::Once(_) => panic!("fnrpc: expected a streaming call result"),
        }
    }
}

/// Object-safe dispatcher for subscribe procedures, produced by a codec plugin.
///
/// Symmetric to [`HandlerFn`]: it owns the whole wire protocol for one typed
/// subscription (decode input → `RpcSubscribe::call` → encode each item).
pub trait SubscribeFn<Ctx>: Send + Sync {
    fn call(
        &self,
        ctx: &Ctx,
        input: &[u8],
    ) -> Pin<Box<dyn Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>>;
}

// ── HandlerFn trait (avoids Arc::clone by borrowing &self) ──

/// Object-safe dispatch trait produced by a [`CodecPlugin`](crate::codec::CodecPlugin).
///
/// It owns the whole wire protocol for one typed procedure: parsing the
/// request bytes, decoding into the handler's input, calling the handler, and
/// encoding the response. The codec is bound at `route_fn` time (when the
/// concrete handler type is still known), so nothing is type-erased per call
/// beyond the vtable dispatch that was already here.
pub trait HandlerFn<Ctx>: Send + Sync {
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        is_get: bool,
    ) -> Pin<Box<dyn Future<Output = Result<crate::output::RpcOutput, RpcErr>> + Send + 'a>>;
}

// ── Handler enum (unified dispatch) ──────────────────────
/// A unified handler that can be either a typed RPC function or a bytes handler.
pub enum Handler<Ctx: Send + Sync + 'static> {
    /// Typed RPC function — codec owns request/response bytes.
    Rpc { f: Box<dyn HandlerFn<Ctx>> },
    /// Bytes handler — raw input/output.
    Bytes(Box<dyn BytesHandlerFn<Ctx>>),
    /// Raw handler returning [`RpcOutput`](crate::output::RpcOutput) — may carry
    /// an HTTP status code and/or headers via `RpcOutput::http`.
    RpcOutput(Box<dyn RpcOutputHandlerFn<Ctx>>),
}

impl<Ctx: Send + Sync + 'static> Handler<Ctx> {
    /// Call the handler returning the already-boxed future, without the
    /// extra boxing that an `async fn` wrapper would add.
    ///
    /// Used by the unified [`CallResult`](crate::handler::CallResult) dispatch
    /// path to keep the unary fast path allocation-identical.
    pub fn call_boxed<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        is_get: bool,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        match self {
            Handler::Rpc { f } => f.call(ctx, input, is_get),
            Handler::Bytes(f) => Box::pin(async move {
                let bytes = f.call(ctx, input).await?;
                Ok(RpcOutput {
                    data: bytes,
                    http: None,
                content_type: None,
                })
            }),
            // `RpcOutputHandlerFn::call` already returns a boxed future.
            Handler::RpcOutput(f) => f.call(ctx, input),
        }
    }

    /// Call the handler, returning an [`RpcOutput`].
    ///
    /// Typed and bare-bytes handlers produce `RpcOutput { data, http: None }`
    /// (default 200, no extra headers); `route_raw` handlers may set
    /// `http` to carry an explicit status code and/or response headers.
    pub async fn call(
        &self,
        ctx: &Ctx,
        input: &[u8],
        is_get: bool,
    ) -> Result<crate::output::RpcOutput, RpcErr> {
        match self {
            Handler::Rpc { f } => f.call(ctx, input, is_get).await,
            Handler::Bytes(f) => {
                let bytes = f.call(ctx, input).await?;
                Ok(crate::output::RpcOutput {
                    data: bytes,
                    http: None,
                content_type: None,
                })
            }
            Handler::RpcOutput(f) => f.call(ctx, input).await,
        }
    }
}
