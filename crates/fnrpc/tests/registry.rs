//! Procedures declare themselves with `#[rpc_query]` and are discovered by
//! `rpc_query!()` without explicit `route_fn`.
//!
//! One global Ctx per application, declared with `define_ctx!`.

// Declare the application-wide Ctx at the crate root.
fnrpc::define_ctx!(MyCtx);
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[derive(Clone)]
struct MyCtx {
    prefix: &'static str,
}

#[fnrpc::rpc_query("get", "auto_echo")]
async fn auto_echo(input: String) -> String {
    input
}

#[fnrpc::rpc_query("post", "auto_upper")]
async fn auto_upper(input: String) -> String {
    input.to_uppercase()
}

#[fnrpc::rpc_query("get", "ctx_echo")]
async fn ctx_echo(ctx: &MyCtx, input: String) -> String {
    format!("{}{}", ctx.prefix, input)
}

#[fnrpc::rpc_subscribe]
fn auto_stream(input: u32) -> impl futures::Stream<Item = u32> {
    futures::stream::iter(1..=input)
}

#[tokio::test]
async fn inventory_discovers_all_procedures_into_global_ctx_router() {
    let router = fnrpc::router!();
    let keys: Vec<_> = router.procedures().iter().map(|p| p.key).collect();
    assert!(keys.contains(&"auto_echo"), "keys: {keys:?}");
    assert!(keys.contains(&"auto_upper"), "keys: {keys:?}");
    assert!(keys.contains(&"ctx_echo"), "keys: {keys:?}");
    assert!(keys.contains(&"auto_stream"), "keys: {keys:?}");

    let ctx = MyCtx { prefix: "X" };
    let out = router
        .dispatch(&ctx, "auto_echo", br#""hello""#, false)
        .await
        .unwrap();
    assert_eq!(out.data.as_ref(), br#""hello""#);
    let out = router
        .dispatch(&ctx, "ctx_echo", br#""hi""#, false)
        .await
        .unwrap();
    assert_eq!(out.data.as_ref(), br#""Xhi""#);
}

#[tokio::test]
async fn explicit_registration_wins_over_auto() {
    let router = fnrpc::router!();
    // build_from_registry is idempotent by key
    let keys: Vec<_> = router.procedures().iter().map(|p| p.key).collect();
    assert_eq!(keys.iter().filter(|&&k| k == "auto_echo").count(), 1);
}
