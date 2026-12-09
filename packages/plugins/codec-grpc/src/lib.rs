//! gRPC plugin for fnrpc.
//!
//! gRPC handlers need `prost::Message` on their Input/Output, which the core
//! `CodecPlugin::bind` bound (serde-only) cannot express. This plugin provides
//! a dedicated `route_grpc` registration path with the extra bound, using
//! `RpcRouterBuilder::register_bound_handler`.
//!
//! Wire format: 5-byte gRPC frame (1-byte compression flag + 4-byte big-endian
//! length) followed by a protobuf message. Output uses the same framing plus
//! `grpc-status: 0` (mapped to `RpcOutput.http` by the transport adapter).

use std::{future::Future, marker::PhantomData, pin::Pin};

use bytes::{BufMut, BytesMut};
use fnrpc::{
    error::RpcErr,
    handler::{HandlerFn, RpcFn},
    output::RpcOutput,
    router::RpcRouterBuilder,
};
use prost::Message;
use serde::{Serialize, de::DeserializeOwned};

/// Codec plugin marker for gRPC routers. Handler registration goes through
/// `GrpcRouterExt::route_grpc`, not the generic `CodecPlugin::bind`.
#[derive(Default)]
pub struct GrpcCodecPlugin;

impl<TIn, TOut> fnrpc::codec::CodecOps<TIn, TOut> for GrpcCodecPlugin
where
    TIn: Message + Default + 'static,
    TOut: Message + 'static,
{
    fn decode_input(bytes: &[u8], _is_get: bool) -> Result<TIn, RpcErr> {
        decode_frame::<TIn>(bytes)
    }
    fn encode_output(value: &TOut) -> Result<Vec<u8>, RpcErr> {
        encode_frame(value)
    }
}

impl<TIn, TOut> fnrpc::codec::CodecStreamOps<TIn, TOut> for GrpcCodecPlugin
where
    TIn: Message + Default + 'static,
    TOut: Message + 'static,
{
    fn decode_input(bytes: &[u8]) -> Result<TIn, RpcErr> {
        decode_frame::<TIn>(bytes)
    }
    fn encode_item(value: &TOut) -> Result<Vec<u8>, RpcErr> {
        encode_frame(value)
    }
}

impl<Ctx: Send + Sync + 'static> fnrpc::codec::CodecPlugin<Ctx> for GrpcCodecPlugin {
    fn bind<H>(&self, handler: H) -> Box<dyn HandlerFn<Ctx>>
    where
        H: RpcFn<Ctx> + 'static,
    {
        // Codec-owned decode/encode are emitted by #[rpc] via CodecOps.
        // This handler is codec-agnostic; no Message bound needed here.
        Box::new(GrpcGenericHandler(handler, PhantomData))
    }
    fn name(&self) -> &'static str {
        "grpc"
    }
}

struct GrpcGenericHandler<Ctx, H>(H, PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, H: RpcFn<Ctx> + 'static> HandlerFn<Ctx>
    for GrpcGenericHandler<Ctx, H>
{
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        is_get: bool,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        Box::pin(async move {
            let msg = H::decode_input(input, is_get)?;
            let out = H::call(ctx, msg).await?;
            let bytes = H::encode_output(&out)?;
            Ok(RpcOutput::ok(bytes))
        })
    }
}

/// A gRPC-bound handler: decodes a length-prefixed protobuf message into
/// `H::Input`, calls the handler, and encodes `H::Output` back with framing.
struct GrpcHandler<Ctx, H>(H, PhantomData<Ctx>);

impl<Ctx, H> HandlerFn<Ctx> for GrpcHandler<Ctx, H>
where
    Ctx: Send + Sync + 'static,
    H: RpcFn<Ctx> + 'static,
    H::Input: Message + Default + DeserializeOwned,
    H::Output: Message + Serialize,
{
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        _is_get: bool,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        Box::pin(async move {
            let msg = decode_frame::<H::Input>(input)?;
            let out = H::call(ctx, msg).await?;
            let bytes = encode_frame(&out)?;
            Ok(RpcOutput::ok(bytes))
        })
    }
}

fn decode_frame<T: Message + Default>(input: &[u8]) -> Result<T, RpcErr> {
    if input.len() < 5 {
        return Err(RpcErr::bad_request("gRPC frame too short"));
    }
    if input[0] != 0 {
        return Err(RpcErr::new(
            "UNIMPLEMENTED",
            "gRPC compression not supported",
        ));
    }
    let len = u32::from_be_bytes(input[1..5].try_into().unwrap()) as usize;
    if input.len() < 5 + len {
        return Err(RpcErr::bad_request("gRPC frame truncated"));
    }
    T::decode(&input[5..5 + len]).map_err(|e| RpcErr::bad_request(format!("protobuf decode: {e}")))
}

fn encode_frame<T: Message>(msg: &T) -> Result<Vec<u8>, RpcErr> {
    let mut buf = BytesMut::new();
    let len = msg.encoded_len();
    buf.reserve(5 + len);
    buf.put_u8(0); // not compressed
    buf.put_u32(len as u32);
    msg.encode(&mut buf)
        .map_err(|e| RpcErr::internal(format!("protobuf encode: {e}")))?;
    Ok(buf.to_vec())
}

/// Register gRPC procedures on a router configured with `GrpcCodecPlugin`.
pub trait GrpcRouterExt<Ctx: Send + Sync + 'static> {
    fn route_grpc<H>(&mut self, handler: H)
    where
        H: RpcFn<Ctx> + 'static,
        H::Input: Message + Default + DeserializeOwned,
        H::Output: Message + Serialize;
}

impl<Ctx: Send + Sync + 'static> GrpcRouterExt<Ctx> for RpcRouterBuilder<Ctx, GrpcCodecPlugin> {
    fn route_grpc<H>(&mut self, handler: H)
    where
        H: RpcFn<Ctx> + 'static,
        H::Input: Message + Default + DeserializeOwned,
        H::Output: Message + Serialize,
    {
        let bound: Box<dyn HandlerFn<Ctx>> = Box::new(GrpcHandler::<Ctx, H>(handler, PhantomData));
        self.register_bound_handler(H::KEY, H::METHOD, bound);
    }
}
