//! PoC: procedures declare themselves with `#[rpc_query]` and are discovered
//! by `RpcRouterBuilder::build_from_registry()` without explicit `route_fn`.

use fnrpc::router::RpcRouterBuilder;

#[fnrpc::rpc_query]
async fn auto_echo(input: String) -> String {
    input
}

#[fnrpc::rpc_query("post", "auto_upper")]
async fn auto_upper(input: String) -> String {
    input.to_uppercase()
}

#[fnrpc::rpc_subscribe]
fn auto_stream(input: u32) -> impl futures::Stream<Item = u32> {
    futures::stream::iter(1..=input)
}

#[tokio::test]
async fn inventory_discovers_all_auto_registered_procedures() {
    let router = RpcRouterBuilder::<()>::new().build_from_registry();

    // All three procedures from this test crate are in the registry.
    let keys: Vec<_> = router.procedures().iter().map(|p| p.key).collect();
    assert!(keys.contains(&"auto_echo"), "keys: {keys:?}");
    assert!(keys.contains(&"auto_upper"), "keys: {keys:?}");
    assert!(keys.contains(&"auto_stream"), "keys: {keys:?}");

    // And they dispatch normally.
    let out = router
        .dispatch(&(), "auto_echo", br#""hello""#, false)
        .await
        .unwrap();
    assert_eq!(out.data.as_ref(), br#""hello""#);

    let out = router
        .dispatch(&(), "auto_upper", br#""hi""#, false)
        .await
        .unwrap();
    assert_eq!(out.data.as_ref(), br#""HI""#);

    let mut ext = http::Extensions::new();
    let result = router
        .dispatch_call(&(), "auto_stream", b"2", false, &mut ext)
        .unwrap();
    assert!(result.is_stream());
}

#[tokio::test]
async fn explicit_registration_is_kept_and_wins_over_duplicates() {
    let router = RpcRouterBuilder::<()>::new()
        .route_fn(auto_echo)
        .build_from_registry();
    let keys: Vec<_> = router.procedures().iter().map(|p| p.key).collect();
    // No duplicate auto_echo entry.
    assert_eq!(keys.iter().filter(|&&k| k == "auto_echo").count(), 1);
}

// ── Ctx-bound handlers auto-register into their declared Ctx router ──

#[derive(Clone)]
struct MyCtx {
    prefix: &'static str,
}

#[fnrpc::rpc_query("get", "ctx_echo")]
async fn ctx_echo(ctx: &MyCtx, input: String) -> String {
    format!("{}{}", ctx.prefix, input)
}

#[tokio::test]
async fn ctx_bound_handlers_auto_register_into_matching_router() {
    let router = RpcRouterBuilder::<MyCtx>::new().build_from_registry();
    let keys: Vec<_> = router.procedures().iter().map(|p| p.key).collect();
    assert!(keys.contains(&"ctx_echo"), "keys: {keys:?}");

    let ctx = MyCtx { prefix: "X" };
    let out = router
        .dispatch(&ctx, "ctx_echo", br#""hi""#, false)
        .await
        .unwrap();
    assert_eq!(out.data.as_ref(), br#""Xhi""#);
}

#[tokio::test]
async fn unit_router_does_not_pick_up_ctx_bound_handlers() {
    let router = RpcRouterBuilder::<()>::new().build_from_registry();
    let keys: Vec<_> = router.procedures().iter().map(|p| p.key).collect();
    assert!(
        !keys.contains(&"ctx_echo"),
        "unit router must skip ctx handlers"
    );
}
