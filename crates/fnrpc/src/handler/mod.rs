//! Handler traits for RPC functions.
//!
//! - [`RpcFn`] for typed query & mutate procedures.
//! - [`RpcFnExt`] provides default [`call_bytes`](RpcFnExt::call_bytes),
//!   [`call`](RpcFnExt::call), and [`call_value`](RpcFnExt::call_value) impls.
//! - [`RawRpcFn`] for raw byte-buffer handlers.
//! - [`RpcSubscribe`] / [`SubscribeExt`] for subscriptions.

use std::any::TypeId;
use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;

use futures::StreamExt;
use futures::stream::Stream;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use specta::Type;
pub mod bytes_handler;
pub mod rpc_output;
use crate::{error::RpcErr, handler::bytes_handler::BytesHandlerFn, output::RpcOutput};
pub use rpc_output::{RpcOutputFn, RpcOutputHandlerFn};

/// TypeScript type reference info for a single type (input or output).
///
/// Produced by [`type_ts`](crate::gen_ts_client::type_ts) and used during codegen to determine the
/// TypeScript type name for a given Rust type.
#[derive(Debug, Clone)]
pub struct TsTypeInfo {
    /// TypeScript type reference name (e.g. `"HealthCheckOutput"`) or inline expression.
    pub ts_ref: String,
}

// ── RpcFn (typed, serde-based) ────────────────────────────

/// Typed RPC function trait using serde serialization.
///
/// # Defaults
///
/// - [`KIND`](Self::KIND) = `"query"`
/// - [`METHOD`](Self::METHOD) = `"GET"`
///
/// Override these constants to register as a mutate (POST) procedure.
pub trait RpcFn<Ctx>: Send + Sync {
    type Input: DeserializeOwned + Type + 'static;
    type Output: Serialize + Type + 'static;
    const KEY: &'static str;
    /// HTTP method: "GET" (default, input from query string) or "POST" (input from body).
    const METHOD: &'static str = "GET";
    const KIND: &'static str = "query";

    fn exec(
        ctx: &Ctx,
        input: Self::Input,
    ) -> Pin<Box<dyn Future<Output = Result<Self::Output, RpcErr>> + Send + '_>>;
}

// ── RpcFnExt ──────────────────────────────────────────────

/// Extension trait providing default [`call_bytes`](Self::call_bytes),
/// [`call`](Self::call), and [`call_value`](Self::call_value) implementations.
///
/// These methods handle serialization/deserialization and are the primary
/// dispatch interface used by transport layers (fnrpc-web, fnrpc-axum, etc.).
///
/// All return `impl Future` — zero boxing, monomorphized at compile time.
pub trait RpcFnExt<Ctx>: RpcFn<Ctx> {
    /// Primary dispatch: raw bytes in, raw bytes out.
    fn call_bytes<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
    ) -> impl Future<Output = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'a;

    /// Dispatch a call, returning a JSON value.
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: Value,
    ) -> impl Future<Output = Result<Value, RpcErr>> + Send + 'a;

    /// Dispatch from a JSON [`Value`], returning serialized bytes.
    fn call_value<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: Value,
    ) -> impl Future<Output = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'a;
}

impl<Ctx: Send + Sync + 'static, T: RpcFn<Ctx>> RpcFnExt<Ctx> for T {
    fn call_bytes<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
    ) -> impl Future<Output = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'a {
        async move {
            let input = if is_unit_type::<T::Input>() {
                unsafe { std::mem::zeroed() }
            } else {
                let value = serde_json::from_slice(input)
                    .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}")))?;
                let value = crate::serializer::decode_bigint_by_schema::<T::Input>(value);
                serde_json::from_value(value)
                    .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}")))?
            };
            let output = T::exec(ctx, input).await?;
            let value = crate::serializer::encode_bigint_by_schema::<T::Output>(&output);
            Ok(serde_json::to_vec(&value)
                .map(Cow::Owned)
                .map_err(|e| RpcErr::internal(format!("serialize output: {e}")))?)
        }
    }

    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: Value,
    ) -> impl Future<Output = Result<Value, RpcErr>> + Send + 'a {
        async move {
            let input = if is_unit_type::<T::Input>() {
                unsafe { std::mem::zeroed() }
            } else {
                let input = crate::serializer::decode_bigint_by_schema::<T::Input>(input);
                serde_json::from_value(input)
                    .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}")))?
            };
            let output = T::exec(ctx, input).await?;
            Ok(crate::serializer::encode_bigint_by_schema::<T::Output>(
                &output,
            ))
        }
    }

    fn call_value<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: Value,
    ) -> impl Future<Output = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'a {
        async move {
            let input = if is_unit_type::<T::Input>() {
                unsafe { std::mem::zeroed() }
            } else {
                let input = crate::serializer::decode_bigint_by_schema::<T::Input>(input);
                serde_json::from_value(input)
                    .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}")))?
            };
            let output = T::exec(ctx, input).await?;
            let value = crate::serializer::encode_bigint_by_schema::<T::Output>(&output);
            Ok(serde_json::to_vec(&value)
                .map(Cow::Owned)
                .map_err(|e| RpcErr::internal(format!("serialize output: {e}")))?)
        }
    }
}

// ── Helper: detect unit input type ──────────────────────────

#[inline(always)]
pub fn is_unit_type<T: 'static>() -> bool {
    TypeId::of::<T>() == TypeId::of::<()>()
}

// ── RawRpcFn (zero-serialization byte handlers) ───────────

/// A raw RPC function that operates directly on byte buffers.
///
/// Unlike [`RpcFn`], this trait bypasses serde serialization entirely.
/// Raw handlers are not included in codegen.
pub trait RawRpcFn<Ctx>: Send + Sync {
    const KEY: &'static str;
    fn exec<'a>(
        ctx: &'a Ctx,
        input: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'a>>;
}

// ── Subscription traits ────────────────────────────────────

/// Typed RPC subscribe trait.
pub trait RpcSubscribe<Ctx>: Send + Sync {
    type Input: DeserializeOwned + Type + 'static;
    type Output: Serialize + Type + 'static;
    const KEY: &'static str;
    const METHOD: &'static str = "GET";

    fn exec(
        ctx: &Ctx,
        input: Self::Input,
    ) -> Pin<Box<dyn Stream<Item = Result<Self::Output, RpcErr>> + Send + 'static>>;
}

/// Extension trait providing [`call`](SubscribeExt::call) and
/// [`call_bytes`](SubscribeExt::call_bytes) for subscribe handlers.
pub trait SubscribeExt<Ctx>: RpcSubscribe<Ctx> {
    fn call(
        &self,
        ctx: &Ctx,
        input: Value,
    ) -> Pin<Box<dyn Stream<Item = Result<Value, RpcErr>> + Send + 'static>>;

    fn call_bytes(
        &self,
        ctx: &Ctx,
        input: &[u8],
    ) -> Pin<Box<dyn Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>>;
}

impl<Ctx: Send + Sync + 'static, F: RpcSubscribe<Ctx>> SubscribeExt<Ctx> for F {
    fn call(
        &self,
        ctx: &Ctx,
        input: Value,
    ) -> Pin<Box<dyn Stream<Item = Result<Value, RpcErr>> + Send + 'static>> {
        let input = match serde_json::from_value(crate::serializer::decode_bigint_by_schema::<
            F::Input,
        >(input))
        {
            Ok(v) => v,
            Err(e) => {
                return Box::pin(futures::stream::once(futures::future::ready(Err(
                    RpcErr::bad_request(format!("deserialize input: {e}")),
                ))));
            }
        };
        let stream = F::exec(ctx, input);
        Box::pin(stream.map(|item| match item {
            Ok(v) => Ok(crate::serializer::encode_bigint_by_schema::<F::Output>(&v)),
            Err(e) => Err(e),
        }))
    }

    fn call_bytes(
        &self,
        ctx: &Ctx,
        input: &[u8],
    ) -> Pin<Box<dyn Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>> {
        let value = match serde_json::from_slice(input) {
            Ok(v) => v,
            Err(e) => {
                return Box::pin(futures::stream::once(futures::future::ready(Err(
                    RpcErr::bad_request(format!("deserialize input: {e}")),
                ))));
            }
        };
        let input = match serde_json::from_value(crate::serializer::decode_bigint_by_schema::<
            F::Input,
        >(value))
        {
            Ok(v) => v,
            Err(e) => {
                return Box::pin(futures::stream::once(futures::future::ready(Err(
                    RpcErr::bad_request(format!("deserialize input: {e}")),
                ))));
            }
        };
        let stream = F::exec(ctx, input);
        Box::pin(stream.map(|item| match item {
            Ok(v) => {
                let value = crate::serializer::encode_bigint_by_schema::<F::Output>(&v);
                serde_json::to_vec(&value)
                    .map(Cow::Owned)
                    .map_err(|e| RpcErr::internal(format!("serialize output: {e}")))
            }
            Err(e) => Err(e),
        }))
    }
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
/// subscription (decode input → `RpcSubscribe::exec` → encode each item).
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
                })
            }
            Handler::RpcOutput(f) => f.call(ctx, input).await,
        }
    }
}
