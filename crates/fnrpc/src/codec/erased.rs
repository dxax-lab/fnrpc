//! Object-safe codec abstraction for inventory-based registration.
//!
//! The codec only handles **framing** (wire bytes ↔ serde payload bytes);
//! typed serde conversion lives in the macro-generated adapter. This mirrors
//! xitca's `ServiceObject`: generics are consumed inside the impl, so trait
//! methods stay non-generic. No `serde_json::Value` intermediate is imposed
//! by the abstraction.
//!
//! The default JSON router keeps using the generic `CodecPlugin::bind<H>`
//! fast path. The erased path is only taken when a custom codec is combined
//! with inventory auto-registration.

use std::borrow::Cow;
use std::pin::Pin;

use futures::StreamExt;

use crate::error::RpcErr;
use crate::handler::{HandlerFn, RpcFn, RpcSubscribe, SubscribeFn};
use crate::output::RpcOutput;

/// Object-safe **framing** interface used by inventory registration.
///
/// Implementors only translate between wire bytes and a serde payload:
/// `unframe` extracts the payload, `frame` wraps it back. They never see
/// `H::Input` / `H::Output` — typed serde happens in the adapter.
pub trait FrameCodec: Send + Sync + 'static {
    /// Extract the serde payload from the wire body.
    fn unframe<'a>(&self, wire: &'a [u8]) -> Result<Cow<'a, [u8]>, RpcErr>;

    /// Wrap a serde payload into the wire body.
    fn frame(&self, payload: Vec<u8>) -> Result<Vec<u8>, RpcErr>;

    /// Content-Type for responses produced through this codec.
    fn content_type(&self) -> &'static str;

    /// Protocol name exposed to contract generators.
    fn name(&self) -> &'static str;

    /// Clone into a box (object-safe replacement for `Clone`).
    fn clone_box(&self) -> Box<dyn FrameCodec>;
}

/// Object-safe typed adapter produced by `#[rpc]` macro expansion.
///
/// Owns concrete `H`; performs `wire → payload → H::Input → H::Output → payload → wire`.
pub trait TypedAdapter: Send + Sync + 'static {
    fn key(&self) -> &'static str;
    fn method(&self) -> &'static str;

    fn call<'a>(
        &'a self,
        ctx: &'a (dyn std::any::Any + Send + Sync),
        wire: std::borrow::Cow<'a, [u8]>,
        codec: &'a dyn FrameCodec,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>>;
}

/// Object-safe subscription adapter.
pub trait TypedSubscribeAdapter: Send + Sync + 'static {
    fn key(&self) -> &'static str;

    fn call(
        &self,
        ctx: &(dyn std::any::Any + Send + Sync),
        wire: &[u8],
        codec: &dyn FrameCodec,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>>;
}

/// Object-safe sink for inventory registration (implemented by the builder).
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

/// `HandlerFn` that delegates to a typed adapter through a framing codec.
pub(crate) struct ErasedCodecHandler<Ctx: Send + Sync + 'static> {
    adapter: Box<dyn TypedAdapter>,
    codec: Box<dyn FrameCodec>,
    ctx_type: std::any::TypeId,
    _marker: std::marker::PhantomData<Ctx>,
}

impl<Ctx: Send + Sync + 'static> ErasedCodecHandler<Ctx> {
    pub fn new(adapter: Box<dyn TypedAdapter>, codec: Box<dyn FrameCodec>, ctx_type: std::any::TypeId) -> Self {
        Self { adapter, codec, ctx_type, _marker: std::marker::PhantomData }
    }
}

impl<Ctx: Send + Sync + 'static> HandlerFn<Ctx> for ErasedCodecHandler<Ctx> {
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        wire: &'a [u8],
        is_get: bool,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        // GET inputs arrive as ?input=<json>; unwrap into the framed body shape
        // expected by the codec. Default JSON codec treats the raw string as
        // the payload; framing codecs see the decoded inner JSON.
        let erased_ctx: &(dyn std::any::Any + Send + Sync) = ctx;
        if is_get {
            let owned = crate::codec::query_input(wire);
            let payload = serde_json::to_vec(&owned)
                .unwrap_or_else(|_| wire.to_vec());
            return self.adapter.call(erased_ctx, std::borrow::Cow::Owned(payload), self.codec.as_ref());
        }
        self.adapter.call(erased_ctx, std::borrow::Cow::Borrowed(wire), self.codec.as_ref())
    }
}

/// `SubscribeFn` that delegates to an erased typed subscription adapter.
pub(crate) struct ErasedSubscribeCodecHandler<Ctx: Send + Sync + 'static> {
    adapter: Box<dyn TypedSubscribeAdapter>,
    codec: Box<dyn FrameCodec>,
    _marker: std::marker::PhantomData<Ctx>,
}

impl<Ctx: Send + Sync + 'static> ErasedSubscribeCodecHandler<Ctx> {
    pub fn new(adapter: Box<dyn TypedSubscribeAdapter>, codec: Box<dyn FrameCodec>) -> Self {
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

/// Generic framed adapter for any `H: RpcFn<Ctx>`.
pub struct JsonAdapter<Ctx, H>(pub H, pub std::marker::PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, H: RpcFn<Ctx> + 'static> TypedAdapter for JsonAdapter<Ctx, H> {
    fn key(&self) -> &'static str { H::KEY }
    fn method(&self) -> &'static str { H::METHOD }

    fn call<'a>(
        &'a self,
        ctx: &'a (dyn std::any::Any + Send + Sync),
        wire: std::borrow::Cow<'a, [u8]>,
        codec: &'a dyn FrameCodec,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        Box::pin(async move {
            let payload = codec.unframe(&wire)?;
            let typed: H::Input = serde_json::from_slice(&payload)
                .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}")))?;
            let ctx = ctx.downcast_ref::<Ctx>()
                .ok_or_else(|| RpcErr::internal("inventory registration Ctx mismatch"))?;
            let output = H::exec(ctx, typed).await?;
            let payload = serde_json::to_vec(&output)
                .map_err(|e| RpcErr::internal(format!("serialize output: {e}")))?;
            let wire = codec.frame(payload)?;
            let mut headers = http::HeaderMap::new();
            headers.insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static(codec.content_type()),
            );
            Ok(RpcOutput {
                data: Cow::Owned(wire),
                http: Some(crate::output::HttpInfo { status: None, headers: Some(headers) }),
            })
        })
    }
}

/// Generic framed subscription adapter for any `S: RpcSubscribe<Ctx>`.
pub struct JsonSubscribeAdapter<Ctx, S>(pub S, pub std::marker::PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, S: RpcSubscribe<Ctx> + 'static> TypedSubscribeAdapter
    for JsonSubscribeAdapter<Ctx, S>
{
    fn key(&self) -> &'static str { S::KEY }

    fn call(
        &self,
        ctx: &(dyn std::any::Any + Send + Sync),
        wire: &[u8],
        codec: &dyn FrameCodec,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>> {
        let payload = match codec.unframe(wire)
            .and_then(|p| serde_json::from_slice::<S::Input>(&p)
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
        let stream = S::exec(ctx, payload);
        let codec = codec.clone_box();
        Box::pin(stream.map(move |item| {
            let payload = serde_json::to_vec(&item?)
                .map_err(|e| RpcErr::internal(format!("serialize output: {e}")))?;
            Ok(Cow::Owned(codec.frame(payload)?))
        }))
    }
}
