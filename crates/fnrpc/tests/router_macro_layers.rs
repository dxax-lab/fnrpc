//! router! accepts layer = expressions.
use fnrpc_client::__fnrpc_client_call;
fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[fnrpc::rpc]
async fn ping() -> &'static str { "pong" }

#[test]
fn router_macro_accepts_layers() {
    let _ = __fnrpc_ping_struct;
    let router = fnrpc::router!((), layer: [fnrpc::middlewares::hook::HookLayer::new()]);
    assert!(router.procedures().iter().any(|p| p.key == "ping"));
}

#[test]
fn router_macro_accepts_multiple_layers_in_order() {
    let _ = __fnrpc_ping_struct;
    let router = fnrpc::router!(
        (),
        layer: [
            fnrpc::middlewares::hook::HookLayer::new(),
            fnrpc::middlewares::hook::HookLayer::new(),
        ],
    );
    assert_eq!(router.procedures().len(), 1);
}

#[cfg(feature = "tracing")]
#[test]
fn router_macro_accepts_tracing_layer() {
    let _ = __fnrpc_ping_struct;
    let router = fnrpc::router!((), layer: [fnrpc::middlewares::tracing::TracingLayer]);
    assert_eq!(router.procedures().len(), 1);
}
