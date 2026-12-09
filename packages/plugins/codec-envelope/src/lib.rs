//! fnrpc-codec-envelope: historical `{ json, meta }` wire format.
//!
//! Envelope codec plugin: historical `{ json, meta }` wire format.
//!
//! Adds schema-driven BigInt encode/decode on top of JSON. Opt-in.

use std::{borrow::Cow, future::Future, marker::PhantomData, pin::Pin};

use futures::StreamExt;
use http::{HeaderMap, HeaderValue};
use serde_json::Value;

use fnrpc::codec::{CodecPlugin, query_input};
use fnrpc::error::RpcErr;
use fnrpc::handler::{HandlerFn, RpcFn, RpcSubscribe, SubscribeFn};
use fnrpc::output::{HttpInfo, RpcOutput};

// ── Envelope codec (optional) ─────────────────────────────

/// Codec plugin that reproduces fnrpc's historical `{ json, meta }` wire
/// format with schema-driven BigInt encode/decode.
///
/// Server and client must be paired: use this with the TS client's
/// envelope-aware transport. It pays the cost of an intermediate `Value`
/// and schema reflection on every call — that complexity is opt-in.
pub struct EnvelopeCodecPlugin;

impl<TIn, TOut> fnrpc::codec::CodecOps<TIn, TOut> for EnvelopeCodecPlugin
where
    TIn: serde::de::DeserializeOwned + specta::Type + 'static,
    TOut: serde::Serialize + specta::Type + 'static,
{
    fn decode_input(bytes: &[u8], is_get: bool) -> Result<TIn, RpcErr> {
        let value: Value = if is_get {
            query_input(bytes)
        } else {
            serde_json::from_slice(bytes)
                .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}")))?
        };
        let value = fnrpc::serializer::decode_bigint_by_schema::<TIn>(value);
        serde_json::from_value(value)
            .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}")))
    }
    fn encode_output(value: &TOut) -> Result<Vec<u8>, RpcErr> {
        let envelope = fnrpc::serializer::encode_bigint_by_schema::<TOut>(value);
        serde_json::to_vec(&envelope)
            .map_err(|e| RpcErr::internal(format!("serialize output: {e}")))
    }
}

impl<TIn, TOut> fnrpc::codec::CodecStreamOps<TIn, TOut> for EnvelopeCodecPlugin
where
    TIn: serde::de::DeserializeOwned + specta::Type + 'static,
    TOut: serde::Serialize + specta::Type + 'static,
{
    fn decode_input(bytes: &[u8]) -> Result<TIn, RpcErr> {
        <Self as fnrpc::codec::CodecOps<TIn, TOut>>::decode_input(bytes, false)
    }
    fn encode_item(value: &TOut) -> Result<Vec<u8>, RpcErr> {
        <Self as fnrpc::codec::CodecOps<TIn, TOut>>::encode_output(value)
    }
}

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
            let typed = H::decode_input(input, is_get)?;
            let output = H::call(ctx, typed).await?;
            let data = H::encode_output(&output)?;
            Ok(RpcOutput {
                data: Cow::Owned(data),
                http: Some(HttpInfo { status: None, headers: Some(envelope_headers()) }),
                content_type: None,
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
        let typed = match S::decode_input(input) {
            Ok(v) => v,
            Err(e) => return Box::pin(futures::stream::once(futures::future::ready(Err(e)))),
        };
        let stream = S::call(ctx, typed);
        Box::pin(stream.map(|item| match item {
            Ok(v) => {
                Ok(Cow::Owned(S::encode_item(&v)?))
            }
            Err(e) => Err(e),
        }))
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
