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
use std::pin::Pin;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::RpcErr;
use crate::handler::{HandlerFn, RpcFn, RpcSubscribe, SubscribeFn};

/// Codec-owned bytes↔T conversion for a specific pair of message types.
///
/// Implemented per codec with that codec's own bounds (serde for JSON,
/// prost::Message for gRPC, ...). `#[rpc]` emits calls to this trait so
/// `RpcFn` itself stays independent of any serialization format.
pub trait CodecOps<TIn, TOut>: Send + Sync + 'static {
    /// Decode the request payload. `is_get` means `?input=<json>` query form.
    fn decode_input(bytes: &[u8], is_get: bool) -> Result<TIn, RpcErr>;
    /// Encode the response payload.
    fn encode_output(value: &TOut) -> Result<Vec<u8>, RpcErr>;
}

/// Codec-owned conversion for subscription items.
pub trait CodecStreamOps<TIn, TOut>: Send + Sync + 'static {
    fn decode_input(bytes: &[u8]) -> Result<TIn, RpcErr>;
    fn encode_item(value: &TOut) -> Result<Vec<u8>, RpcErr>;
}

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
/// with prost/bincode/CBOR, call `H::call`, and encode `H::Output` back. The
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

mod json;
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
// ── Codec implementations ─────────────────────────────────
#[cfg(feature = "bigint-schema")]
pub mod schema;

pub use self::json::{JsonCodecPlugin, is_unit_type};
#[cfg(feature = "bigint-schema")]
pub use self::schema::*;

/// Parse the `input` query parameter as JSON.

pub fn query_input(input: &[u8]) -> Value {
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

/// URL percent-decode a query string component.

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
