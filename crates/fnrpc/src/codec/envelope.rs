//! Envelope codec plugin: historical `{ json, meta }` wire format.
//!
//! Adds schema-driven BigInt encode/decode on top of JSON. Opt-in.

use std::{borrow::Cow, future::Future, marker::PhantomData, pin::Pin};

use http::{HeaderMap, HeaderValue};
use serde_json::Value;

use super::{CodecPlugin, query_input};
use crate::error::RpcErr;
use crate::handler::{HandlerFn, RpcFn, RpcSubscribe, SubscribeFn};
use crate::output::{HttpInfo, RpcOutput};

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
            let data = crate::direct::RpcFnDirect::call_value(&self.0, ctx, value).await?;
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
        crate::direct::RpcSubscribeDirect::call_bytes(&self.0, ctx, input)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{JsonCodec, RpcCodec};
    use serde::Serialize;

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
