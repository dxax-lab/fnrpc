//! Phase 2: custom codec + inventory auto-registration.

use fnrpc::codec::{CodecObj, CodecPlugin, query_input};
use fnrpc::handler::{HandlerFn, RpcFn};

fnrpc::define_ctx!();

#[fnrpc::rpc]
async fn add(a: i32, b: i32) -> i32 { a + b }

/// A codec that wraps every output in `{"wrapped": ...}` (non-default).
#[derive(Clone, Default)]
struct WrappedCodec;

impl CodecObj for WrappedCodec {
    fn decode_value(&self, bytes: &[u8], is_get: bool) -> Result<serde_json::Value, fnrpc::error::RpcErr> {
        if is_get {
            let text = std::str::from_utf8(bytes).unwrap_or("");
            serde_json::from_str(text).map_err(|e| fnrpc::error::RpcErr::bad_request(e.to_string()))
        } else {
            serde_json::from_slice(bytes).map_err(|e| fnrpc::error::RpcErr::bad_request(e.to_string()))
        }
    }
    fn encode_value(&self, value: &serde_json::Value) -> Result<Vec<u8>, fnrpc::error::RpcErr> {
        serde_json::to_vec(&serde_json::json!({"wrapped": value}))
            .map_err(|e| fnrpc::error::RpcErr::internal(e.to_string()))
    }
    fn content_type(&self) -> &'static str { "application/json" }
    fn name(&self) -> &'static str { "wrapped" }
    fn clone_box(&self) -> Box<dyn CodecObj> { Box::new(WrappedCodec) }
}

impl<Ctx: Send + Sync + 'static> CodecPlugin<Ctx> for WrappedCodec {
    fn bind<H>(&self, handler: H) -> Box<dyn HandlerFn<Ctx>>
    where H: RpcFn<Ctx> + 'static {
        let _ = handler;
        panic!("use erased path")
    }
    fn name(&self) -> &'static str { "wrapped" }
}

#[tokio::test]
async fn inventory_registration_works_with_custom_codec() {
    let router = fnrpc::router::RpcRouterBuilder::<()>::new()
        .codec(WrappedCodec)
        .build_from_registry();
    assert!(router.procedures().iter().any(|p| p.key == "add"));

    let out = router.dispatch(&(), "add", br#"{"a":2,"b":3}"#, false).await.unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.data).unwrap();
    assert_eq!(v["wrapped"], 5, "{v}");
}

#[test]
fn router_macro_accepts_custom_codec() {
    let router = fnrpc::router!((), codec = WrappedCodec);
    assert_eq!(router.protocol, "wrapped");
    assert!(router.procedures().iter().any(|p| p.key == "add"));
}

#[fnrpc::rpc]
fn ticks(input: i32) -> impl futures::Stream<Item = i32> {
    futures::stream::iter(0..input)
}

#[tokio::test]
async fn inventory_registration_works_with_custom_codec_for_subscribe() {
    let router = fnrpc::router!((), codec = WrappedCodec);
    assert!(router.procedures().iter().any(|p| p.key == "ticks"));

    let stream = router.dispatch_subscribe(&(), "ticks", b"3").unwrap();
    let collected: Vec<_> = futures::StreamExt::collect::<Vec<_>>(stream).await;
    assert_eq!(collected.len(), 3);
    for item in collected {
        let v: serde_json::Value = serde_json::from_slice(&item.unwrap()).unwrap();
        assert!(v.get("wrapped").is_some(), "{v}");
    }
}
