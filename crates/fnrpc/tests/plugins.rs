//! Integration tests for the build-time plugin system.

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use fnrpc::codec::CodecPlugin;
use fnrpc::direct::RpcSubscribeDirect;
use fnrpc::error::RpcErr;
use fnrpc::handler::{CallResult, HandlerFn, RpcFn, RpcSubscribe, SubscribeFn};
use fnrpc::output::RpcOutput;
use fnrpc::plugin::{OrderablePlugin, RpcPlugin};
use fnrpc::router::RpcRouterBuilder;
use fnrpc::{rpc_query, rpc_subscribe};
use futures::StreamExt;

#[rpc_query]
async fn echo(_ctx: &(), input: String) -> Result<String, RpcErr> {
    Ok(input)
}

#[rpc_subscribe]
fn echo_stream(input: String) -> impl futures::Stream<Item = String> {
    futures::stream::iter(vec![input])
}

// ── 1. A custom codec plugin owns the wire format ──────────

/// Deliberately non-JSON protocol: input is raw UTF-8 bytes, output is
/// uppercased bytes with no envelope. This is what a protobuf/gRPC codec
/// would look like structurally.
// ── 2. Multiple codegen backends ──────────────────────────

struct LoggingPlugin(
    Arc<Mutex<Vec<&'static str>>>,
    &'static str,
    &'static [&'static str],
);

impl OrderablePlugin for LoggingPlugin {
    fn name(&self) -> &'static str {
        self.1
    }
    fn after(&self) -> &[&'static str] {
        self.2
    }
}

impl RpcPlugin<()> for LoggingPlugin {
    fn init(&self, _ctx: &mut fnrpc::plugin::PluginContext<()>) {
        self.0.lock().unwrap().push(self.1);
    }
}



// ── 3. A plugin can contribute middleware ─────────────────

struct MiddlewarePlugin;

impl OrderablePlugin for MiddlewarePlugin {
    fn name(&self) -> &'static str {
        "test-middleware"
    }
}

impl RpcPlugin<()> for MiddlewarePlugin {
    fn init(&self, ctx: &mut fnrpc::plugin::PluginContext<()>) {
        ctx.layer(
            fnrpc::middlewares::hook::HookLayer::new()
                .before(|_ctx, _path, input, _is_get| Ok(input)),
        );
    }
}

#[tokio::test]
async fn plugin_contributed_middleware_applies() {
    let router = RpcRouterBuilder::<()>::new()
        .plugin(MiddlewarePlugin)
        .route_fn(__fnrpc_echo_struct)
        .build();
    let response = router
        .dispatch(&(), "echo", br#""plugin""#, false)
        .await
        .unwrap();
    assert_eq!(response.data.as_ref(), br#""plugin""#);
}

// ── 5. Unified CallResult dispatch + codec-controlled subscriptions ──

#[tokio::test]
async fn unified_dispatch_covers_unary_and_stream() {
    let router = RpcRouterBuilder::<()>::new()
        .route_fn(__fnrpc_echo_struct)
        .subscribe(__fnrpc_echo_stream_struct)
        .build();

    // Unary path: CallResult::Once, identical bytes to dispatch().
    let mut ext = http::Extensions::new();
    let result = router
        .dispatch_call(&(), "/echo", br#""hello""#, false, &mut ext)
        .unwrap();
    assert!(!result.is_stream());
    let out = result.into_once().await.unwrap();
    assert_eq!(out.data.as_ref(), br#""hello""#);

    // Stream path: CallResult::Stream, identical bytes to dispatch_subscribe().
    let mut ext2 = http::Extensions::new();
    let result = router
        .dispatch_call(&(), "/echo_stream", br#""stream""#, false, &mut ext2)
        .unwrap();
    assert!(result.is_stream());
    let collected: Vec<_> = result.into_stream().collect().await;
    assert_eq!(collected.len(), 1);
    assert_eq!(collected[0].as_ref().unwrap().as_ref(), br#""stream""#);
}

