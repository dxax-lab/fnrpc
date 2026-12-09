//! Object-safe codec abstraction for inventory-based registration.
//!
//! `CodecPlugin::bind<H>` is generic over the handler type, so it cannot be
//! called through a trait object. This module defines an erased counterpart:
//! `CodecObj` converts bytes to/from [`serde_json::Value`] through object-safe
//! methods, and a macro-generated `TypedAdapter` performs the typed
//! `Value → H::Input` / `H::Output → Value` conversion.
//!
//! The default JSON router keeps using the generic `CodecPlugin::bind<H>`
//! fast path (no `Value` intermediate). The erased path is only taken when a
//! custom codec is combined with inventory auto-registration — a new
//! capability, not a change to the existing hot path.

use std::borrow::Cow;
use std::pin::Pin;
use futures::StreamExt;

use serde_json::Value;

use crate::error::RpcErr;
use crate::handler::{HandlerFn, RpcFn, RpcSubscribe, SubscribeFn};
use crate::output::{HttpInfo, RpcOutput};

/// Object-safe codec interface used by the inventory registration path.
///
/// Implementors translate between raw wire bytes and a neutral
/// [`serde_json::Value`]. Typed adapters then use serde to convert the Value
/// into the handler's concrete `Input`/`Output` types.
pub trait CodecObj: Send + Sync + 'static {
    /// Decode wire bytes into a neutral JSON value.
    fn decode_value(&self, bytes: &[u8], is_get: bool) -> Result<Value, RpcErr>;

    /// Encode a neutral JSON value into wire bytes.
    fn encode_value(&self, value: &Value) -> Result<Vec<u8>, RpcErr>;

    /// Content-Type for responses produced through this codec.
    fn content_type(&self) -> &'static str;

    /// Protocol name exposed to contract generators.
    fn name(&self) -> &'static str;

    /// Clone into a box (object-safe replacement for `Clone`).
    fn clone_box(&self) -> Box<dyn CodecObj>;
}

/// Object-safe typed adapter produced by `#[rpc]` macro expansion.
///
/// The adapter owns the concrete `H` (token) type; `call` performs
/// `bytes → Value → H::Input → H::Output → Value → bytes`.
pub trait TypedAdapter: Send + Sync + 'static {
    fn key(&self) -> &'static str;
    fn method(&self) -> &'static str;

    fn call<'a>(
        &'a self,
        ctx: &'a (dyn std::any::Any + Send + Sync),
        input: &'a [u8],
        is_get: bool,
        codec: &'a dyn CodecObj,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>>;
}

/// Object-safe sink used by inventory registration when the builder's codec
/// is not the default JSON codec. Implemented by `RpcRouterBuilder<Ctx, C>`.
pub trait RegistrationSink {
    fn register_adapter(
        &mut self,
        key: &'static str,
        method: &'static str,
        input_rust: &'static str,
        output_rust: &'static str,
        error_rust: &'static str,
        ctx_type: std::any::TypeId,
        adapter: Box<dyn TypedAdapter>,
    );

    fn register_subscribe_adapter(
        &mut self,
        key: &'static str,
        input_rust: &'static str,
        output_rust: &'static str,
        ctx_type: std::any::TypeId,
        adapter: Box<dyn TypedSubscribeAdapter>,
    );
}

/// Object-safe subscription adapter produced by `#[rpc]` macro expansion.
pub trait TypedSubscribeAdapter: Send + Sync + 'static {
    fn key(&self) -> &'static str;

    fn call(
        &self,
        ctx: &(dyn std::any::Any + Send + Sync),
        input: &[u8],
        codec: &dyn CodecObj,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>>;
}

/// Generic `TypedSubscribeAdapter` for any `S: RpcSubscribe<Ctx>`.
pub struct JsonSubscribeAdapter<Ctx, S>(pub S, pub std::marker::PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, S: RpcSubscribe<Ctx> + 'static> TypedSubscribeAdapter
    for JsonSubscribeAdapter<Ctx, S>
{
    fn key(&self) -> &'static str {
        S::KEY
    }

    fn call(
        &self,
        ctx: &(dyn std::any::Any + Send + Sync),
        input: &[u8],
        codec: &dyn CodecObj,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>> {
        let typed: S::Input = match codec.decode_value(input, false)
            .and_then(|v| serde_json::from_value(v)
                .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}"))))
        {
            Ok(v) => v,
            Err(e) => return Box::pin(futures::stream::once(futures::future::ready(Err(e)))),
        };
        let Some(ctx) = ctx.downcast_ref::<Ctx>() else {
            return Box::pin(futures::stream::once(futures::future::ready(Err(
                RpcErr::internal("inventory registration Ctx mismatch"),
            ))));
        };
        let stream = S::exec(ctx, typed);
        let codec = codec.clone_box();
        Box::pin(stream.map(move |item| {
            let value = serde_json::to_value(item?)
                .map_err(|e| RpcErr::internal(format!("serialize output: {e}")))?;
            let bytes = codec.encode_value(&value)?;
            Ok(Cow::Owned(bytes))
        }))
    }
}

/// A `SubscribeFn` that delegates to an erased subscribe adapter.
pub(crate) struct ErasedSubscribeCodecHandler<Ctx: Send + Sync + 'static> {
    adapter: Box<dyn TypedSubscribeAdapter>,
    codec: Box<dyn CodecObj>,
    _marker: std::marker::PhantomData<Ctx>,
}

impl<Ctx: Send + Sync + 'static> ErasedSubscribeCodecHandler<Ctx> {
    pub fn new(adapter: Box<dyn TypedSubscribeAdapter>, codec: Box<dyn CodecObj>) -> Self {
        Self { adapter, codec, _marker: std::marker::PhantomData }
    }
}

impl<Ctx: Send + Sync + 'static> SubscribeFn<Ctx> for ErasedSubscribeCodecHandler<Ctx> {
    fn call(
        &self,
        ctx: &Ctx,
        input: &[u8],
    ) -> Pin<Box<dyn futures::Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>> {
        let erased_ctx: &(dyn std::any::Any + Send + Sync) = ctx;
        self.adapter.call(erased_ctx, input, self.codec.as_ref())
    }
}

/// A `HandlerFn` that delegates to a typed adapter through a codec.
pub(crate) struct ErasedCodecHandler<Ctx: Send + Sync + 'static> {
    adapter: Box<dyn TypedAdapter>,
    codec: Box<dyn CodecObj>,
    ctx_type: std::any::TypeId,
    _marker: std::marker::PhantomData<Ctx>,
}

impl<Ctx: Send + Sync + 'static> ErasedCodecHandler<Ctx> {
    pub fn new(adapter: Box<dyn TypedAdapter>, codec: Box<dyn CodecObj>, ctx_type: std::any::TypeId) -> Self {
        Self { adapter, codec, ctx_type, _marker: std::marker::PhantomData }
    }
}

impl<Ctx: Send + Sync + 'static> HandlerFn<Ctx> for ErasedCodecHandler<Ctx> {
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        is_get: bool,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        let erased_ctx: &(dyn std::any::Any + Send + Sync) = ctx;
        self.adapter.call(erased_ctx, input, is_get, self.codec.as_ref())
    }
}

/// Generic `TypedAdapter` for any `H: RpcFn<Ctx>` + the neutral Value codec.
/// Macro expansion will construct this with a concrete `H`.
pub struct JsonAdapter<Ctx, H>(pub H, pub std::marker::PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, H: RpcFn<Ctx> + 'static> TypedAdapter for JsonAdapter<Ctx, H> {
    fn key(&self) -> &'static str {
        H::KEY
    }
    fn method(&self) -> &'static str {
        H::METHOD
    }

    fn call<'a>(
        &'a self,
        ctx: &'a (dyn std::any::Any + Send + Sync),
        input: &'a [u8],
        is_get: bool,
        codec: &'a dyn CodecObj,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        Box::pin(async move {
            let value = codec.decode_value(input, is_get)?;
            let typed: H::Input = serde_json::from_value(value)
                .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}")))?;
            let ctx = ctx.downcast_ref::<Ctx>()
                .ok_or_else(|| RpcErr::internal("inventory registration Ctx mismatch"))?;
            let output = H::exec(ctx, typed).await?;
            let value = serde_json::to_value(&output)
                .map_err(|e| RpcErr::internal(format!("serialize output: {e}")))?;
            let data = codec.encode_value(&value)?;
            Ok(RpcOutput {
                data: Cow::Owned(data),
                http: Some(HttpInfo {
                    status: None,
                    headers: Some({
                        let mut h = http::HeaderMap::new();
                        h.insert(
                            http::header::CONTENT_TYPE,
                            http::HeaderValue::from_static(codec.content_type()),
                        );
                        h
                    }),
                }),
            })
        })
    }
}
