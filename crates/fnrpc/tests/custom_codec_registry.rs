//! set_codec! + inventory auto-registration with a compile-time generic codec.

use fnrpc::handler::{HandlerFn, RpcFn};

fnrpc::define_ctx!();
fnrpc::set_codec!(WrappedCodec);

#[fnrpc::rpc]
async fn add(a: i32, b: i32) -> i32 { a + b }

#[fnrpc::rpc]
fn ticks(input: i32) -> impl futures::Stream<Item = i32> {
    futures::stream::iter(0..input)
}

/// Codec that wraps every output in `{"wrapped": <json>}`.
/// Generic `bind<H>` sees H's Input/Output at compile time — true bytes<->T.
#[derive(Clone, Default)]
struct WrappedCodec;

struct WrappedHandler<Ctx, H>(H, std::marker::PhantomData<Ctx>);

impl<Ctx: Send + Sync + 'static, H: RpcFn<Ctx> + 'static> HandlerFn<Ctx>
    for WrappedHandler<Ctx, H>
{
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        wire: &'a [u8],
        is_get: bool,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<fnrpc::output::RpcOutput, fnrpc::error::RpcErr>> + Send + 'a>> {
        Box::pin(async move {
            let input = H::decode_input(wire, is_get)?;
            let out = H::call(ctx, input).await?;
            let inner = H::encode_output(&out)?;
            let wrapped = serde_json::to_vec(&serde_json::json!({"wrapped": serde_json::from_slice::<serde_json::Value>(&inner).unwrap()})).unwrap();
            Ok(fnrpc::output::RpcOutput { data: std::borrow::Cow::Owned(wrapped), http: None, content_type: None })
        })
    }
}

impl<TIn, TOut> fnrpc::codec::CodecOps<TIn, TOut> for WrappedCodec
where
    TIn: serde::de::DeserializeOwned + 'static,
    TOut: serde::Serialize + 'static,
{
    fn decode_input(bytes: &[u8], is_get: bool) -> Result<TIn, fnrpc::error::RpcErr> {
        <fnrpc::codec::JsonCodecPlugin as fnrpc::codec::CodecOps<TIn, TOut>>::decode_input(bytes, is_get)
    }
    fn encode_output(value: &TOut) -> Result<Vec<u8>, fnrpc::error::RpcErr> {
        <fnrpc::codec::JsonCodecPlugin as fnrpc::codec::CodecOps<TIn, TOut>>::encode_output(value)
    }
}

impl<TIn, TOut> fnrpc::codec::CodecStreamOps<TIn, TOut> for WrappedCodec
where
    TIn: serde::de::DeserializeOwned + 'static,
    TOut: serde::Serialize + 'static,
{
    fn decode_input(bytes: &[u8]) -> Result<TIn, fnrpc::error::RpcErr> {
        <fnrpc::codec::JsonCodecPlugin as fnrpc::codec::CodecStreamOps<TIn, TOut>>::decode_input(bytes)
    }
    fn encode_item(value: &TOut) -> Result<Vec<u8>, fnrpc::error::RpcErr> {
        <fnrpc::codec::JsonCodecPlugin as fnrpc::codec::CodecStreamOps<TIn, TOut>>::encode_item(value)
    }
}

impl<Ctx: Send + Sync + 'static> fnrpc::codec::CodecPlugin<Ctx> for WrappedCodec {
    fn bind<H>(&self, handler: H) -> Box<dyn HandlerFn<Ctx>>
    where H: RpcFn<Ctx> + 'static {
        Box::new(WrappedHandler(handler, std::marker::PhantomData))
    }
    fn name(&self) -> &'static str { "wrapped" }
}

#[test]
fn router_macro_uses_set_codec() {
    let router = fnrpc::router!();
    assert_eq!(router.protocol, "wrapped");
    assert!(router.procedures().iter().any(|p| p.key == "add"));
}

#[tokio::test]
async fn inventory_unary_uses_compile_time_codec() {
    let router = fnrpc::router!();
    let out = router.dispatch(&(), "add", br#"{"a":2,"b":3}"#, false).await.unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.data).unwrap();
    assert_eq!(v["wrapped"], 5, "{v}");
}
