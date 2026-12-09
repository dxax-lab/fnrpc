//! Proc macros for fnrpc.
//!
//! These attributes transform plain Rust functions into typed RPC handlers
//! that are registered with [`RpcRouter`](fnrpc::router::RpcRouter).

mod bytes_handler;
mod func;
mod params;
mod raw_handler;
mod rpc_error;
mod rpc_status_code;
mod state;
mod subscribe;

use proc_macro::TokenStream;

/// Register an async function as a query RPC.
///
/// The function becomes a `RpcFn<Ctx>`- and `TypedHandler<Ctx>`-implementing
/// struct with `METHOD = "GET"`.
///
/// # Attribute arguments
///
/// ```ignore
/// #[rpc_query]                     // method = "get" (default), key = fn name
/// #[rpc_query("post")]             // method = "post",  key = fn name
/// #[rpc_query("get", "my_health")] // method = "get",   key = "my_health"
/// ```
///
/// - First positional: HTTP method (`"get"`, `"post"`, etc.). Default: `"get"`.
/// - Second positional: route key (procedure name in the router). Default: function name.
///
/// # Function parameters
///
/// - First `&Ctx` param → context type; omit for `Ctx = ()`.
/// - Remaining params → single input type or tuple (multi-param).
///
/// # Return type
///
/// - `Result<T, RpcErr>` → `T` is output, error forwarded as-is.
/// - `Result<T, E>` (non-RpcErr) → `E` wrapped in `RpcErr::internal`.
/// - `T` (no Result) → wrapped in `Ok(T)`.
///
/// # Examples
///
/// The shortest way — no input, trivial return:
///
/// ```ignore
/// #[rpc_query]
/// async fn health_check() -> &'static str {
///     "ok"
/// }
/// ```
///
/// Custom key:
///
/// ```ignore
/// #[rpc_query("get", "health")]
/// async fn health_check() -> &'static str {
///     "ok"
/// }
/// RpcRouterBuilder::<()>::new().at(health_check).build();
/// ```
///
/// 64-bit integers (`u64`/`i64`) in parameters or return values are
/// automatically serialized as BigInt on the JavaScript side:
///
/// ```ignore
/// #[rpc_query]
/// async fn fib(n: u64) -> u64 {
///     // ...
/// }
/// ```
///
/// Plain error message — any non-`RpcErr` error is wrapped in
/// [`RpcErr::internal`](fnrpc::error::RpcErr::internal) via `.to_string()`:
///
/// ```ignore
/// #[rpc_query]
/// async fn divide(a: i32, b: i32) -> Result<i32, String> {
///     if b == 0 {
///         return Err("division by zero".into());
///     }
///     Ok(a / b)
/// }
/// ```
///
/// Custom error code — return `Result<T, RpcErr>` with a convenience
/// constructor like [`RpcErr::bad_request`](fnrpc::error::RpcErr::bad_request):
///
/// ```ignore
/// #[rpc_query]
/// async fn divide2(a: i32, b: i32) -> Result<i32, RpcErr> {
///     if b == 0 {
///         return Err(RpcErr::bad_request("cannot divide by zero"));
///     }
///     Ok(a / b)
/// }
/// ```
///
/// Multiple parameters — the macro wraps them into a tuple input type:
///
/// ```ignore
/// #[rpc_query]
/// async fn add(a: i64, b: i64) -> i64 {
///     a + b
/// }
/// ```
///
/// Shared context (`&Ctx`) — access app state:
///
/// ```ignore
/// #[rpc_query]
/// async fn count_users(db: &Database) -> u64 {
///     db.users().await.len() as u64
/// }
/// ```
///
/// The expanded form is equivalent to writing the impl yourself:
///
/// ```ignore
/// struct health_check;
///
/// impl<T: Send + Sync + 'static> RpcFn<T> for health_check {
///     type Input = ();
///     type Output = &'static str;
///     const NAME: &'static str = "health_check";
///     fn exec(_ctx: &T, _input: ()) -> Result<Self::Output, RpcErr> {
///         Ok("ok")
///     }
/// }
///
/// impl<T: Send + Sync + 'static> TypedHandler<T> for health_check {
///     fn path() -> &'static str { "health_check" }
///     fn method() -> &'static str { "get" }
/// }
/// ```
/// Register an async function as an RPC procedure (default HTTP POST).
///
/// There is no query/mutate split: one procedure is one thing. The client
/// decides whether to use it as a query or mutation (e.g. TanStack hooks).
/// Use `#[rpc(method = "get")]` for GET semantics.
#[proc_macro_attribute]
pub fn rpc(attr: TokenStream, item: TokenStream) -> TokenStream {
    // One macro, two code-generation paths: the return type decides.
    // `Stream<Item = T>` in the return type means a stream procedure — Rust's
    // `RpcFn::Output: Serialize` makes "stream but unary" impossible, so this
    // is unambiguous (same approach as oRPC/Effect RPC).
    let item2 = proc_macro2::TokenStream::from(item.clone());
    let is_stream = match syn::parse2::<syn::ItemFn>(item2.clone()) {
        Ok(f) => subscribe::is_stream_return(&f.sig.output),
        Err(_) => false,
    };
    if is_stream {
        subscribe::rpc_subscribe_impl(attr, item2.into())
    } else {
        func::rpc_fn_impl(attr, item)
    }
}

#[proc_macro_attribute]
pub fn rpc_query(attr: TokenStream, item: TokenStream) -> TokenStream {
    func::rpc_fn_impl(attr, item)
}

/// Register an async function as a mutate RPC.
///
/// Same semantics as [`rpc_query`], but:
/// - Default HTTP method: `"post"`.
///
/// # Attribute arguments
///
/// ```ignore
/// #[rpc_mutate]                    // method = "post" (default), path = fn name
/// #[rpc_mutate("get")]             // method = "get",  path = fn name
/// #[rpc_mutate("post", "create")]  // method = "post", path = "create"
/// ```
///
/// See [`rpc_query`] for examples — all apply identically.
#[proc_macro_attribute]
pub fn rpc_mutate(attr: TokenStream, item: TokenStream) -> TokenStream {
    func::rpc_fn_impl(attr, item)
}

/// Register a sync function returning a `Stream` as a subscribe RPC.
///
/// Deprecated alias: `#[rpc]` detects `impl Stream<Item = T>` in the return
/// type and dispatches to the same code path.
///
/// The function must be `fn` (not `async fn`) and may return any type that
/// implements [`futures::Stream`] — most commonly written as
/// `impl futures::Stream<Item = T>`.
///
/// The macro wraps the return value with `Box::pin(...)` and maps items to
/// `Result<T, RpcErr>`, so the caller sees a
/// `Pin<Box<dyn Stream<Item = Result<T, RpcErr>> + Send + '_>>`.
///
/// # Attribute arguments
///
/// ```ignore
/// #[rpc_subscribe]                    // method = "get" (default), path = fn name
/// #[rpc_subscribe("post")]            // method = "post",          path = fn name
/// #[rpc_subscribe("get", "events")]   // method = "get",           path = "events"
/// ```
///
/// - First positional: HTTP method (`"get"`, `"post"`). Default: `"get"`.
/// - Second positional: route path. Default: function name.
///
/// # Examples
///
/// The shortest way — return `impl Stream`:
///
/// ```ignore
/// #[rpc_subscribe]
/// pub fn tick(interval_ms: u64) -> impl futures::Stream<Item = u64> {
///     futures::stream::unfold(0u64, move |count| async move {
///         tokio::time::sleep(tokio::time::Duration::from_millis(interval_ms));
///         Some((count, count + 1))
///     })
/// }
/// ```
///
/// 64-bit integers (`u64`/`i64`) in parameters or return values are
/// automatically serialized as BigInt on the JavaScript side — no
/// special handling needed.
///
/// POST method — input comes via request body instead of query params:
///
/// ```ignore
/// #[rpc_subscribe("post")]
/// fn echo_stream(prefix: String) -> impl futures::Stream<Item = String> {
///     futures::stream::unfold(0u32, move |count| {
///         let prefix = prefix.clone();
///         async move {
///             tokio::time::sleep(Duration::from_secs(1));
///             Some((format!("{prefix} #{count}"), count + 1))
///         }
///     })
/// }
/// ```
///
/// Or with a plain error message (stream item is `Result<T, String>`):
///
/// The macro wraps the error via `.to_string()` into
/// [`RpcErr::internal`](fnrpc::error::RpcErr::internal) — the error code is
/// always `INTERNAL_SERVER_ERROR`. For precise error codes and structured
/// payloads, use `Result<T, RpcErr>` as the item type.
///
/// ```ignore
/// #[rpc_subscribe]
/// fn subscribe(name: String) -> impl futures::Stream<Item = Result<String, String>> {
///     futures::stream::unfold(0u32, move |count| async move {
///         tokio::time::sleep(Duration::from_secs(1));
///         Some((Ok(format!("hello #{count}")), count + 1))
///     })
/// }
/// ```
///
/// The expanded form is equivalent to writing the `Pin<Box<dyn ...>>` yourself:
///
/// ```ignore
/// #[rpc_subscribe]
/// fn watch_user(id: String) -> Pin<Box<dyn futures::Stream<Item = Result<String, RpcErr>> + Send + '_>> {
///     // ... Box::pin(stream.map(Ok))
/// }
/// ```
#[proc_macro_attribute]
pub fn rpc_subscribe(attr: TokenStream, item: TokenStream) -> TokenStream {
    subscribe::rpc_subscribe_impl(attr, item)
}

/// Register a function as a bytes handler (zero serialization overhead).
///
/// Unlike [`rpc_query`] and [`rpc_mutate`], this does NOT use JSON
/// serialization — the function receives raw `&[u8]` and returns `Vec<u8>`.
///
/// # Attribute arguments
///
/// ```ignore
/// #[rpc_bytes]              // key = function name
/// #[rpc_bytes("my_key")]    // key = "my_key"
/// ```
///
/// # Example
///
/// ```ignore
/// #[fnrpc::rpc_bytes]
/// fn ping(input: &[u8]) -> Vec<u8> {
///     b"pong".to_vec()
/// }
/// ```
#[proc_macro_attribute]
pub fn rpc_bytes(attr: TokenStream, item: TokenStream) -> TokenStream {
    bytes_handler::rpc_bytes_impl(attr, item)
}

/// Register a function as a raw handler returning [`RpcOutput`].
///
/// Like [`rpc_bytes`], this bypasses JSON serialization and contract generation (not
/// included in `bindings.ts`). The difference: the function returns
/// [`RpcOutput`](fnrpc::output::RpcOutput), so it may set an explicit HTTP
/// status code and/or response headers via [`RpcOutput::http`].
///
/// The function receives raw `&[u8]` and must return `RpcOutput` (or
/// `Result<RpcOutput, RpcErr>`).
///
/// # Attribute arguments
///
/// ```ignore
/// #[rpc_raw]              // key = function name
/// #[rpc_raw("my_key")]    // key = "my_key"
/// ```
///
/// # Example
///
/// ```ignore
/// #[fnrpc::rpc_raw]
/// fn created(input: &[u8]) -> fnrpc::output::RpcOutput {
///     fnrpc::output::RpcOutput::ok(b"created".to_vec())
///         .with_status(http::StatusCode::CREATED)
///         .header("x-fnrpc", "1")
/// }
/// ```
///
/// Register with [`route_raw`](fnrpc::router::RpcRouterBuilder::route_raw)
/// instead of `route_bytes`.
#[proc_macro_attribute]
pub fn rpc_raw(attr: TokenStream, item: TokenStream) -> TokenStream {
    raw_handler::rpc_raw_impl(attr, item)
}

/// Derive `BorrowState<T>` for fields marked `#[borrow]`.
///
/// ```ignore
/// #[derive(fnrpc::State, Clone)]
/// struct AppState {
///     #[borrow]
///     db: Arc<Db>,
///     #[borrow]
///     config: Config,
/// }
/// ```
#[proc_macro_derive(State, attributes(borrow))]
pub fn derive_state(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as syn::DeriveInput);
    match state::state(input) {
        Ok(ts) => ts.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

/// Build an `RpcRouter<Ctx>` from all compile-time registered procedures.
///
/// ```ignore
/// // No context:
/// let router = fnrpc::router!();
/// // With a context type:
/// let router = fnrpc::router!(MyCtx);
/// // With middleware layers (expressions, applied in order) and plugins:
/// let router = fnrpc::router!(MyCtx,
///     layer: [TracingLayer, HookLayer::new()],
///     contract_gen = MyContractGenPlugin,
///     plugin = MyBuildTimePlugin,
/// );
/// // A custom codec works with inventory auto-registration through the
/// // object-safe erased adapter path (see codec/erased.rs).
/// ```
///
/// Equivalent to `RpcRouterBuilder::<Ctx>::new().build_from_registry()` plus
/// the selected plugin registrations. The Ctx type is written once, at the
/// call site; inventory-registered procedures are collected automatically.
#[proc_macro]
pub fn router(input: TokenStream) -> TokenStream {
    match syn::parse::<RouterInput>(input) {
        Ok(parsed) => parsed.expand().into(),
        Err(e) => e.to_compile_error().into(),
    }
}

struct RouterInput {
    ctx: syn::Type,
    codecs: Vec<syn::Type>,
    contract_gens: Vec<syn::Type>,
    plugins: Vec<syn::Type>,
    /// Middleware layer expressions, applied in the order written.
    layers: Vec<syn::Expr>,
}

impl syn::parse::Parse for RouterInput {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let ctx = if input.is_empty() {
            syn::parse_quote! { crate::__FnrpcCtx }
        } else {
            input.parse::<syn::Type>()?
        };
        let mut out = Self {
            ctx,
            codecs: Vec::new(),
            contract_gens: Vec::new(),
            plugins: Vec::new(),
            layers: Vec::new(),
        };
        while !input.is_empty() {
            input.parse::<syn::Token![,]>()?;
            if input.is_empty() {
                break;
            }
            let kind: syn::Ident = input.parse()?;
            if kind == "layer" {
                // layer: [expr, expr, ...]
                input.parse::<syn::Token![:]>()?;
                let content;
                syn::bracketed!(content in input);
                let exprs = content.parse_terminated(syn::Expr::parse, syn::Token![,])?;
                out.layers.extend(exprs);
                continue;
            }
            input.parse::<syn::Token![=]>()?;
            let ty: syn::Type = input.parse()?;
            match kind.to_string().as_str() {
                "codec" => {
                    return Err(syn::Error::new_spanned(
                        kind,
                        "codec = ... is not supported in router!(); use fnrpc::set_codec!(MyCodec) at crate root instead",
                    ));
                }
                "contract_gen" => out.contract_gens.push(ty),
                "plugin" => out.plugins.push(ty),
                other => {
                    return Err(syn::Error::new_spanned(
                        kind,
                        format!(
                            "unknown router plugin kind `{other}`; expected codec, contract_gen or plugin"
                        ),
                    ));
                }
            }
        }
        Ok(out)
    }
}

impl RouterInput {
    fn expand(&self) -> proc_macro2::TokenStream {
        let ctx = &self.ctx;
        let codecs = &self.codecs;
        let contract_gens = &self.contract_gens;
        let plugins = &self.plugins;
        let layers = &self.layers;
        quote::quote! {
            {
                let mut builder = fnrpc::router::RpcRouterBuilder::<#ctx, crate::__FnrpcCodec>::new();
                #(let builder = builder.contract_gen(<#contract_gens as ::core::default::Default>::default());)*
                #(let builder = builder.plugin(<#plugins as ::core::default::Default>::default());)*
                #(let builder = builder.layer(#layers);)*
                builder.build_from_registry()
            }
        }
    }
}

/// Declare the single application-wide context type for fnrpc.
///
/// ```ignore
/// fnrpc::define_ctx!(MyCtx);
///
/// #[fnrpc::rpc_query]  // register fn knows Ctx = MyCtx
/// async fn hello(name: String) -> String { ... }
///
/// let router = fnrpc::router!();  // builds RpcRouter<MyCtx>
/// ```
///
/// Expands to `pub type __FnrpcCtx = MyCtx;` in the calling module. Attribute
/// macros reference this fixed path so the Ctx is known at handler-definition
/// time — "as early as possible" — and no `()` hardcoding is needed.
#[proc_macro]
pub fn define_ctx(input: TokenStream) -> TokenStream {
    let ctx: syn::Type = if input.is_empty() {
        syn::parse_quote! { () }
    } else {
        match syn::parse::<syn::Type>(input) {
            Ok(t) => t,
            Err(e) => return e.to_compile_error().into(),
        }
    };
    quote::quote! {
        /// The application-wide fnrpc context type.
        #[allow(non_camel_case_types)]
        pub type __FnrpcCtx = #ctx;
    }
    .into()
}

/// Derive [`RpcError`](fnrpc::error::RpcError) for a typed error.
///
/// By default `code()` is the Rust type name and `data()` is the serialized
/// error. Override with `#[rpc_error(code = "MY_CODE")]`.
/// Declare the application-wide codec type for every `#[rpc]` procedure.
///
/// Expands to `pub type __FnrpcCodec = MyCodec;` in the calling module.
/// Attribute macros reference this fixed path so the wire codec is known at
/// type-check time; like `define_ctx!`, placement does not matter as long as
/// it is at crate root.
#[proc_macro]
pub fn set_codec(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let codec: syn::Type = match syn::parse(input) {
        Ok(t) => t,
        Err(e) => return e.to_compile_error().into(),
    };
    quote::quote! {
        /// The application-wide fnrpc wire codec type.
        #[allow(non_camel_case_types)]
        pub type __FnrpcCodec = #codec;
    }
    .into()
}

#[proc_macro_derive(RpcError, attributes(rpc_error))]
pub fn derive_rpc_error(item: TokenStream) -> TokenStream {
    rpc_error::derive_rpc_error(item)
}

/// Derive `From<MyEnum> for RpcStatusCode` for a user-defined error-code enum.
///
/// Unit variants map to `RpcStatusCode::Custom("VariantName")`; use
/// `#[rpc_status("CODE")]` on a variant to map it to a standard or custom code.
#[proc_macro_derive(RpcStatusCode, attributes(rpc_status))]
pub fn derive_rpc_status_code(item: TokenStream) -> TokenStream {
    rpc_status_code::derive_rpc_status_code(item)
}
