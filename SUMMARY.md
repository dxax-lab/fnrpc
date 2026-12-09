# fnrpc Architecture Reference

> This document describes the current architecture after the codec-plugin / contract-gen refactor.
> Last updated: 2026-12-09

## Core crate (`fnrpc`)

### Modules

| Module | Contents |
|---|---|
| `middleware.rs` | `RpcService`, `RpcLayer`, `PipelineT`, `AsyncFnMiddleware`, `ServiceExt`, `NextExt`, `ClosureService` |
| `middlewares/` | Built-in middleware: `hook::HookLayer`, `tracing::TracingLayer` (feature = "tracing") |
| `router.rs` | `RpcRouter<Ctx>`, `RpcRouterBuilder<Ctx>`, `ErasedHandler<Ctx>`, `HandlerSlot<Ctx>` |
| `handler/` | `RpcFn<Ctx>`, `RpcSubscribe<Ctx>`, `RawRpcFn<Ctx>`, `Handler<Ctx>`, `HandlerFn<Ctx>`, `SubscribeFn<Ctx>` |
| `direct.rs` | `RpcFnDirect`, `RpcSubscribeDirect` — in-process direct-call helpers (feature `bigint-schema`) |
| `error.rs` | `RpcErr` |
| `output.rs` | `RpcOutput { data, http: Option<HttpInfo> }` — transport-neutral RPC output |
| `codec/mod.rs` | `RpcStatusCodec`, `CodecPlugin<Ctx>` traits + default `JsonCodecPlugin` / `JsonCodec` |
| `codec/json.rs` | Default bare-JSON codec (`bytes ↔ T`) |
| `codec/schema.rs` | BigInt schema reflection (feature `bigint-schema`) |
| (moved out) | Contract generation now lives in opt-in `fnrpc-contract` crate |
| `fnrpc-ws/src/protocol.rs` | `WsRequest`/`WsResponse` — transport-neutral WS messages |

### Middleware system

Key trait:
```rust
pub trait RpcService<Ctx> {
    type Response;  // = (Cow<'static, [u8]>, bool)
    type Error;     // = RpcErr
    fn call<'a>(&'a self, ctx: &'a Ctx, path: &'a str, input: &'a [u8],
                is_get: bool, extensions: &'a mut Extensions)
        -> impl Future<Output = Result<Self::Response, Self::Error>> + 'a;
}
```

- RPIT-based — no `#[async_trait]`, no hidden `Box::pin` in monomorphized chain
- `&[u8]` instead of `Value` — zero serde overhead in middleware chain
- Generic over `S` — entire middleware chain monomorphized at compile time

Layer ordering: **LIFO** — last `.layer()` added = outermost.

### RpcRouter

```rust
// Preferred: inventory auto-registration + middleware layers.
let router = fnrpc::router!(Ctx, layer: [HookLayer::new()...]);

// Explicit form (escape hatch for multiple routers / test isolation):
RpcRouterBuilder::<Ctx>::new()
    .route_fn(__fnrpc_my_query_struct)   // hidden RpcFn implementor
    .route_bytes(my_raw)                 // raw bytes handler
    .layer(HookLayer::new()...)          // middleware (applied to handlers registered AFTER this)
    .build()                             // returns RpcRouter<Ctx>
```

- **Two-phase routing**: middleware is applied to each handler at `route_fn` time (not wrapped around the whole router). This matches xitca's approach.
- **Zero `Box::pin` without middleware**: handlers are stored as `Arc<Handler<Ctx>>` directly, called via `Handler::call` with no indirection.
- **One `Box::pin` with middleware**: handlers are type-erased to `Box<dyn ErasedHandler>`, called via vtable dispatch — one `Box::pin` at the dispatch boundary.
- **LIFO layer order**: last `.layer()` added = outermost middleware.
- **Layer order matters**: add layers before registering handlers. Layers only affect handlers registered after them.
- `router.dispatch(ctx, path, input, is_get)` — calls through middleware chain
- `router.dispatch_subscribe(ctx, path, input)` — returns a stream for subscribe handlers
- `router.procedures()` — metadata for contract generation
- Contract generation is done in a `gen-fnrpc` binary via `fnrpc_contract` (see Opt-in surface crates below)

Builder methods:
- `builder.route_fn(handler)` — register typed RPC function
- `builder.route_bytes(handler)` — register raw bytes handler
- `builder.subscribe(handler)` — register subscribe handler
- `builder.codec(plugin)` — select the wire codec plugin (default: `JsonCodecPlugin`)
- `builder.layer(layer)` — add middleware layer
- `builder.layer_fn(func)` — add closure-based middleware

### Codec binding

`fnrpc::set_codec!(MyCodec)` generates crate-wide `crate::__FnrpcCodec`,
used by both `#[rpc]` and `router!`. The codec owns bytes↔T conversion via
generic `CodecPlugin::bind<H>`; no erasure, no Value intermediate.
See `.agents/codec-erasure-design.md`.

### Proc macros

| Macro | Kind | Generated struct implements |
|---|---|---|
| `#[rpc_query]` | legacy alias | `RpcFn<Ctx>`, `METHOD = "GET"` (explicit) |
| `#[rpc_mutate]` | legacy alias | `RpcFn<Ctx>`, `METHOD = "POST"` (default) |
| `#[rpc_subscribe]` | subscribe | `RpcSubscribe<Ctx>` |
| `#[rpc_bytes]` | raw bytes | `RawRpcFn<Ctx>` |

Ctx inference: first param `&T` → `Ctx = T`; otherwise `Ctx = ()`.

## HTTP transport crates

### `fnrpc-web` — standalone server on xitca-http

Two modes:

1. **Single router** (`App::new(router, ctx_factory)`) — zero `Box::pin`
   - `App::call(req)` → direct `router.dispatch()` or `router.dispatch_subscribe()` for SSE
   - `App::run(addr)` — bind HTTP server
   - Subscribe handlers automatically served as SSE (`text/event-stream`)

2. **Multi router** (`App::build(ctx_factory).rpc(...).static_dir(...).run(addr)`)
   - `AppBuilder<Ctx>` — add RPC routes and static dirs
   - Radix tree routing via `xitca_router::Router`
   - One `Box::pin` at route boundary
   - Static file serving with `feature = "file"`
   - Subscribe not yet supported in multi-router mode

### `fnrpc-xitca` — integration with xitca-web

```rust
use fnrpc_xitca::{FnrpcState, handle};

let state = FnrpcState::new(router, |_| ());
App::new()
    .with_state(state)
    .at("/{*path}", get(fn_service(handle::<MyCtx>)))
    .serve()...
```

- `FnrpcState<Ctx>` — holds router + ctx_factory
- `handle::<Ctx>` — async fn that extracts request from `WebContext`, calls `router.dispatch()` or `router.dispatch_subscribe()` for SSE

### `fnrpc-axum` — integration with Axum

```rust
use fnrpc_axum::{FnrpcState, handle};

let state = Arc::new(FnrpcState::new(router, |_| ()));
let app = Router::new()
    .route("/{*path}", get(handle::<MyCtx>).post(handle::<MyCtx>))
    .with_state(state);
```

- `FnrpcState<Ctx>` — holds router + ctx_factory
- `handle::<Ctx>` — async fn, Axum extractor-based, calls `router.dispatch()` or `router.dispatch_subscribe()` for SSE
- Subscribe handlers are automatically detected by path and served as SSE streams
- `fnrpc_axum::ws::AxumWsIo` — mount `fnrpc_ws::handle_connection` on an axum `WebSocketUpgrade`

### `fnrpc-web` HTTP/2

- `App::run_http2(addr)` (feature `http2`) — h2c prior-knowledge server via `HttpServiceBuilder::h2().io_uring()`; TLS/ALPN possible with a custom builder
- `single_call` is generic over the request body (`B: Body<Data = Bytes> + Unpin`), so the same dispatch serves HTTP/1 and HTTP/2

### `fnrpc-ws` — WebSocket transport

- Standalone: `handle_connection(router, ctx, TungsteniteIo(ws))` over `tokio_tungstenite`
- Framework adapters: `fnrpc_axum::ws::AxumWsIo`, `fnrpc_xitca::ws::XitcaWsIo` + `serve_ws`
- Protocol (`WsRequest`/`WsResponse` in core) is transport-neutral; `WsIo` trait lets any WS library plug in
- One connection multiplexes calls by id; subscriptions stream incrementally and support cancel frames
- `fnrpc_ws::client::WsClient` — Rust client with `RetryPolicy`, `Heartbeat` liveness timeout, `negotiate`/`ping`/`bidi`/`eof`
- Control frames: `ack_mode` backpressure, `ping`/`Pong`, `interrupt(reason)`, `eof` half-close, `hello` negotiation, `item` (bidi), `resume` (wire field only)
- `BidiFn` / `BidiRegistry` + `handle_connection_bidi` — client-to-server streaming
- Client-side stream resume is **not** in the library: see `examples/with-ws-resume` (app-level `replay(cursor)` procedure), zero cost for non-resume users.
- `fnrpc-mcp`: MCP server (stdio NDJSON + Streamable HTTP POST) with JSON-RPC 2.0.
  Tools are `#[rpc_query(tool, description = "...")]` — one function is both an
  RPC and an MCP tool. `description` is generic RPC metadata (OpenAPI-ready);
  `tool` is a bool marker; `inputSchema` generated from the strong Input type
  via `specta-jsonschema`, inside the opt-in `fnrpc-mcp` crate (zero cost when unused).
  Protocol version 2025-11-25.
- `fnrpc-runtime`: transport-agnostic server assembly outside core — a `Protocol<Ctx>`
  trait (statically dispatched, no boxed futures) and `Server<Ctx, P>`. Concrete
  transports implement `Protocol` (e.g. `fnrpc_ws::WsProtocol`); the runtime
  depends on no specific transport. `ConnHandle` carries per-connection identity
  and a deferred typed API for MCP's server→client calls.
- Typed errors: `#[derive(RpcError)]` on an error enum; `Result<T, E>` in a
  handler keeps E's code/data through the RpcErr envelope, and contract-gen
  emits `error: E`. Optional `middlewares::error_status::error_status_layer`
  maps framework errors to HTTP status (default 500).
- Binary payloads: `WsPayload` wraps codec bytes — valid UTF-8 stays a plain JSON string (wire-compatible), binary bytes use `{"b64":...}`. No `from_utf8_lossy`; codec plugins stay transport-independent.

## Built-in plugin crates (`packages/plugins/`)

Each plugin is its own crate so users depend only on what they need. Codec plugins pair **by name** with a TS client plugin (passed explicitly, never auto-detected).

| Crate | Kind | Wire / purpose |
|---|---|---|
| `fnrpc-codec-envelope` | codec (server) | `{ json, meta }` envelope, schema-driven BigInt (opt-in legacy) |
| `fnrpc-codec-envelope-client` | codec (client) | decode `{ json, meta }` on the Rust client side |
| `fnrpc-codec-json-schema` | codec + contract-gen (opt-in) | Plain JSON, BigInt as strings; emits JSON Schema contract (`__jsonSchemas`) via `JsonSchemaContractGenPlugin` |
| `fnrpc-codec-grpc` | codec | Protobuf + 5-byte gRPC framing; `GrpcRouterExt::route_grpc` with `prost::Message` bound |

## Opt-in surface crates

| Crate | Purpose |
|---|---|
| `fnrpc-contract` | TS bindings, JSON Schema, `ContractGenPlugin` system — macro reflection entries only emitted when the declaring crate enables feature `fnrpc-contract` |
| `fnrpc-mcp` | MCP server (JSON-RPC 2.0 over stdio/HTTP); `#[rpc(tool)]` procedures become MCP tools; server-initiated requests (sampling/elicitation/roots) via `McpConnHandle::request()` |
| `fnrpc-cli` | Expose every `#[rpc]` procedure as a CLI subcommand; multi-param input fields become `--field` flags |

JavaScript/TS side: `BareCodecPlugin` (plain JSON, in `@fnrpc/client`), with opt-in plugin packages `@fnrpc/codec-envelope` (`EnvelopeCodecPlugin`) and `@fnrpc/codec-json-schema` (`createJsonSchemaCodecPlugin(__jsonSchemas)`). Plugins depend on the core's `RpcCodecPlugin` interface — the core never depends on plugins.

## Benchmark results

See `AGENTS.md` or run:
```bash
# All available scenarios
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-macro 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-mw 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-multi 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-noop-raw 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-subscribe 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-sse 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-xitca-web 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-axum 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- xitca-web 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- axum 1000
```

## Test index

| Command | Tests |
|---|---|
| `cargo test -p fnrpc` | 23 tests (core + middleware + subscribe) |
| `cargo test -p fnrpc --features tracing` | +1 TracingLayer test |
| `cargo test -p fnrpc-web` | 6 tests (single/multi router) |
| `cargo test -p fnrpc-web --features file` | +2 static file tests |
| `cargo test -p fnrpc-xitca` | 2 tests |
| `cargo test -p fnrpc-axum` | 3 tests |
| `cargo test -p fnrpc-ws` | 13 integration tests (unary/stream + client + bidi) |
| `cargo test -p fnrpc-codec-envelope` | codec tests |
| `cargo test -p fnrpc-codec-json-schema` | BigInt round-trip, JSON Schema generation, contract-gen (opt-in) |
| `cargo test -p fnrpc-codec-grpc` | framed protobuf round-trip |
| `bun test packages/clients/fnrpc-client-ts/tests` | 21 TS client tests |
