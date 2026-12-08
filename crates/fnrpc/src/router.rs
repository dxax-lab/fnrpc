//! The RPC router — collects procedure metadata and dispatches calls.
//!
//! Use [`RpcRouterBuilder`] to register handlers, then
//! [`build`](RpcRouterBuilder::build) to get a stored [`RpcRouter`].

use std::borrow::Cow;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;

use http::Extensions;
use xitca_router::Router;

use crate::codec::{CodecPlugin, JsonCodecPlugin};
#[cfg(feature = "contract-gen")]
use crate::contract_gen::{ContractGenInput, ContractGenPlugin};
use crate::error::RpcErr;
#[cfg(feature = "contract-gen")]
use crate::gen_ts_client;
use crate::handler::bytes_handler::BytesHandlerFn;
use crate::handler::{CallResult, Handler, HandlerFn, RpcFn, RpcOutputHandlerFn, SubscribeFn};
use crate::middleware::RpcLayer;
use crate::output::RpcOutput;
use crate::plugin::PluginContext;
#[cfg(feature = "contract-gen")]
use crate::plugin::RpcPlugin;

/// Metadata for a single procedure.
#[cfg(feature = "contract-gen")]
#[derive(Debug, Clone)]
pub struct ProcedureMeta {
    pub key: &'static str,
    pub kind: &'static str,
    pub method: &'static str,
    pub input: crate::handler::TsTypeInfo,
    pub output: crate::handler::TsTypeInfo,
    /// Fully-qualified Rust type name, used by non-TS contract-gen backends.
    pub input_rust: &'static str,
    pub output_rust: &'static str,
    /// True when Output is a Result ADT; errors come from the typed Err branch.
    pub result_adt: bool,
    /// Rust type name of the typed error (RpcErr for legacy/plain procedures).
    pub error_rust: &'static str,
    /// TS ref of the typed error, when result_adt and E != RpcErr.
    pub error_ts_ref: Option<String>,
    /// TS ref of the unwrapped Ok type when result_adt.
    pub ok_ts_ref: Option<String>,
}

/// Metadata for a single procedure (minimal form without contract generation).
#[cfg(not(feature = "contract-gen"))]
#[derive(Debug, Clone)]
pub struct ProcedureMeta {
    pub key: &'static str,
    pub kind: &'static str,
    pub method: &'static str,
    pub input_rust: &'static str,
    pub output_rust: &'static str,
    /// True when Output is a Result ADT; errors come from the typed Err branch.
    pub result_adt: bool,
    /// Rust type name of the typed error (RpcErr for legacy/plain procedures).
    pub error_rust: &'static str,
    /// TS ref of the typed error, when result_adt and E != RpcErr.
    pub error_ts_ref: Option<String>,
    /// TS ref of the unwrapped Ok type when result_adt.
    pub ok_ts_ref: Option<String>,
}

// ── ErasedHandler ─────────────────────────────────────

/// Object-safe handler trait for storage behind `Arc`.
/// One `Box::pin` per request at the dispatch boundary.
pub trait ErasedHandler<Ctx>: Send + Sync {
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        path: &'a str,
        input: &'a [u8],
        is_get: bool,
        extensions: &'a mut Extensions,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>>;
}

/// Blanket impl: any `RpcService` can be used as `ErasedHandler`.
impl<Ctx: Send + Sync + 'static, T> ErasedHandler<Ctx> for T
where
    T: crate::middleware::RpcService<Ctx, Response = RpcOutput, Error = RpcErr>
        + Send
        + Sync
        + 'static,
{
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        path: &'a str,
        input: &'a [u8],
        is_get: bool,
        extensions: &'a mut Extensions,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
        Box::pin(crate::middleware::RpcService::call(
            self, ctx, path, input, is_get, extensions,
        ))
    }
}

/// Reverse blanket impl: `Box<dyn ErasedHandler<Ctx>>` implements `RpcService<Ctx>`.
/// This allows middleware layers (like `HookLayer`) to wrap erased handlers.
impl<Ctx: Send + Sync + 'static> crate::middleware::RpcService<Ctx>
    for Box<dyn ErasedHandler<Ctx>>
{
    type Response = RpcOutput;
    type Error = RpcErr;

    async fn call(
        &self,
        ctx: &Ctx,
        path: &str,
        input: &[u8],
        is_get: bool,
        extensions: &mut Extensions,
    ) -> Result<RpcOutput, RpcErr> {
        (**self).call(ctx, path, input, is_get, extensions).await
    }
}

// ── RpcRouter ─────────────────────────────────────────

/// A handler slot that can be either a raw handler (no middleware, zero `Box::pin`)
/// or an erased handler (with middleware, one `Box::pin` at the dispatch boundary).
///
/// - [`HandlerSlot::Raw`]: Stores `Arc<Handler<Ctx>>` directly. Used when no middleware
///   layers have been added. `dispatch` calls `Handler::call` directly — zero allocation.
/// - [`HandlerSlot::Erased`]: Stores `Arc<dyn ErasedHandler<Ctx>>`. Used when middleware
///   has been applied. `dispatch` calls through the vtable — one `Box::pin`.
enum HandlerSlot<Ctx: Send + Sync + 'static> {
    Raw(Arc<Handler<Ctx>>),
    Erased(Arc<dyn ErasedHandler<Ctx>>),
}

/// A collection of RPC handlers with radix-tree routing.
///
/// Produced by [`RpcRouterBuilder::build`].
///
/// # Two-phase routing
///
/// 1. **Build phase**: [`RpcRouterBuilder`] collects routes and middleware layers.
///    Middleware is applied to each handler at `route_fn` time (not wrapped around
///    the whole router). This matches xitca's approach.
///
/// 2. **Request phase**: [`dispatch`](RpcRouter::dispatch) looks up the handler
///    from a read-only radix tree and calls it. No locks, no `Arc<Mutex>`.
///
/// # Zero-overhead dispatch
///
/// - **Without middleware**: Handler stored as [`HandlerSlot::Raw`] → calls
///   `Handler::call` directly → **zero `Box::pin`**, zero allocation.
/// - **With middleware**: Handler stored as [`HandlerSlot::Erased`] → calls
///   through `ErasedHandler::call` vtable → **one `Box::pin`** at dispatch boundary.
///
/// `RpcRouter` also implements [`RpcService`] so it can be used directly as an
/// `ErasedHandler` in multi-router mode (see `fnrpc-web`'s `AppBuilder`).
pub struct RpcRouter<Ctx: Send + Sync + 'static> {
    pub(crate) procedures: Vec<ProcedureMeta>,
    /// Frozen radix tree.
    handler_router: Arc<Router<HandlerSlot<Ctx>>>,
    /// Subscribe handlers, keyed by path. Bound through the same codec plugin
    /// as unary handlers, so a custom protocol covers streaming too.
    subscribe_handlers: Vec<(&'static str, Arc<dyn SubscribeFn<Ctx>>)>,
    /// Shared specta type registry for contract generation.
    #[cfg(feature = "contract-gen")]
    pub(crate) types: specta::Types,
    /// Client code generators contributed by plugins.
    #[cfg(feature = "contract-gen")]
    pub(crate) contract_gen: Vec<Arc<dyn ContractGenPlugin>>,
    /// Wire protocol name from the codec plugin, exposed to generators.
    pub protocol: &'static str,
}

impl<Ctx: Send + Sync + 'static> RpcRouter<Ctx> {
    /// Iterate over all procedure metadata for TypeScript contract generation.
    pub fn procedures(&self) -> &[ProcedureMeta] {
        &self.procedures
    }

    /// Generate TypeScript client code (the default generator, always available).
    #[cfg(feature = "contract-gen")]
    pub fn generate_ts_client(&self) -> String {
        gen_ts_client::generate_ts_client(self)
    }

    /// Generate a registered client backend by name (e.g. `"ts"`, `"rust"`).
    ///
    /// Returns `None` if no plugin with that name was registered. The default
    /// TypeScript generator is available via [`generate_ts_client`](Self::generate_ts_client)
    /// and is also registered as `"ts"` when a plugin enables it.
    #[cfg(feature = "contract-gen")]
    pub fn generate_client(&self, name: &str) -> Option<String> {
        self.contract_gen
            .iter()
            .find(|p| p.name() == name)
            .map(|p| {
                p.generate(&ContractGenInput {
                    procedures: &self.procedures,
                    types: &self.types,
                    protocol: self.protocol,
                })
            })
    }

    /// Generate clients for every registered backend.
    ///
    /// Returns `(plugin name, generated source)` pairs.
    #[cfg(feature = "contract-gen")]
    pub fn generate_all(&self) -> Vec<(&'static str, String)> {
        self.contract_gen
            .iter()
            .map(|p| {
                (
                    p.name(),
                    p.generate(&ContractGenInput {
                        procedures: &self.procedures,
                        types: &self.types,
                        protocol: self.protocol,
                    }),
                )
            })
            .collect()
    }

    /// Dispatch a call through the handler's middleware chain.
    ///
    /// If no middleware was applied, calls the handler directly — zero `Box::pin`.
    /// With middleware, one `Box::pin` at the dispatch boundary.
    pub async fn dispatch(
        &self,
        ctx: &Ctx,
        path: &str,
        input: &[u8],
        is_get: bool,
    ) -> Result<RpcOutput, RpcErr> {
        let slot = match self.handler_router.at(path).ok() {
            Some(m) => m.value,
            None => return Err(RpcErr::not_found(format!("unknown path: {path}"))),
        };
        match slot {
            HandlerSlot::Raw(handler) => handler.call(ctx, input, is_get).await,
            HandlerSlot::Erased(handler) => {
                let mut extensions = Extensions::new();
                handler
                    .call(ctx, path, input, is_get, &mut extensions)
                    .await
            }
        }
    }

    /// Dispatch any procedure through a single abstraction.
    ///
    /// The `Once` variant reuses the existing boxed future from the unary
    /// fast path — unifying dispatch adds **no allocation** to query/mutate.
    /// The `Stream` variant is only produced for subscriptions, which were
    /// already boxed on the old path.
    pub fn dispatch_call<'a>(
        &'a self,
        ctx: &'a Ctx,
        path: &'a str,
        input: &'a [u8],
        is_get: bool,
        extensions: &'a mut Extensions,
    ) -> Result<CallResult<'a>, RpcErr> {
        // Subscriptions are checked first because transport layers may call
        // this for any path; this is a cheap scan of a small vec.
        let bare = path.strip_prefix('/').unwrap_or(path);
        if let Some((_, handler)) = self.subscribe_handlers.iter().find(|(key, _)| *key == bare) {
            return Ok(CallResult::Stream(handler.call(ctx, input)));
        }
        let slot = match self.handler_router.at(bare).ok() {
            Some(m) => m.value,
            None => return Err(RpcErr::not_found(format!("unknown path: {path}"))),
        };
        let result = match slot {
            HandlerSlot::Raw(handler) => CallResult::Once(handler.call_boxed(ctx, input, is_get)),
            HandlerSlot::Erased(handler) => {
                CallResult::Once(handler.call(ctx, path, input, is_get, extensions))
            }
        };
        Ok(result)
    }

    /// Dispatch a subscribe call and return a stream of values.
    pub fn dispatch_subscribe(
        &self,
        ctx: &Ctx,
        path: &str,
        input: &[u8],
    ) -> Result<
        Pin<Box<dyn futures::Stream<Item = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'static>>,
        RpcErr,
    > {
        let path = path.strip_prefix('/').unwrap_or(path);
        for (key, handler) in &self.subscribe_handlers {
            if *key == path {
                return Ok(handler.call(ctx, input));
            }
        }
        Err(RpcErr::not_found(format!("unknown subscribe path: {path}")))
    }

    /// Check whether a subscribe handler exists for the given path.
    ///
    /// This is used by transport layers to decide whether to call
    /// [`dispatch_subscribe`](Self::dispatch_subscribe) vs
    /// [`dispatch`](Self::dispatch). It performs the same linear scan
    /// as `dispatch_subscribe` but returns a boolean — no stream is created.
    pub fn has_subscribe(&self, path: &str) -> bool {
        let path = path.strip_prefix('/').unwrap_or(path);
        self.subscribe_handlers.iter().any(|(key, _)| *key == path)
    }

    /// Convert this router into a boxed erased handler (for multi-router mode).
    ///
    /// The returned handler dispatches through this router's radix tree.
    /// Note: this method is primarily used by `fnrpc-web`'s `AppBuilder`.
    pub fn into_handler(self) -> Box<dyn ErasedHandler<Ctx>> {
        // Implemented via ClosureService to avoid ErasedHandler blanket impl conflicts.
        // ClosureService implements RpcService, which gets auto-converted to ErasedHandler.
        let router = Arc::new(self);
        Box::new(RouterIntoHandler { router })
    }
}

/// RpcRouter implements RpcService for direct use as an ErasedHandler
/// in multi-router mode (e.g., `fnrpc-web`'s `AppBuilder`).
///
/// Uses the last path segment as dispatch key (e.g. `/api/greet` → `greet`),
/// which matches the handler's `KEY` constant. This avoids needing prefix
/// information at this level — prefix stripping is handled by the caller.
impl<Ctx: Send + Sync + 'static> crate::middleware::RpcService<Ctx> for RpcRouter<Ctx> {
    type Response = RpcOutput;
    type Error = RpcErr;

    async fn call(
        &self,
        ctx: &Ctx,
        path: &str,
        input: &[u8],
        is_get: bool,
        _extensions: &mut Extensions,
    ) -> Result<RpcOutput, RpcErr> {
        // Use the last path segment as dispatch key (e.g. "/api/greet" → "greet")
        let dispatch_path = path
            .trim_start_matches('/')
            .split('/')
            .last()
            .unwrap_or(path);
        // Direct handler lookup — same as dispatch() but avoids the extra function call
        let slot = match self.handler_router.at(dispatch_path).ok() {
            Some(m) => m.value,
            None => return Err(RpcErr::not_found(format!("unknown path: {path}"))),
        };
        match slot {
            HandlerSlot::Raw(handler) => handler.call(ctx, input, is_get).await,
            HandlerSlot::Erased(handler) => {
                let mut ext = Extensions::new();
                handler.call(ctx, path, input, is_get, &mut ext).await
            }
        }
    }
}

/// Helper struct for `RpcRouter::into_handler`.
/// Defined in this module so it can access `handler_router`.
/// The `Send + Sync` bounds are satisfied by `Arc<RpcRouter>`.
struct RouterIntoHandler<Ctx: Send + Sync + 'static> {
    router: Arc<RpcRouter<Ctx>>,
}

impl<Ctx: Send + Sync + 'static> crate::middleware::RpcService<Ctx> for RouterIntoHandler<Ctx> {
    type Response = RpcOutput;
    type Error = RpcErr;

    async fn call(
        &self,
        ctx: &Ctx,
        path: &str,
        input: &[u8],
        is_get: bool,
        extensions: &mut Extensions,
    ) -> Result<RpcOutput, RpcErr> {
        // Strip leading slash for handler lookup (keys are bare like "echo", not "/echo")
        let lookup_path = path.strip_prefix('/').unwrap_or(path);
        match self.router.handler_router.at(lookup_path).ok() {
            Some(m) => match m.value {
                HandlerSlot::Raw(handler) => handler.call(ctx, input, is_get).await,
                HandlerSlot::Erased(handler) => {
                    handler.call(ctx, path, input, is_get, extensions).await
                }
            },
            None => Err(RpcErr::not_found(format!("unknown path: {path}"))),
        }
    }
}

// ── RpcRouterBuilder ────────────────────────────────────

/// Builder for an [`RpcRouter`].
///
/// # Middleware
///
/// Middleware layers are applied to each handler at registration time,
/// not wrapped around the entire router. This matches xitca's approach
/// and enables zero-overhead dispatch when no middleware is used.
///
/// **Layer order matters**: Add layers via [`layer`](RpcRouterBuilder::layer)
/// **before** registering handlers via [`route_fn`](RpcRouterBuilder::route_fn).
/// Layers only affect handlers registered after them. LIFO — last added = outermost.
///
/// # Handler storage
///
/// - Without middleware: stored as `HandlerSlot::Raw` → zero `Box::pin` on dispatch.
/// - With middleware: stored as `HandlerSlot::Erased` → one `Box::pin` on dispatch.
pub struct RpcRouterBuilder<Ctx: Send + Sync + 'static, C: CodecPlugin<Ctx> = JsonCodecPlugin> {
    pub(crate) procedures: Vec<ProcedureMeta>,
    /// Mutable router — routes and their (handler + middleware) are inserted during build.
    router: Router<HandlerSlot<Ctx>>,
    /// Shared specta type registry for contract generation.
    #[cfg(feature = "contract-gen")]
    types: specta::Types,
    /// Pending middleware layers to apply to each handler.
    middlewares:
        Vec<Arc<dyn Fn(Box<dyn ErasedHandler<Ctx>>) -> Box<dyn ErasedHandler<Ctx>> + Send + Sync>>,
    /// Subscribe handlers, bound through the codec plugin.
    subscribe_handlers: Vec<(&'static str, Arc<dyn SubscribeFn<Ctx>>)>,
    /// Configuration contributed by build-time plugins.
    plugin_context: PluginContext<Ctx>,
    /// Wire-protocol plugin, monomorphized into handlers at `route_fn` time.
    codec: C,
}

impl<Ctx: Send + Sync + 'static, C: CodecPlugin<Ctx>> RpcRouterBuilder<Ctx, C> {
    /// Build a router whose procedures were discovered at link time via
    /// `#[rpc_query]` / `#[rpc_mutate]` / `#[rpc_subscribe]` inventory
    /// submissions. No-ctx procedures join any router; ctx-bound ones join
    /// only their declared Ctx. Explicit registrations win on duplicates.
    pub fn build_from_registry(self) -> RpcRouter<Ctx> {
        crate::registry::build_from_registry(self)
    }
}

impl<Ctx: Send + Sync + 'static> RpcRouterBuilder<Ctx, JsonCodecPlugin> {
    /// Create an empty router builder with the default JSON codec.
    pub fn new() -> Self {
        #[cfg(feature = "contract-gen")]
        let mut types = specta::Types::default();
        #[cfg(feature = "contract-gen")]
        <crate::error::RpcErr as specta::Type>::definition(&mut types);
        Self {
            procedures: Vec::new(),
            router: Router::new(),
            #[cfg(feature = "contract-gen")]
            types,
            middlewares: Vec::new(),
            subscribe_handlers: Vec::new(),
            plugin_context: PluginContext::default(),
            codec: JsonCodecPlugin,
        }
    }
}

impl<Ctx: Send + Sync + 'static, C: CodecPlugin<Ctx>> RpcRouterBuilder<Ctx, C> {
    /// Replace the wire codec plugin.
    ///
    /// The new codec is monomorphized into every handler registered after this
    /// call. Use a custom implementation to speak protobuf/gRPC, CBOR, or any
    /// other protocol — the response encoding is entirely plugin-controlled.
    pub fn codec<C2: CodecPlugin<Ctx>>(self, codec: C2) -> RpcRouterBuilder<Ctx, C2> {
        RpcRouterBuilder {
            procedures: self.procedures,
            router: self.router,
            #[cfg(feature = "contract-gen")]
            types: self.types,
            middlewares: self.middlewares,
            subscribe_handlers: self.subscribe_handlers,
            plugin_context: self.plugin_context,
            codec,
        }
    }

    /// Register a build-time plugin.
    ///
    /// The plugin's `init` runs once, immediately, and may register client code
    /// generators or middleware layers. Unlike middleware, it never runs per
    /// request.
    #[cfg(feature = "contract-gen")]
    pub fn plugin<P: RpcPlugin<Ctx>>(mut self, plugin: P) -> Self {
        plugin.init(&mut self.plugin_context);
        let contributed = std::mem::take(&mut self.plugin_context.middleware);
        self.middlewares.extend(contributed);
        self
    }

    /// Register a client code generator (e.g. `TsContractGenPlugin`,
    /// `RustContractGenPlugin`). Multiple backends can be registered on one router.
    #[cfg(feature = "contract-gen")]
    pub fn contract_gen<P: ContractGenPlugin>(mut self, plugin: P) -> Self {
        self.plugin_context.contract_gen(plugin);
        self
    }

    /// Register a type for TypeScript contract generation without attaching it to a procedure.
    ///
    /// Normally only types reachable from a procedure's `Input`/`Output` are
    /// exported to `bindings.ts`. Use this to export types the frontend needs
    /// but that no RPC function mentions — e.g. domain types returned by
    /// [`route_raw`](Self::route_raw) / [`route_bytes`](Self::route_bytes)
    /// handlers (which bypass codegen), or shared types the client imports
    /// directly.
    ///
    /// The type's dependencies are registered recursively, as with procedure
    /// types. This has no runtime effect — the registry is only read by
    /// [`generate_ts_client`](crate::gen_ts_client::generate_ts_client).
    ///
    /// # Example
    ///
    /// ```ignore
    /// RpcRouterBuilder::<()>::new()
    ///     .register_type::<Todo>()
    ///     .register_type::<TodoFilter>()
    ///     .route_fn(list_todos)
    ///     .build();
    /// ```
    #[cfg(feature = "contract-gen")]
    pub fn register_type<T: specta::Type>(mut self) -> Self {
        gen_ts_client::register_type::<T>(&mut self.types);
        self
    }

    /// Register a typed RPC function (query or mutate).
    ///
    /// The handler is wrapped with all pending middleware layers before
    /// being inserted into the router.
    pub fn route_fn<H: RpcFn<Ctx> + 'static>(mut self, handler: H) -> Self {
        self.register_fn_in_place(handler);
        self
    }

    /// In-place variant of [`route_fn`](Self::route_fn), used by the
    /// compile-time inventory registry where the builder is behind `&mut`.
    /// Typed variant of [`register_fn_in_place`](Self::register_fn_in_place):
    /// additionally records whether the handler returns a Result ADT and what
    /// its typed error is. Called by the `#[rpc_query]` / `#[rpc_mutate]` macros.
    pub fn register_fn_in_place_typed<H: RpcFn<Ctx> + 'static>(
        &mut self,
        handler: H,
        result_adt: bool,
        error_rust: &'static str,
    ) {
        #[cfg(feature = "contract-gen")]
        {
            let input_dt = <H::Input as specta::Type>::definition(&mut self.types);
            let output_dt = <H::Output as specta::Type>::definition(&mut self.types);
            let (error_ts_ref, ok_ts_ref) = if result_adt {
                (Some(gen_ts_client::resolve_result_err_ref(&output_dt, &self.types)),
                 Some(gen_ts_client::resolve_result_ok_ref(&output_dt, &self.types)))
            } else {
                (None, None)
            };
            self.procedures.push(ProcedureMeta {
                key: H::KEY, kind: H::KIND, method: H::METHOD,
                input: crate::handler::TsTypeInfo {
                    ts_ref: gen_ts_client::resolve_ts_ref(&input_dt, &self.types),
                },
                output: crate::handler::TsTypeInfo {
                    ts_ref: gen_ts_client::resolve_ts_ref(&output_dt, &self.types),
                },
                input_rust: std::any::type_name::<H::Input>(),
                output_rust: std::any::type_name::<H::Output>(),
                result_adt, error_rust, error_ts_ref, ok_ts_ref,
            });
        }
        #[cfg(not(feature = "contract-gen"))]
        self.procedures.push(ProcedureMeta {
            key: H::KEY, kind: H::KIND, method: H::METHOD,
            input_rust: std::any::type_name::<H::Input>(),
            output_rust: std::any::type_name::<H::Output>(),
            result_adt, error_rust,
        });
        let codec_handler = self.codec.bind(handler);
        self.register_bound_handler(H::KEY, H::KIND, H::METHOD, codec_handler);
    }

    pub fn register_fn_in_place<H: RpcFn<Ctx> + 'static>(&mut self, handler: H) {
        #[cfg(feature = "contract-gen")]
        {
            let input_dt = <H::Input as specta::Type>::definition(&mut self.types);
            let output_dt = <H::Output as specta::Type>::definition(&mut self.types);
            self.procedures.push(ProcedureMeta {
                key: H::KEY,
                kind: H::KIND,
                method: H::METHOD,
                input: crate::handler::TsTypeInfo {
                    ts_ref: gen_ts_client::resolve_ts_ref(&input_dt, &self.types),
                },
                output: crate::handler::TsTypeInfo {
                    ts_ref: gen_ts_client::resolve_ts_ref(&output_dt, &self.types),
                },
                input_rust: std::any::type_name::<H::Input>(),
                output_rust: std::any::type_name::<H::Output>(),
                result_adt: false,
                error_rust: std::any::type_name::<crate::error::RpcErr>(),
                error_ts_ref: None, ok_ts_ref: None,
            });
        }
        #[cfg(not(feature = "contract-gen"))]
        self.procedures.push(ProcedureMeta {
            key: H::KEY,
            kind: H::KIND,
            method: H::METHOD,
            input_rust: std::any::type_name::<H::Input>(),
            output_rust: std::any::type_name::<H::Output>(),
        });

        // The codec plugin binds the concrete handler into an object-safe
        // HandlerFn once, here — while H's Input/Output types are still known.
        // Request-time dispatch stays inside that monomorphized codec.
        let codec_handler = self.codec.bind(handler);
        self.register_bound_handler(H::KEY, H::KIND, H::METHOD, codec_handler);
    }

    /// Insert an already-codec-bound handler. Codec plugins with extra trait
    /// requirements (e.g. protobuf `Message`) use this to register handlers
    /// that cannot go through `CodecPlugin::bind`'s serde-only bound.
    pub fn register_bound_handler(
        &mut self,
        key: &'static str,
        _kind: &'static str,
        _method: &'static str,
        codec_handler: Box<dyn HandlerFn<Ctx>>,
    ) {
        struct CodecService<Ctx: Send + Sync + 'static>(Box<dyn HandlerFn<Ctx>>);
        impl<Ctx: Send + Sync + 'static> crate::middleware::RpcService<Ctx> for CodecService<Ctx> {
            type Response = RpcOutput;
            type Error = RpcErr;

            async fn call(
                &self,
                ctx: &Ctx,
                _path: &str,
                input: &[u8],
                is_get: bool,
                _extensions: &mut Extensions,
            ) -> Result<RpcOutput, RpcErr> {
                self.0.call(ctx, input, is_get).await
            }
        }

        if self.middlewares.is_empty() {
            let raw_handler = Arc::new(Handler::Rpc { f: codec_handler });
            self.router
                .insert(key.to_string(), HandlerSlot::Raw(raw_handler))
                .unwrap();
        } else {
            let mut handler: Box<dyn ErasedHandler<Ctx>> = Box::new(CodecService(codec_handler));
            for mw in self.middlewares.iter().rev() {
                handler = mw(handler);
            }
            self.router
                .insert(key.to_string(), HandlerSlot::Erased(Arc::from(handler)))
                .unwrap();
        }
    }

    /// Register a bytes handler.
    pub fn route_bytes<F: crate::handler::RawRpcFn<Ctx> + 'static>(mut self, handler: F) -> Self {
        struct BytesHandler<Ctx, F: crate::handler::RawRpcFn<Ctx>>(F, PhantomData<Ctx>);
        impl<Ctx: Send + Sync + 'static, F: crate::handler::RawRpcFn<Ctx>> BytesHandlerFn<Ctx>
            for BytesHandler<Ctx, F>
        {
            fn call<'a>(
                &'a self,
                ctx: &'a Ctx,
                input: &'a [u8],
            ) -> Pin<Box<dyn Future<Output = Result<Cow<'static, [u8]>, RpcErr>> + Send + 'a>>
            {
                // Forward `F::exec`'s already-boxed future directly instead of
                // wrapping it in a second `Box::pin`. `RawRpcFn::exec` (the macro)
                // returns `Pin<Box<dyn Future>>`, so this is the single future box
                // on the route_bytes path. This drops the double-box from 2 to 1
                // block/op (dhat-verified).
                F::exec(ctx, input)
            }
        }
        impl<Ctx: Send + Sync + 'static, F: crate::handler::RawRpcFn<Ctx>>
            crate::middleware::RpcService<Ctx> for BytesHandler<Ctx, F>
        {
            type Response = RpcOutput;
            type Error = RpcErr;

            async fn call(
                &self,
                ctx: &Ctx,
                _path: &str,
                input: &[u8],
                _is_get: bool,
                _extensions: &mut Extensions,
            ) -> Result<RpcOutput, RpcErr> {
                let result = F::exec(ctx, input).await?;
                Ok(RpcOutput {
                    data: result,
                    http: None,
                })
            }
        }

        let bytes_handler = BytesHandler(handler, PhantomData);

        if self.middlewares.is_empty() {
            let raw_handler = Arc::new(Handler::Bytes(Box::new(bytes_handler)));
            self.router
                .insert(F::KEY.to_string(), HandlerSlot::Raw(raw_handler))
                .unwrap();
        } else {
            let mut handler: Box<dyn ErasedHandler<Ctx>> = Box::new(bytes_handler);
            for mw in self.middlewares.iter().rev() {
                handler = mw(handler);
            }
            self.router
                .insert(F::KEY.to_string(), HandlerSlot::Erased(Arc::from(handler)))
                .unwrap();
        }
        self
    }

    /// Register a raw handler that returns [`RpcOutput`].
    ///
    /// Unlike [`route_bytes`](Self::route_bytes), this handler may set an
    /// explicit HTTP status code and/or response headers via
    /// [`RpcOutput::http`](crate::output::RpcOutput::http). Raw handlers bypass
    /// serde and codegen (not included in `bindings.ts`).
    ///
    /// # Example
    ///
    /// ```ignore
    /// #[fnrpc::rpc_bytes]
    /// fn custom(ctx: &(), input: &[u8]) -> Result<fnrpc::output::RpcOutput, fnrpc::error::RpcErr> {
    ///     Ok(fnrpc::output::RpcOutput::ok(b"created".to_vec())
    ///         .with_status(http::StatusCode::CREATED)
    ///         .header("x-test", "1"))
    /// }
    /// ```
    pub fn route_raw<F: crate::handler::RpcOutputFn<Ctx> + 'static>(mut self, handler: F) -> Self {
        struct OutputHandler<Ctx, F: crate::handler::RpcOutputFn<Ctx>>(F, PhantomData<Ctx>);
        impl<Ctx: Send + Sync + 'static, F: crate::handler::RpcOutputFn<Ctx>>
            RpcOutputHandlerFn<Ctx> for OutputHandler<Ctx, F>
        {
            fn call<'a>(
                &'a self,
                ctx: &'a Ctx,
                input: &'a [u8],
            ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>> {
                Box::pin(async move { F::exec(ctx, input).await })
            }
        }
        impl<Ctx: Send + Sync + 'static, F: crate::handler::RpcOutputFn<Ctx>>
            crate::middleware::RpcService<Ctx> for OutputHandler<Ctx, F>
        {
            type Response = RpcOutput;
            type Error = RpcErr;

            async fn call(
                &self,
                ctx: &Ctx,
                _path: &str,
                input: &[u8],
                _is_get: bool,
                _extensions: &mut Extensions,
            ) -> Result<RpcOutput, RpcErr> {
                F::exec(ctx, input).await
            }
        }

        let output_handler = OutputHandler(handler, PhantomData);

        if self.middlewares.is_empty() {
            let raw_handler = Arc::new(Handler::RpcOutput(Box::new(output_handler)));
            self.router
                .insert(F::KEY.to_string(), HandlerSlot::Raw(raw_handler))
                .unwrap();
        } else {
            let mut handler: Box<dyn ErasedHandler<Ctx>> = Box::new(output_handler);
            for mw in self.middlewares.iter().rev() {
                handler = mw(handler);
            }
            self.router
                .insert(F::KEY.to_string(), HandlerSlot::Erased(Arc::from(handler)))
                .unwrap();
        }
        self
    }
    pub fn subscribe<H: crate::handler::RpcSubscribe<Ctx> + 'static>(mut self, handler: H) -> Self {
        self.register_subscribe_in_place(handler);
        self
    }

    /// In-place variant of [`subscribe`](Self::subscribe) for the inventory
    /// registry, where the builder is behind `&mut`.
    pub fn register_subscribe_in_place<H: crate::handler::RpcSubscribe<Ctx> + 'static>(
        &mut self,
        handler: H,
    ) {
        // Register input/output types into the shared registry so they get
        // emitted as `export type ...` definitions (subscribe handlers were
        // previously skipped, leaving a dangling reference in `Procedures`).
        #[cfg(feature = "contract-gen")]
        {
            let input_dt = <H::Input as specta::Type>::definition(&mut self.types);
            let output_dt = <H::Output as specta::Type>::definition(&mut self.types);
            self.procedures.push(ProcedureMeta {
                key: H::KEY,
                kind: "subscribe",
                method: H::METHOD,
                input: crate::handler::TsTypeInfo {
                    ts_ref: gen_ts_client::resolve_ts_ref(&input_dt, &self.types),
                },
                output: crate::handler::TsTypeInfo {
                    ts_ref: gen_ts_client::resolve_ts_ref(&output_dt, &self.types),
                },
                input_rust: std::any::type_name::<H::Input>(),
                output_rust: std::any::type_name::<H::Output>(),
                result_adt: false,
                error_rust: std::any::type_name::<crate::error::RpcErr>(),
                error_ts_ref: None, ok_ts_ref: None,
            });
        }
        #[cfg(not(feature = "contract-gen"))]
        self.procedures.push(ProcedureMeta {
            key: H::KEY,
            kind: "subscribe",
            method: H::METHOD,
            input_rust: std::any::type_name::<H::Input>(),
            output_rust: std::any::type_name::<H::Output>(),
        });
        // The same codec plugin that owns unary wire format also binds
        // subscriptions, so a custom protocol covers every procedure kind.
        let sub_handler = self.codec.bind_subscribe(handler);
        self.subscribe_handlers
            .push((H::KEY, Arc::from(sub_handler)));
    }

    /// Attach a middleware layer.
    ///
    /// The layer is recorded and applied to all subsequently registered
    /// handlers at `route_fn` / `route_bytes` time. Layers applied **before**
    /// `route_fn` affect that handler; layers applied after do not.
    ///
    /// Layers are applied LIFO — the last layer added becomes the outermost.
    ///
    /// # Note
    ///
    /// The inner type is `Box<dyn ErasedHandler<Ctx>>`. Any [`RpcLayer`] whose
    /// inner and outer types are `RpcService<Ctx, Response = (Cow, bool), Error = RpcErr>`
    /// can be used. Most built-in layers (e.g. [`HookLayer`](crate::middlewares::hook::HookLayer))
    /// satisfy this automatically.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use fnrpc::middlewares::hook::HookLayer;
    ///
    /// RpcRouterBuilder::<()>::new()
    ///     .layer(HookLayer::new().before(|_ctx, _path, input, _is_get| Ok(input)))
    ///     .route_fn(health)
    ///     .build();
    /// ```
    pub fn layer<L>(mut self, layer: L) -> Self
    where
        L: RpcLayer<Ctx, Box<dyn ErasedHandler<Ctx>>> + 'static,
        L::Service: crate::middleware::RpcService<Ctx, Response = RpcOutput, Error = RpcErr>
            + Send
            + Sync
            + 'static,
    {
        self.middlewares.push(Arc::new(move |handler| {
            let wrapped: L::Service = layer.layer(handler);
            Box::new(wrapped) as Box<dyn ErasedHandler<Ctx>>
        }));
        self
    }

    /// Attach a closure-based middleware layer.
    ///
    /// The closure receives `(&Box<dyn ErasedHandler<Ctx>>, &Ctx, &str, &[u8], bool, &mut Extensions)`
    /// and returns `Pin<Box<dyn Future<...>>>`.
    /// Call `handler.call(ctx, path, input, is_get, extensions).await` to delegate.
    pub fn layer_fn<F>(mut self, func: F) -> Self
    where
        F: for<'a> Fn(
                &'a Box<dyn ErasedHandler<Ctx>>,
                &'a Ctx,
                &'a str,
                &'a [u8],
                bool,
                &'a mut Extensions,
            )
                -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>>
            + Clone
            + Send
            + Sync
            + 'static,
    {
        self.middlewares.push(Arc::new(move |handler| {
            let handler = Arc::new(handler);
            Box::new(ClosureMw {
                handler,
                func: func.clone(),
            }) as Box<dyn ErasedHandler<Ctx>>
        }));
        self
    }

    /// Finalize and produce a [`RpcRouter`].
    pub fn build(self) -> RpcRouter<Ctx> {
        let protocol = self.codec.name();
        RpcRouter {
            procedures: self.procedures,
            handler_router: Arc::new(self.router),
            subscribe_handlers: self.subscribe_handlers,
            #[cfg(feature = "contract-gen")]
            types: self.types,
            #[cfg(feature = "contract-gen")]
            contract_gen: self.plugin_context.contract_gen,
            protocol,
        }
    }
}

impl<Ctx: Send + Sync + 'static> Default for RpcRouterBuilder<Ctx, JsonCodecPlugin> {
    fn default() -> Self {
        Self::new()
    }
}

/// Middleware wrapper for `layer_fn`.
struct ClosureMw<Ctx: Send + Sync + 'static, F> {
    handler: Arc<Box<dyn ErasedHandler<Ctx>>>,
    func: F,
}

impl<Ctx: Send + Sync + 'static, F> crate::middleware::RpcService<Ctx> for ClosureMw<Ctx, F>
where
    F: for<'a> Fn(
            &'a Box<dyn ErasedHandler<Ctx>>,
            &'a Ctx,
            &'a str,
            &'a [u8],
            bool,
            &'a mut Extensions,
        ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>>
        + Send
        + Sync,
{
    type Response = RpcOutput;
    type Error = RpcErr;

    async fn call(
        &self,
        ctx: &Ctx,
        path: &str,
        input: &[u8],
        is_get: bool,
        extensions: &mut Extensions,
    ) -> Result<RpcOutput, RpcErr> {
        (self.func)(&self.handler, ctx, path, input, is_get, extensions).await
    }
}

impl<Ctx: Send + Sync + 'static, F: Clone> Clone for ClosureMw<Ctx, F> {
    fn clone(&self) -> Self {
        Self {
            handler: Arc::clone(&self.handler),
            func: self.func.clone(),
        }
    }
}
