//! Pluggable serialization codecs for RPC protocols.
//!
//! The [`RpcCodec`] trait abstracts how handler Input/Output types are
//! serialized to/from raw bytes. Built-in implementations:
//!
//! - [`JsonCodec`] — JSON via serde_json (default)
//!
//! Custom codecs (protobuf, msgpack, cbor) can be added by implementing
//! [`RpcCodec`] for your own types.

use std::any::TypeId;
use std::borrow::Cow;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;

use futures::StreamExt;
use http::{HeaderMap, HeaderValue};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::RpcErr;
use crate::handler::{HandlerFn, RpcFn, RpcSubscribe, SubscribeExt, SubscribeFn};
use crate::output::{HttpInfo, RpcOutput};

/// A serialization codec for RPC protocols.
///
/// Implementations define how handler Input/Output types are
/// serialized and deserialized to/from raw bytes.
pub trait RpcCodec: Send + Sync + 'static {
    /// Encode a serializable value to bytes.
    fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, RpcErr>;

    /// Decode a value from bytes.
    fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, RpcErr>;

    /// Content-Type header value for this codec.
    fn content_type() -> &'static str;
}

// ── Built-in: JSON codec ──────────────────────────────────

/// JSON codec using serde_json (default).
pub struct JsonCodec;

impl RpcCodec for JsonCodec {
    fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, RpcErr> {
        serde_json::to_vec(value).map_err(|e| RpcErr::internal(format!("serialize: {e}")))
    }

    fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, RpcErr> {
        serde_json::from_slice(bytes).map_err(|e| RpcErr::bad_request(format!("deserialize: {e}")))
    }

    fn content_type() -> &'static str {
        "application/json"
    }
}

// ── Built-in: Identity codec (passthrough) ─────────────────

/// Identity codec — passes bytes through unchanged.
///
/// Used by [`RawRpcFn`](crate::handler::RawRpcFn) handlers that operate
/// directly on byte buffers. Not intended for general use with `RpcFn`.
pub struct NoCodec;

impl RpcCodec for NoCodec {
    fn encode<T: Serialize>(_value: &T) -> Result<Vec<u8>, RpcErr> {
        panic!("NoCodec::encode requires RawRpcFn dispatch — use call_value instead");
    }

    fn decode<T: DeserializeOwned>(_bytes: &[u8]) -> Result<T, RpcErr> {
        panic!("NoCodec::decode requires RawRpcFn dispatch — use call_value instead");
    }

    fn content_type() -> &'static str {
        "application/octet-stream"
    }
}

// ── Codec plugin ──────────────────────────────────────────

/// A **build-time plugin** that owns the wire protocol of typed procedures.
///
/// `bind` is generic over the handler `H` and is called once per procedure in
/// `RpcRouterBuilder::route_fn`, while `H`'s concrete `Input`/`Output` types are
/// still known. The returned [`HandlerFn`] is object-safe and is what gets
/// stored in the router, so request-time dispatch is unchanged — no boxing,
/// no vtable beyond what was already there.
///
/// This is the hook for custom protocols: implement `bind` to decode `input`
/// with prost/bincode/CBOR, call `H::exec`, and encode `H::Output` back. The
/// default [`JsonCodecPlugin`] reproduces fnrpc's JSON + BigInt-envelope wire
/// format.
///
/// Unlike a middleware, a codec plugin cannot observe or transform calls — it
/// defines what a call *is* on the wire.
pub trait CodecPlugin<Ctx: Send + Sync + 'static>: Send + Sync + 'static {
    /// Bind a typed handler into a concrete wire-protocol dispatcher.
    fn bind<H>(&self, handler: H) -> Box<dyn HandlerFn<Ctx>>
    where
        H: RpcFn<Ctx> + 'static;

    /// Bind a typed subscription into a wire-protocol stream dispatcher.
    ///
    /// The default implementation returns a stream with a single
    /// `NOT_IMPLEMENTED` error, so codecs that only care about unary calls
    /// keep compiling. Codecs that want to cover streaming too should
    /// override this. This is a single method on the *same* plugin — there is
    /// no separate `SubscribeCodecPlugin`, so a custom protocol is written
    /// once and covers all procedure kinds.
    fn bind_subscribe<S>(&self, handler: S) -> Box<dyn SubscribeFn<Ctx>>
    where
        S: RpcSubscribe<Ctx> + 'static,
    {
        struct Unsupported;
        impl<Ctx: Send + Sync + 'static> SubscribeFn<Ctx> for Unsupported {
            fn call(
                &self,
                _ctx: &Ctx,
                _input: &[u8],
            ) -> Pin<
                Box<
                    dyn futures::Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static,
                >,
            > {
                Box::pin(futures::stream::once(futures::future::ready(Err(
                    RpcErr::internal("codec does not support subscriptions"),
                ))))
            }
        }
        let _ = handler;
        Box::new(Unsupported)
    }

    /// Human-readable protocol name, exposed in generated clients.
    fn name(&self) -> &'static str {
        "json"
    }
}

/// Default codec plugin: **bare JSON**, no envelope, no schema reflection.
///
/// The wire is just the serde value: `echo("hi")` sends `"hi"` and receives
/// `"hi"`. Input goes `bytes → T::Input` directly via `serde_json::from_slice`
/// — no intermediate `Value`, no BigInt path lookup. This is the fastest
/// path and matches how orpc-rs, id_effect_rpc and `rpc` treat codecs:
/// a codec only turns bytes into typed values and back.
///
/// BigInt / special-type support is **not** part of this codec. If you need
/// the `{ json, meta }` envelope (e.g. to interop with the TypeScript client
/// automatically), register [`EnvelopeCodecPlugin`] instead. Server and
/// client codecs are paired: the TS side must use a matching transport.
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

// ── Envelope codec (optional) ─────────────────────────────

/// Codec plugin that reproduces fnrpc's historical `{ json, meta }` wire
/// format with schema-driven BigInt encode/decode.
///
/// Server and client must be paired: use this with the TS client's
/// envelope-aware transport. It pays the cost of an intermediate `Value`
/// and schema reflection on every call — that complexity is opt-in.
pub struct EnvelopeCodecPlugin;

impl<Ctx: Send + Sync + 'static> CodecPlugin<Ctx> for EnvelopeCodecPlugin {
    fn bind<H>(&self, handler: H) -> Box<dyn HandlerFn<Ctx>>
    where
        H: RpcFn<Ctx> + 'static,
    {
        Box::new(EnvelopeHandler(handler, PhantomData))
    }

    fn bind_subscribe<S>(&self, handler: S) -> Box<dyn SubscribeFn<Ctx>>
    where
        S: RpcSubscribe<Ctx> + 'static,
    {
        Box::new(EnvelopeSubscribeHandler(handler, PhantomData))
    }

    fn name(&self) -> &'static str {
        "json-envelope"
    }
}

impl Default for EnvelopeCodecPlugin {
    fn default() -> Self {
        Self
    }
}

/// Object-safe dispatcher for [`EnvelopeCodecPlugin`].
struct EnvelopeHandler<Ctx, H>(H, PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, H: RpcFn<Ctx> + 'static> HandlerFn<Ctx>
    for EnvelopeHandler<Ctx, H>
{
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        is_get: bool,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        Box::pin(async move {
            let value: Value = if is_get {
                query_input(input)
            } else {
                serde_json::from_slice(input).unwrap_or(Value::Null)
            };
            let data = self.0.call_value(ctx, value).await?;
            Ok(RpcOutput {
                data,
                http: Some(HttpInfo {
                    status: None,
                    headers: Some(envelope_headers()),
                }),
            })
        })
    }
}

/// Object-safe subscribe dispatcher for [`EnvelopeCodecPlugin`].
struct EnvelopeSubscribeHandler<Ctx, S>(S, PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, S: RpcSubscribe<Ctx> + 'static> SubscribeFn<Ctx>
    for EnvelopeSubscribeHandler<Ctx, S>
{
    fn call(
        &self,
        ctx: &Ctx,
        input: &[u8],
    ) -> Pin<Box<dyn futures::Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>>
    {
        use crate::handler::SubscribeExt;
        self.0.call_bytes(ctx, input)
    }
}

fn envelope_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers
}

/// Decode `?input=<url-encoded-json>` for GET procedures.
fn query_input(input: &[u8]) -> Value {
    let query = std::str::from_utf8(input).unwrap_or("");
    query
        .split('&')
        .find_map(|pair| {
            let mut parts = pair.splitn(2, '=');
            if parts.next()? != "input" {
                return None;
            }
            serde_json::from_str(&percent_decode(parts.next()?)).ok()
        })
        .unwrap_or(Value::Null)
}

fn percent_decode(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let mut iter = s.bytes();
    while let Some(b) = iter.next() {
        match b {
            b'+' => bytes.push(b' '),
            b'%' => {
                let hi = iter.next().and_then(hex_val);
                let lo = iter.next().and_then(hex_val);
                match (hi, lo) {
                    (Some(hi), Some(lo)) => bytes.push(hi << 4 | lo),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_json_codec_roundtrip() {
        let val = "hello".to_string();
        let bytes = JsonCodec::encode(&val).unwrap();
        let decoded: String = JsonCodec::decode(&bytes).unwrap();
        assert_eq!(decoded, val);
    }

    #[test]
    fn test_json_codec_struct() {
        use serde::Deserialize;

        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Foo {
            x: i32,
            y: String,
        }

        let val = Foo {
            x: 42,
            y: "hi".into(),
        };
        let bytes = JsonCodec::encode(&val).unwrap();
        let decoded: Foo = JsonCodec::decode(&bytes).unwrap();
        assert_eq!(decoded, val);
    }

    #[test]
    fn test_json_codec_content_type() {
        assert_eq!(JsonCodec::content_type(), "application/json");
    }

    #[test]
    fn test_json_codec_decode_error() {
        let err = JsonCodec::decode::<i32>(b"not-json").unwrap_err();
        assert_eq!(err.code, "BAD_REQUEST");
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
