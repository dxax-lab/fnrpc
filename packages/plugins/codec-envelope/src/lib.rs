//! fnrpc-codec-envelope: historical `{ json, meta }` wire format.
//!
//! Envelope codec plugin: historical `{ json, meta }` wire format.
//!
//! Adds schema-driven BigInt encode/decode on top of JSON. Opt-in.

use std::{borrow::Cow, future::Future, marker::PhantomData, pin::Pin};

use http::{HeaderMap, HeaderValue};
use serde_json::Value;

use fnrpc::codec::{FrameCodec, CodecPlugin, query_input};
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

impl FrameCodec for EnvelopeCodecPlugin {
    fn unframe<'a>(&self, wire: &'a [u8]) -> Result<std::borrow::Cow<'a, [u8]>, fnrpc::error::RpcErr> {
        let v: serde_json::Value = serde_json::from_slice(wire)
            .map_err(|e| fnrpc::error::RpcErr::bad_request(format!("deserialize input: {e}")))?;
        let json = v.get("json")
            .ok_or_else(|| fnrpc::error::RpcErr::bad_request("missing envelope json"))?;
        Ok(std::borrow::Cow::Owned(serde_json::to_vec(json).unwrap_or_default()))
    }
    fn frame(&self, payload: Vec<u8>) -> Result<Vec<u8>, fnrpc::error::RpcErr> {
        let json: serde_json::Value = serde_json::from_slice(&payload)
            .map_err(|e| fnrpc::error::RpcErr::internal(format!("serialize output: {e}")))?;
        serde_json::to_vec(&serde_json::json!({ "json": json }))
            .map_err(|e| fnrpc::error::RpcErr::internal(format!("serialize output: {e}")))
    }
    fn content_type(&self) -> &'static str { "application/json" }
    fn name(&self) -> &'static str { "envelope" }
    fn clone_box(&self) -> Box<dyn FrameCodec> { Box::new(EnvelopeCodecPlugin) }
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
            let value: Value = if is_get {
                query_input(input)
            } else {
                serde_json::from_slice(input).unwrap_or(Value::Null)
            };
            let data = fnrpc::direct::RpcFnDirect::call_value(&self.0, ctx, value).await?;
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
        fnrpc::direct::RpcSubscribeDirect::call_bytes(&self.0, ctx, input)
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
