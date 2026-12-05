//! JSON codec plugin and direct-call helpers.
//!
//! Bare JSON wire format: `bytes <-> T` via serde_json, no envelope.

use std::{any::TypeId, borrow::Cow, future::Future, marker::PhantomData, pin::Pin};

use futures::StreamExt;
use http::{HeaderMap, HeaderValue};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{CodecPlugin, query_input};
use crate::error::RpcErr;
use crate::handler::{HandlerFn, RpcFn, RpcSubscribe, SubscribeFn};
use crate::output::{HttpInfo, RpcOutput};

pub struct JsonCodecPlugin;

impl<Ctx: Send + Sync + 'static> CodecPlugin<Ctx> for JsonCodecPlugin {
    fn bind<H>(&self, handler: H) -> Box<dyn HandlerFn<Ctx>>
    where
        H: RpcFn<Ctx> + 'static,
    {
        Box::new(BareJsonHandler(handler, PhantomData))
    }

    fn bind_subscribe<S>(&self, handler: S) -> Box<dyn SubscribeFn<Ctx>>
    where
        S: RpcSubscribe<Ctx> + 'static,
    {
        Box::new(BareJsonSubscribeHandler(handler, PhantomData))
    }

    fn name(&self) -> &'static str {
        "json"
    }
}

impl Default for JsonCodecPlugin {
    fn default() -> Self {
        Self
    }
}

/// Decode input bytes for a typed handler without an intermediate `Value`.
///
/// GET inputs arrive as `?input=<json>` query strings and must go through
/// `Value` (we need to parse a URL parameter first); POST/WS bodies decode
/// straight into `T::Input`.
pub(crate) fn decode_bare_input<T>(input: &[u8], is_get: bool) -> Result<T, RpcErr>
where
    T: DeserializeOwned + 'static,
{
    if is_unit_type::<T>() {
        // Unit input: no bytes to decode. Safe because T is `()`.
        return Ok(unsafe { std::mem::zeroed() });
    }
    if is_get {
        let value = query_input(input);
        serde_json::from_value(value)
            .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}")))
    } else {
        serde_json::from_slice(input)
            .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}")))
    }
}

/// Encode a bare JSON output with the standard `application/json` header.
pub(crate) fn bare_output<T: Serialize>(value: &T) -> Result<RpcOutput, RpcErr> {
    let data = serde_json::to_vec(value)
        .map(Cow::Owned)
        .map_err(|e| RpcErr::internal(format!("serialize output: {e}")))?;
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    Ok(RpcOutput {
        data,
        http: Some(HttpInfo {
            status: None,
            headers: Some(headers),
        }),
    })
}

/// Object-safe dispatcher produced by [`JsonCodecPlugin`].
struct BareJsonHandler<Ctx, H>(H, PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, H: RpcFn<Ctx> + 'static> HandlerFn<Ctx>
    for BareJsonHandler<Ctx, H>
{
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        is_get: bool,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        Box::pin(async move {
            let typed = decode_bare_input::<H::Input>(input, is_get)?;
            let output = H::exec(ctx, typed).await?;
            bare_output(&output)
        })
    }
}

/// Object-safe subscribe dispatcher produced by [`JsonCodecPlugin`].
struct BareJsonSubscribeHandler<Ctx, S>(S, PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, S: RpcSubscribe<Ctx> + 'static> SubscribeFn<Ctx>
    for BareJsonSubscribeHandler<Ctx, S>
{
    fn call(
        &self,
        ctx: &Ctx,
        input: &[u8],
    ) -> Pin<Box<dyn futures::Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>>
    {
        // WS/Tauri subscribe frames are always body-style, never GET query.
        let typed = match decode_bare_input::<S::Input>(input, false) {
            Ok(typed) => typed,
            Err(err) => {
                return Box::pin(futures::stream::once(futures::future::ready(Err(err))));
            }
        };
        let stream = S::exec(ctx, typed);
        Box::pin(stream.map(|item| match item {
            Ok(value) => match serde_json::to_vec(&value) {
                Ok(bytes) => Ok(Cow::Owned(bytes)),
                Err(e) => Err(RpcErr::internal(format!("serialize output: {e}"))),
            },
            Err(e) => Err(e),
        }))
    }
}

// ── JSON direct-call helper ────────────────────────────────

/// JSON direct-call helpers for typed handlers (tests and in-process use).
///
/// These methods hardcode JSON + BigInt schema reflection — they are the
/// JSON codec's direct-call surface, NOT the generic dispatch path. Router
/// dispatch goes through [`CodecPlugin`](crate::codec::CodecPlugin), which
/// may use another wire format (e.g. gRPC protobuf).
///
/// All return `impl Future` — zero boxing, monomorphized at compile time.
pub trait JsonRpcFnExt<Ctx>: RpcFn<Ctx> {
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

impl<Ctx: Send + Sync + 'static, T: RpcFn<Ctx>> JsonRpcFnExt<Ctx> for T {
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
