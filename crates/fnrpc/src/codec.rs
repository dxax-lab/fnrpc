//! Pluggable serialization codecs for RPC protocols.
//!
//! The [`RpcCodec`] trait abstracts how handler Input/Output types are
//! serialized to/from raw bytes. Built-in implementations:
//!
//! - [`JsonCodec`] — JSON via serde_json (default)
//!
//! Custom codecs (protobuf, msgpack, cbor) can be added by implementing
//! [`RpcCodec`] for your own types.

use std::borrow::Cow;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;

use http::{HeaderMap, HeaderValue};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::RpcErr;
use crate::handler::{HandlerFn, RpcFn, RpcFnExt, RpcSubscribe, SubscribeExt, SubscribeFn};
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

/// Default codec plugin: JSON requests, `{ json, meta }` BigInt-envelope
/// responses, `application/json` content type. This is fnrpc's historical
/// wire format, now just one interchangeable plugin.
pub struct JsonCodecPlugin;

impl<Ctx: Send + Sync + 'static> CodecPlugin<Ctx> for JsonCodecPlugin {
    fn bind<H>(&self, handler: H) -> Box<dyn HandlerFn<Ctx>>
    where
        H: RpcFn<Ctx> + 'static,
    {
        Box::new(JsonHandler(handler, PhantomData))
    }

    fn bind_subscribe<S>(&self, handler: S) -> Box<dyn SubscribeFn<Ctx>>
    where
        S: RpcSubscribe<Ctx> + 'static,
    {
        Box::new(JsonSubscribeHandler(handler, PhantomData))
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

/// The object-safe dispatcher produced by [`JsonCodecPlugin`].
struct JsonHandler<Ctx, H>(H, PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, H: RpcFn<Ctx> + 'static> HandlerFn<Ctx> for JsonHandler<Ctx, H> {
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
        })
    }
}

/// The object-safe subscribe dispatcher produced by [`JsonCodecPlugin`].
///
/// Mirrors the old `SubscribeExt::call_bytes`: input is JSON with BigInt
/// envelope decoding, each output item is JSON + BigInt envelope encoded.
struct JsonSubscribeHandler<Ctx, S>(S, PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, S: RpcSubscribe<Ctx> + 'static> SubscribeFn<Ctx>
    for JsonSubscribeHandler<Ctx, S>
{
    fn call(
        &self,
        ctx: &Ctx,
        input: &[u8],
    ) -> Pin<Box<dyn futures::Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>>
    {
        self.0.call_bytes(ctx, input)
    }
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
