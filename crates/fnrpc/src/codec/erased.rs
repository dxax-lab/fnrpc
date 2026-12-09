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

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::RpcErr;
use crate::handler::{HandlerFn, RpcFn};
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
}

/// Object-safe typed adapter produced by `#[rpc]` macro expansion.
///
/// The adapter owns the concrete `H` (token) type; `call` performs
/// `bytes → Value → H::Input → H::Output → Value → bytes`.
pub trait TypedAdapter<Ctx: Send + Sync + 'static>: Send + Sync + 'static {
    fn key(&self) -> &'static str;
    fn method(&self) -> &'static str;

    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        is_get: bool,
        codec: &'a dyn CodecObj,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>>;
}

/// A `HandlerFn` that delegates to a typed adapter through a codec.
pub(crate) struct ErasedHandler<Ctx: Send + Sync + 'static> {
    adapter: Box<dyn TypedAdapter<Ctx>>,
    codec: Box<dyn CodecObj>,
}

impl<Ctx: Send + Sync + 'static> ErasedHandler<Ctx> {
    pub fn new(adapter: Box<dyn TypedAdapter<Ctx>>, codec: Box<dyn CodecObj>) -> Self {
        Self { adapter, codec }
    }
}

impl<Ctx: Send + Sync + 'static> HandlerFn<Ctx> for ErasedHandler<Ctx> {
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        is_get: bool,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        self.adapter.call(ctx, input, is_get, self.codec.as_ref())
    }
}

/// Generic `TypedAdapter` for any `H: RpcFn<Ctx>` + the neutral Value codec.
/// Macro expansion will construct this with a concrete `H`.
pub struct JsonAdapter<Ctx, H>(pub H, pub std::marker::PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, H: RpcFn<Ctx> + 'static> TypedAdapter<Ctx> for JsonAdapter<Ctx, H> {
    fn key(&self) -> &'static str {
        H::KEY
    }
    fn method(&self) -> &'static str {
        H::METHOD
    }

    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        is_get: bool,
        codec: &'a dyn CodecObj,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        Box::pin(async move {
            let value = codec.decode_value(input, is_get)?;
            let typed: H::Input = serde_json::from_value(value)
                .map_err(|e| RpcErr::bad_request(format!("deserialize input: {e}")))?;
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
