//! Integration tests for the build-time plugin system.

fnrpc::define_ctx!();
use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use fnrpc::codec::CodecPlugin;
use fnrpc::contract_gen::{RustContractGenPlugin, TsContractGenPlugin};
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
struct UpperCodec;

impl CodecPlugin<()> for UpperCodec {
    fn bind<H>(&self, handler: H) -> Box<dyn HandlerFn<()>>
    where
        H: RpcFn<()> + 'static,
    {
        struct UpperHandler<H>(H);
        impl<H: RpcFn<()> + 'static> HandlerFn<()> for UpperHandler<H> {
            fn call<'a>(
                &'a self,
                ctx: &'a (),
                input: &'a [u8],
                _is_get: bool,
            ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
                Box::pin(async move {
                    // Custom protocol: raw UTF-8 bytes, never a JSON envelope.
                    let text = std::str::from_utf8(input)
                        .map_err(|e| RpcErr::bad_request(format!("utf8: {e}")))?;
                    let value = serde_json::Value::String(text.to_string());
                    let typed: H::Input = serde_json::from_value(value)
                        .map_err(|e| RpcErr::bad_request(format!("decode: {e}")))?;
                    let output = H::exec(ctx, typed).await?;
                    let value = serde_json::to_value(&output)
                        .map_err(|e| RpcErr::internal(format!("encode: {e}")))?;
                    let bytes = match value {
                        serde_json::Value::String(s) => s.to_uppercase().into_bytes(),
                        other => serde_json::to_vec(&other)
                            .map_err(|e| RpcErr::internal(format!("encode: {e}")))?,
                    };
                    Ok(RpcOutput {
                        data: Cow::Owned(bytes),
                        http: None,
                    })
                })
            }
        }
        Box::new(UpperHandler(handler))
    }

    fn bind_subscribe<S>(&self, handler: S) -> Box<dyn SubscribeFn<()>>
    where
        S: RpcSubscribe<()> + 'static,
    {
        struct UpperSub<S>(S);
        impl<S: RpcSubscribe<()> + 'static> SubscribeFn<()> for UpperSub<S> {
            fn call(
                &self,
                ctx: &(),
                input: &[u8],
            ) -> Pin<
                Box<
                    dyn futures::Stream<Item = Result<std::borrow::Cow<'static, [u8]>, RpcErr>>
                        + Send
                        + 'static,
                >,
            > {
                // Use the typed JSON call path as the inner source, then apply
                // the custom wire encoding (uppercase, no envelope) to each item.
                let value: serde_json::Value =
                    serde_json::from_slice(input).unwrap_or(serde_json::Value::Null);
                let stream = self.0.call(ctx, value);
                Box::pin(stream.map(|item| {
                    item.map(|v| {
                        let json = serde_json::to_string(&v).unwrap_or_default();
                        std::borrow::Cow::Owned(json.to_uppercase().into_bytes())
                    })
                }))
            }
        }
        Box::new(UpperSub(handler))
    }

    fn name(&self) -> &'static str {
        "upper"
    }
}

#[tokio::test]
async fn custom_codec_controls_serialization() {
    let default_router = RpcRouterBuilder::<()>::new()
        .route_fn(__fnrpc_token_echo)
        .build();
    let response = default_router
        .dispatch(&(), "echo", br#""hello""#, false)
        .await
        .unwrap();
    // Default codec: bare JSON, no envelope.
    assert_eq!(response.data.as_ref(), br#""hello""#);

    let custom_router = RpcRouterBuilder::<()>::new()
        .codec(UpperCodec)
        .route_fn(__fnrpc_token_echo)
        .build();
    let response = custom_router
        .dispatch(&(), "echo", b"hello", false)
        .await
        .unwrap();
    // Custom codec: raw bytes in, uppercased bytes out, no envelope.
    assert_eq!(response.data.as_ref(), b"HELLO");
    assert!(response.http.is_none());
    assert_eq!(custom_router.protocol, "upper");
}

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

#[test]
fn multiple_codegen_plugins_and_order() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let router = RpcRouterBuilder::<()>::new()
        .plugin(LoggingPlugin(log.clone(), "first", &[]))
        .plugin(LoggingPlugin(log.clone(), "second", &["first"]))
        .contract_gen(TsContractGenPlugin)
        .contract_gen(RustContractGenPlugin)
        .route_fn(__fnrpc_token_echo)
        .build();

    assert_eq!(*log.lock().unwrap(), vec!["first", "second"]);

    let ts = router.generate_client("ts").unwrap();
    assert!(ts.contains("export type Procedures"));

    let rust = router.generate_client("rust").unwrap();
    assert!(rust.contains("pub struct Client<T: RpcTransport>"));
    assert!(rust.contains("pub async fn echo"));

    let all = router.generate_all();
    assert_eq!(all.len(), 2);
    assert!(all.iter().any(|(name, _)| *name == "ts"));
    assert!(all.iter().any(|(name, _)| *name == "rust"));
    assert!(router.generate_client("python").is_none());
}

#[test]
fn default_ts_generator_still_available_without_plugins() {
    let router = RpcRouterBuilder::<()>::new()
        .route_fn(__fnrpc_token_echo)
        .build();
    assert!(
        router
            .generate_ts_client()
            .contains("export type Procedures")
    );
    assert!(router.generate_all().is_empty());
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
        ctx.contract_gen(RustContractGenPlugin);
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
        .route_fn(__fnrpc_token_echo)
        .build();
    let response = router
        .dispatch(&(), "echo", br#""plugin""#, false)
        .await
        .unwrap();
    assert_eq!(response.data.as_ref(), br#""plugin""#);
    assert!(router.generate_client("rust").is_some());
}

// ── 5. Unified CallResult dispatch + codec-controlled subscriptions ──

#[tokio::test]
async fn unified_dispatch_covers_unary_and_stream() {
    let router = RpcRouterBuilder::<()>::new()
        .route_fn(__fnrpc_token_echo)
        .subscribe(__fnrpc_token_echo_stream)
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

#[tokio::test]
async fn custom_codec_controls_subscription_serialization() {
    let router = RpcRouterBuilder::<()>::new()
        .codec(UpperCodec)
        .subscribe(__fnrpc_token_echo_stream)
        .build();
    let mut ext = http::Extensions::new();
    let result = router
        .dispatch_call(&(), "/echo_stream", br#""hi""#, false, &mut ext)
        .unwrap();
    assert!(result.is_stream());
    let collected: Vec<_> = result.into_stream().collect().await;
    assert_eq!(collected.len(), 1);
    // Uppercase codec: uppercase JSON text, including the envelope keys —
    // proving the custom codec owns the entire subscription wire format.
    assert_eq!(
        collected[0].as_ref().unwrap().as_ref(),
        br#"{"JSON":"HI","META":[]}"#
    );
}
