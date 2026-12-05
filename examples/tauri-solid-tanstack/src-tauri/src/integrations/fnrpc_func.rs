use crate::{ctx::Ctx, feat::demo::func::__fnrpc_token_post_echo_stream};
use fnrpc::middlewares::tracing::TracingLayer;
use std::sync::atomic::{AtomicU64, Ordering};

#[fnrpc::rpc_query]
pub async fn health_check() -> &'static str {
    "ok"
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

#[fnrpc::rpc_query]
pub async fn get_count() -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("count: {n}")
}

#[fnrpc::rpc_mutate]
pub async fn reset_count() -> () {
    COUNTER.store(0, Ordering::Relaxed);
}

pub fn build_fn_rpc_router() -> fnrpc::router::RpcRouter<Ctx> {
    fnrpc::router::RpcRouterBuilder::<Ctx>::new()
        .route_fn(__fnrpc_token_get_count)
        .route_fn(__fnrpc_token_reset_count)
        .route_fn(__fnrpc_token_health_check)
        .route_fn(crate::feat::demo::func::__fnrpc_token_greet)
        .route_fn(crate::feat::demo::func::__fnrpc_token_add)
        .route_fn(crate::feat::demo::func::__fnrpc_token_get_user)
        .route_fn(crate::feat::demo::func::__fnrpc_token_divide)
        .route_fn(crate::feat::demo::func::__fnrpc_token_create_user)
        .subscribe(crate::feat::demo::func::__fnrpc_token_tick)
        .subscribe(crate::feat::demo::func::__fnrpc_token_echo_stream)
        .subscribe(__fnrpc_token_post_echo_stream)
        .subscribe(crate::feat::demo::func::__fnrpc_token_watch_status)
        .layer(TracingLayer)
        .build()
}
