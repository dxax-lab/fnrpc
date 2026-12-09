//! Direct in-process invocation of typed handlers.
//!
//! These helpers call `RpcFn::exec` / `RpcSubscribe::exec` directly with JSON
//! [`Value`] or bytes, applying schema-driven BigInt restoration so the result
//! matches the TypeScript client's view. They are NOT codec plugins — router
//! dispatch goes through [`CodecPlugin`](crate::codec::CodecPlugin) instead.
//!
//! Use them for tests and in-process calls where there is no wire transport.

use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;

use futures::StreamExt;
use futures::stream::Stream;
use serde_json::Value;

use crate::codec::is_unit_type;
use crate::error::RpcErr;
use crate::handler::{RpcFn, RpcSubscribe};

// ── Direct-call helper ────────────────────────────────

/// JSON direct-call helpers for typed handlers (tests and in-process use).
///
/// These methods hardcode JSON + BigInt schema reflection — they are the
/// JSON codec's direct-call surface, NOT the generic dispatch path. Router
/// dispatch goes through [`CodecPlugin`](crate::codec::CodecPlugin), which
/// may use another wire format (e.g. gRPC protobuf).
///
/// All return `impl Future` — zero boxing, monomorphized at compile time.
pub trait RpcFnDirect<Ctx>: RpcFn<Ctx> {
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

impl<Ctx: Send + Sync + 'static, T: RpcFn<Ctx>> RpcFnDirect<Ctx> for T
where
    T::Input: serde::de::DeserializeOwned + 'static,
    T::Output: serde::Serialize + 'static,
{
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

/// Extension trait providing [`call`](RpcSubscribeDirect::call) and
/// [`call_bytes`](RpcSubscribeDirect::call_bytes) for subscribe handlers.
pub trait RpcSubscribeDirect<Ctx>: RpcSubscribe<Ctx> {
    fn call(
        &self,
        ctx: &Ctx,
        input: Value,
    ) -> Pin<Box<dyn Stream<Item = Result<Value, RpcErr>> + Send + 'static>>;

    fn call_bytes(
        &self,
        ctx: &Ctx,
        input: &[u8],
    ) -> Pin<Box<dyn Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>>;
}

impl<Ctx: Send + Sync + 'static, F: RpcSubscribe<Ctx>> RpcSubscribeDirect<Ctx> for F
where
    F::Input: serde::de::DeserializeOwned + 'static,
    F::Output: serde::Serialize + 'static,
{
    fn call(
        &self,
        ctx: &Ctx,
        input: Value,
    ) -> Pin<Box<dyn Stream<Item = Result<Value, RpcErr>> + Send + 'static>> {
        let input = match serde_json::from_value(crate::serializer::decode_bigint_by_schema::<
            F::Input,
        >(input))
        {
            Ok(v) => v,
            Err(e) => {
                return Box::pin(futures::stream::once(futures::future::ready(Err(
                    RpcErr::bad_request(format!("deserialize input: {e}")),
                ))));
            }
        };
        let stream = F::exec(ctx, input);
        Box::pin(stream.map(|item| match item {
            Ok(v) => Ok(crate::serializer::encode_bigint_by_schema::<F::Output>(&v)),
            Err(e) => Err(e),
        }))
    }

    fn call_bytes(
        &self,
        ctx: &Ctx,
        input: &[u8],
    ) -> Pin<Box<dyn Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>> {
        let value = match serde_json::from_slice(input) {
            Ok(v) => v,
            Err(e) => {
                return Box::pin(futures::stream::once(futures::future::ready(Err(
                    RpcErr::bad_request(format!("deserialize input: {e}")),
                ))));
            }
        };
        let input = match serde_json::from_value(crate::serializer::decode_bigint_by_schema::<
            F::Input,
        >(value))
        {
            Ok(v) => v,
            Err(e) => {
                return Box::pin(futures::stream::once(futures::future::ready(Err(
                    RpcErr::bad_request(format!("deserialize input: {e}")),
                ))));
            }
        };
        let stream = F::exec(ctx, input);
        Box::pin(stream.map(|item| match item {
            Ok(v) => {
                let value = crate::serializer::encode_bigint_by_schema::<F::Output>(&v);
                serde_json::to_vec(&value)
                    .map(Cow::Owned)
                    .map_err(|e| RpcErr::internal(format!("serialize output: {e}")))
            }
            Err(e) => Err(e),
        }))
    }
}
