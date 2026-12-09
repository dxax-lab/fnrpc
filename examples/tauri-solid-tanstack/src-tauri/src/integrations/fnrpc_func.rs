fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use crate::{ctx::Ctx, feat::demo::func::__fnrpc_post_echo_stream_struct};
use fnrpc::middlewares::tracing::TracingLayer;
use std::sync::atomic::{AtomicU64, Ordering};

#[fnrpc::rpc(method = "get")]
pub async fn health_check() -> &'static str {
    "ok"
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

#[fnrpc::rpc(method = "get")]
pub async fn get_count() -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("count: {n}")
}

#[fnrpc::rpc]
pub async fn reset_count() -> () {
    COUNTER.store(0, Ordering::Relaxed);
}

pub fn build_fn_rpc_router() -> fnrpc::router::RpcRouter<Ctx> {
    fnrpc::router::RpcRouterBuilder::<Ctx>::new()
        .route_fn(__fnrpc_get_count_struct)
        .route_fn(__fnrpc_reset_count_struct)
        .route_fn(__fnrpc_health_check_struct)
        .route_fn(crate::feat::demo::func::__fnrpc_greet_struct)
        .route_fn(crate::feat::demo::func::__fnrpc_add_struct)
        .route_fn(crate::feat::demo::func::__fnrpc_get_user_struct)
        .route_fn(crate::feat::demo::func::__fnrpc_divide_struct)
        .route_fn(crate::feat::demo::func::__fnrpc_create_user_struct)
        .subscribe(crate::feat::demo::func::__fnrpc_tick_struct)
        .subscribe(crate::feat::demo::func::__fnrpc_echo_stream_struct)
        .subscribe(__fnrpc_post_echo_stream_struct)
        .subscribe(crate::feat::demo::func::__fnrpc_watch_status_struct)
        .layer(TracingLayer)
        .build()
}
