//! fnrpc-codec-json-schema: plain JSON with schema-driven BigInt handling.
//!
//! JSON Schema codec plugin.
//!
//! Wire format: plain JSON (no `{ json, meta }` envelope). BigInt-style
//! integers are carried as JSON strings; both sides know which leaves are
//! BigInts from their own generated schema (codegen emits `__bigintPaths`
//! for the TypeScript client).
//!
//! Compared to [`JsonCodecPlugin`](super::JsonCodecPlugin), this plugin adds
//! schema-driven BigInt conversion so u64/i64/u128/i128 survive round-trips.
//! Compared to [`EnvelopeCodecPlugin`](super::EnvelopeCodecPlugin), the wire
//! carries no metadata — the schema is the single source of truth on both
//! sides.

pub mod contract_gen;
pub mod schema;

pub use contract_gen::JsonSchemaContractGenPlugin;

use std::{borrow::Cow, future::Future, marker::PhantomData, pin::Pin};

use futures::StreamExt;
use http::{HeaderMap, HeaderValue};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use fnrpc::codec::{CodecObj, CodecPlugin, query_input};
use fnrpc::error::RpcErr;
use fnrpc::handler::{HandlerFn, RpcFn, RpcSubscribe, SubscribeFn};
use fnrpc::output::{HttpInfo, RpcOutput};

/// Codec plugin that uses schema-driven BigInt conversion over plain JSON.
pub struct JsonSchemaCodecPlugin;

impl CodecObj for JsonSchemaCodecPlugin {
    fn decode_value(&self, bytes: &[u8], is_get: bool) -> Result<serde_json::Value, fnrpc::error::RpcErr> {
        if is_get {
            let text = std::str::from_utf8(bytes)
                .map_err(|e| fnrpc::error::RpcErr::bad_request(format!("invalid GET input: {e}")))?;
            serde_json::from_str(text)
                .map_err(|e| fnrpc::error::RpcErr::bad_request(format!("deserialize input: {e}")))
        } else {
            serde_json::from_slice(bytes)
                .map_err(|e| fnrpc::error::RpcErr::bad_request(format!("deserialize input: {e}")))
        }
    }
    fn encode_value(&self, value: &serde_json::Value) -> Result<Vec<u8>, fnrpc::error::RpcErr> {
        serde_json::to_vec(value)
            .map_err(|e| fnrpc::error::RpcErr::internal(format!("serialize output: {e}")))
    }
    fn content_type(&self) -> &'static str { "application/json" }
    fn name(&self) -> &'static str { "json-schema" }
    fn clone_box(&self) -> Box<dyn CodecObj> { Box::new(JsonSchemaCodecPlugin) }
}

impl<Ctx: Send + Sync + 'static> CodecPlugin<Ctx> for JsonSchemaCodecPlugin {
    fn bind<H>(&self, handler: H) -> Box<dyn HandlerFn<Ctx>>
    where
        H: RpcFn<Ctx> + 'static,
    {
        Box::new(SchemaJsonHandler(handler, PhantomData))
    }

    fn bind_subscribe<S>(&self, handler: S) -> Box<dyn SubscribeFn<Ctx>>
    where
        S: RpcSubscribe<Ctx> + 'static,
    {
        Box::new(SchemaJsonSubscribeHandler(handler, PhantomData))
    }

    fn name(&self) -> &'static str {
        "json-schema"
    }
}

impl Default for JsonSchemaCodecPlugin {
    fn default() -> Self {
        Self
    }
}

/// Decode input: JSON bytes/query into a typed value via schema-driven
/// BigInt restoration.
fn decode_input<T: specta::Type + DeserializeOwned + 'static>(
    bytes: &[u8],
    is_get: bool,
) -> Result<T, RpcErr> {
    let value: Value = if is_get {
        query_input(bytes)
    } else {
        serde_json::from_slice(bytes).map_err(|e| RpcErr::bad_request(format!("decode: {e}")))?
    };
    serde_json::from_value(fnrpc::codec::schema::decode_bigint_by_schema::<T>(value))
        .map_err(|e| RpcErr::bad_request(format!("decode: {e}")))
}

/// Encode output: schema-driven BigInt encoding into plain JSON bytes.
fn encode_output<T: specta::Type + Serialize + 'static>(value: &T) -> Result<Vec<u8>, RpcErr> {
    let json = fnrpc::codec::schema::bigint_to_string_by_schema(value);
    serde_json::to_vec(&json).map_err(|e| RpcErr::internal(format!("encode: {e}")))
}

fn schema_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers
}

struct SchemaJsonHandler<Ctx, H>(H, PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, H: RpcFn<Ctx> + 'static> HandlerFn<Ctx>
    for SchemaJsonHandler<Ctx, H>
{
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        is_get: bool,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        Box::pin(async move {
            let typed = decode_input::<H::Input>(input, is_get)?;
            let output = H::exec(ctx, typed).await?;
            let data = encode_output(&output)?;
            Ok(RpcOutput {
                data: Cow::Owned(data),
                http: Some(HttpInfo {
                    status: None,
                    headers: Some(schema_headers()),
                }),
            })
        })
    }
}

struct SchemaJsonSubscribeHandler<Ctx, S>(S, PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, S: RpcSubscribe<Ctx> + 'static> SubscribeFn<Ctx>
    for SchemaJsonSubscribeHandler<Ctx, S>
{
    fn call(
        &self,
        ctx: &Ctx,
        input: &[u8],
    ) -> Pin<Box<dyn futures::Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>>
    {
        let typed = match decode_input::<S::Input>(input, false) {
            Ok(v) => v,
            Err(e) => return Box::pin(futures::stream::once(futures::future::ready(Err(e)))),
        };
        let stream = S::exec(ctx, typed);
        Box::pin(stream.map(|item| match item {
            Ok(v) => encode_output(&v).map(Cow::Owned),
            Err(e) => Err(e),
        }))
    }
}
