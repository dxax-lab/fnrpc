//! Integration tests for the build-time plugin system.

use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use fnrpc::codec::CodecPlugin;
use fnrpc::codegen::{RustCodegenPlugin, TsCodegenPlugin};
use fnrpc::error::RpcErr;
use fnrpc::handler::{HandlerFn, RpcFn};
use fnrpc::output::RpcOutput;
use fnrpc::plugin::{OrderablePlugin, RpcPlugin};
use fnrpc::router::RpcRouterBuilder;
use fnrpc::rpc_query;

#[rpc_query]
async fn echo(_ctx: &(), input: String) -> Result<String, RpcErr> {
    Ok(input)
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

    fn name(&self) -> &'static str {
        "upper"
    }
}

#[tokio::test]
async fn custom_codec_controls_serialization() {
    let default_router = RpcRouterBuilder::<()>::new().route_fn(echo).build();
    let response = default_router
        .dispatch(&(), "echo", br#""hello""#, false)
        .await
        .unwrap();
    // Default JSON codec: response is the `{ json, meta }` envelope.
    assert_eq!(response.data.as_ref(), br#"{"json":"hello","meta":[]}"#);

    let custom_router = RpcRouterBuilder::<()>::new()
        .codec(UpperCodec)
        .route_fn(echo)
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
        .codegen(TsCodegenPlugin)
        .codegen(RustCodegenPlugin)
        .route_fn(echo)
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
    let router = RpcRouterBuilder::<()>::new().route_fn(echo).build();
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
        ctx.codegen(RustCodegenPlugin);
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
        .route_fn(echo)
        .build();
    let response = router
        .dispatch(&(), "echo", br#""plugin""#, false)
        .await
        .unwrap();
    assert_eq!(response.data.as_ref(), br#"{"json":"plugin","meta":[]}"#);
    assert!(router.generate_client("rust").is_some());
}
