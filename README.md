# fnrpc

**Type-safe RPC for Rust + TypeScript — define functions once, generate clients for any language.**

fnrpc is inspired by Next.js / TanStack Server Functions, not tRPC: each procedure is an independently importable Rust function. Routing exists only as a server-side collection for transports; clients just call functions.

## Features

- **One source of truth** — Rust functions + specta schema drive TypeScript types and JSON Schema contracts (contract generation is an opt-out feature; `default-features = false` removes specta entirely)
- **Pluggable wire codecs** — bare JSON (default), `{ json, meta }` envelope, JSON Schema, gRPC/protobuf
- **Pluggable contract generators** — TypeScript, Rust, JSON Schema; several can coexist
- **Multiple transports** — Axum, xitca-web, standalone HTTP/1 + HTTP/2, Tauri IPC, WebSocket
- **Subscriptions** — SSE over HTTP, incremental frames over WS, typed as `AsyncIterable`
- **Middleware** — `HookLayer`, `TracingLayer`, custom typed layers; monomorphized, zero-cost when absent
- **BigInt-safe** — u64/i64 survive JS round-trips via schema-driven codecs (no runtime metadata needed)
- **TanStack Query** — `@fnrpc/tanstack-query` for query/mutation/stream/live utilities

## Quick start

### 1. Define RPCs

```rust
use fnrpc::{rpc_query, rpc_mutate, rpc_subscribe, RpcErr};

// Single param, no context
#[rpc_query]
async fn health_check() -> String {
    "ok".into()
}

// Multi-param query with context
#[rpc_query]
async fn get_user(ctx: &Ctx, id: i64) -> Result<User, RpcErr> {
    // ctx.db.query(...)
    todo!()
}

// Mutation — structured input
#[derive(specta::Type, serde::Deserialize)]
struct CreateUserInput {
    name: String,
    email: String,
}

#[rpc_mutate]
async fn create_user(ctx: &Ctx, input: CreateUserInput) -> Result<User, RpcErr> {
    todo!()
}

// Subscription — sync fn returning a Stream
#[rpc_subscribe]
fn watch_user(ctx: &Ctx, id: i64) -> impl futures::Stream<Item = Result<UserUpdate, RpcErr>> {
    todo!()
}
```

All macro arguments are optional. `method` defaults to GET for `#[rpc_query]` / POST for `#[rpc_mutate]`. The procedure key (wire path) is built as `<namespace>/<name>`, where `name` defaults to the Rust function name and `namespace` defaults to empty (so the default key is just the function name). `path` overrides the whole key:

```rust
#[rpc_query]                                        // key = "greet"
#[rpc_query(namespace = "users")]                   // key = "users/greet"
#[rpc_query(namespace = "users", name = "get")]     // key = "users/get"
#[rpc_query(path = "custom.path")]                  // key = "custom.path"
```

`#[query]` defaults to GET (input from `?input=<json>`); `#[mutate]` uses POST. Subscriptions are served as SSE over HTTP or as multiplexed frames over WS.

### 2. Build a router

With compile-time (inventory) registration, declare the context once and use the `router!` macro:

```rust
fnrpc::define_ctx!(Ctx);

// Codegen plugins can be attached directly in the macro:
let router = fnrpc::router!(Ctx, contract_gen = fnrpc::TsContractGenPlugin);
```

Or build explicitly, which also lets you select a codec plugin:

```rust
use fnrpc::router::RpcRouterBuilder;

let router = RpcRouterBuilder::<Ctx>::new()
    .codec(fnrpc::codec::JsonCodecPlugin)   // default; alternatives below
    .route_fn(health_check)
    .route_fn(get_user)
    .route_fn(create_user)
    .subscribe(watch_user)
    .layer(HookLayer::new().before(|ctx, path, input| tracing::info!("{path} invoked")))
    .contract_gen(fnrpc::TsContractGenPlugin)
    .build();
```

> Note: `router!()` auto-registration is compatible with contract-gen/build-time
> plugins, but not with a non-default codec (inventory callbacks downcast to
> the default-codec builder). For a custom codec, register handlers explicitly
> as shown above.

### 3. Serve

Axum:

```rust
use std::sync::Arc;
use axum::Router;
use fnrpc_axum::{FnrpcState, handle};

let state = Arc::new(FnrpcState::new(router, |headers| Ctx {
    db: db_pool.clone(),
    user_id: extract_user_id(headers),
}));
let app = Router::new()
    .route("/fnrpc/{*path}", axum::routing::get(handle::<Ctx>).post(handle::<Ctx>))
    .with_state(state);
```

Standalone (`fnrpc-web`):

```rust
fnrpc_web::App::new(router, |_| ()).run("127.0.0.1:3000").await?;
// HTTP/2 (h2c prior-knowledge), feature "http2":
fnrpc_web::App::new(router, |_| ()).run_http2("127.0.0.1:3000").await?;
```

WebSocket (`fnrpc-ws`) — **standalone, no HTTP framework required**:

```rust
let router = Arc::new(fnrpc::router!());
let listener = TcpListener::bind("127.0.0.1:3001").await?;
while let Ok((socket, _)) = listener.accept().await {
    let router = Arc::clone(&router);
    tokio::spawn(async move {
        let ws = tokio_tungstenite::accept_async(socket).await.unwrap();
        let _ = fnrpc_ws::handle_connection(router, (), fnrpc_ws::TungsteniteIo(ws)).await;
    });
}
```

To mount the same RPC protocol on an axum `WebSocketUpgrade`, use `AxumWsIo` instead (see [with-ws-with-axum](./examples/with-ws-with-axum)):

```rust
ws.on_upgrade(move |socket| async move {
    let _ = fnrpc_ws::handle_connection(router, ctx, fnrpc_axum::ws::AxumWsIo(socket)).await;
});
```

### 4. Call from Rust (primary)

Import the **server's function definition** in the client crate — no generated bindings, no token types. Like Dioxus server functions, the default is the client stub: any crate that imports the function gets a typed RPC call. The server crate explicitly enables `fnrpc-server` to run the real function body:

```toml
# Server crate Cargo.toml — opt into running procedure bodies:
[features]
fnrpc-server = []

# Client crate Cargo.toml — just depend on the server API crate; no feature needed:
[dependencies]
my-api = { path = "../my-api" }
```

```rust
// my-api/src/lib.rs — one definition, shared by both sides:
#[fnrpc::rpc_query]
pub async fn greet(name: String) -> String {
    format!("Hello, {name}!")
}

// Client crate — import and call directly; the body is a typed RPC stub:
use my_api::greet;
let msg = greet("world".to_string()).await;   // -> "Hello, world!"
```

The client calls `__fnrpc_client_call` (set the transport via `fnrpc_client::set_raw_transport`). Works for any Rust client (native, Tauri desktop, wasm) — no wasm target detection required. See [`examples/same-name-poc`](./examples/same-name-poc) for a runnable two-mode demo.

The macro's client branch calls `__fnrpc_client_call(key, method, input)`; `fnrpc-client` provides the glue. Install a custom transport (Tauri IPC, WebSocket, in-process mock) with `fnrpc_client::set_raw_transport(...)` before the first call — the default is `http::HttpTransport`. For the envelope wire format, `fnrpc_codec_envelope_client::decode` reverses `{ json, meta }`. See [`examples/same-name-poc`](./examples/same-name-poc) for a self-contained setup. The same Rust function signature is the server handler and the client call — this is fnrpc's core idea.

### 5. Generate TypeScript bindings

```rust
// scripts/gen_fnrpc.rs
fn main() {
    let router = build_router();
    fnrpc::write_ts_client(&router, Path::new("../src/bindings.ts"))
        .expect("contract generation failed");
}
```

With the JSON Schema codec plugin, also generate the schema contract:

```rust
use fnrpc_codec_json_schema::JsonSchemaContractGenPlugin;
let router = RpcRouterBuilder::<Ctx>::new()
    /* ... */
    .contract_gen(JsonSchemaContractGenPlugin)
    .build();
let schema_ts = router.generate_client("json-schema").unwrap(); // __jsonSchemas
```

### 6. Call from TypeScript

```typescript
import { createClient, fetchTransport } from "@fnrpc/client";
import type { Procedures } from "./bindings";
import { __procedureMeta } from "./bindings";

// Plain JSON (default): no codec plugin needed.
const transport = fetchTransport({ url: "http://localhost:3000/fnrpc" });
export const fnrpc = createClient<Procedures>(transport, __procedureMeta);
```

With the JSON Schema codec, pass the generated contract explicitly (never auto-detected):

```typescript
import { createJsonSchemaCodecPlugin } from "@fnrpc/client";
import { __jsonSchemas } from "./json-schema";

const transport = fetchTransport({
  url: "http://localhost:3000/fnrpc",
  plugin: createJsonSchemaCodecPlugin(__jsonSchemas),
});
```

## Client API

```typescript
const user = await fnrpc.get_user(42);                 // single param
const sum = await fnrpc.add([1, 2]);                    // multi-param => tuple
const created = await fnrpc.create_user({ name: "A", email: "a@b.c" });

const stream = await fnrpc.watch_user(42);
for await (const update of stream) console.log(update);
```

POST subscriptions accept large inputs; abort via `AbortSignal`:

```typescript
const controller = new AbortController();
const stream = await fnrpc.watch_user(42, controller.signal);
setTimeout(() => controller.abort(), 5000);
```

Errors:

```typescript
import { isRpcError } from "@fnrpc/client";
try {
  await fnrpc.get_user(999);
} catch (err) {
  if (isRpcError(err)) console.log(err.code, err.message, err.data);
}
```

## TanStack Query integration

```typescript
import { createTanstackQueryUtils } from "@fnrpc/tanstack-query";
export const client = createTanstackQueryUtils(fnrpc);

// React
const { data: user } = useQuery(client.get_user.queryOptions(42));
const mutation = useMutation(client.create_user.mutationOptions());
const { data: updates } = useQuery(client.watch_user.streamedOptions(42));
const { data: last } = useQuery(client.watch_user.liveOptions(42));
```

## Codec plugins

| Plugin | Wire format | TS counterpart |
|---|---|---|
| `fnrpc::codec::JsonCodecPlugin` (default) | plain JSON | no plugin (`BareCodecPlugin`) |
| `fnrpc-codec-envelope` | `{ json, meta }` | `EnvelopeCodecPlugin` (server) / `fnrpc-codec-envelope-client` (client decode) |
| `fnrpc-codec-json-schema` | plain JSON + JSON Schema contract | `createJsonSchemaCodecPlugin(__jsonSchemas)` |
| `fnrpc-codec-grpc` | protobuf + 5-byte gRPC framing | `.proto` via prost-build, dedicated `route_grpc` registration |

The JSON Schema codec emits standard draft 2020-12 contracts where big integers are described by `format`:

```json
{
  "type": "object",
  "properties": {
    "id":    { "type": "string", "format": "uint64", "pattern": "^[0-9]+$" },
    "score": { "type": "string", "format": "int64",  "pattern": "^-?[0-9]+$" }
  },
  "required": ["id"]
}
```

## Packages

| Package | Description |
|---------|-------------|
| `fnrpc` | Core: traits, router, middleware, contract generation, default JSON codec |
| `fnrpc-macros` | `#[rpc_query]`, `#[rpc_mutate]`, `#[rpc_subscribe]`, `router!`, `define_ctx!` |
| `fnrpc-web` | Standalone HTTP/1 + HTTP/2 server |
| `fnrpc-axum` / `fnrpc-xitca` | Framework integrations (RPC + WS adapter on axum) |
| `fnrpc-ws` | WebSocket transport (multiplexed calls, incremental subscriptions) |
| `fnrpc-client` | Rust client: same-name call glue + custom transport, typed `call::<H, T>()` |
| `packages/plugins/codec-envelope` | `{ json, meta }` server codec (opt-in) |
| `packages/plugins/codec-envelope-client` | client-side `{ json, meta }` decoder |
| `packages/plugins/codec-json-schema` | JSON Schema codec + contract generator |
| `packages/plugins/codec-grpc` | gRPC/protobuf codec plugin |
| `@fnrpc/client` | TS typed client, Proxy-based; fetch, Tauri, WS transports |
| `@fnrpc/tanstack-query` | TanStack Query utilities |

## Examples

- [tauri-solid-tanstack](./examples/tauri-solid-tanstack) — Tauri + SolidJS + TanStack Query
- [with-inventory-ctx](./examples/with-inventory-ctx) — compile-time registration with `router!`
- [with-ws](./examples/with-ws) — standalone WebSocket server (no HTTP framework)
- [with-ws-with-axum](./examples/with-ws-with-axum) — WebSocket mounted on an axum `WebSocketUpgrade`
- [with-grpc](./examples/with-grpc) — gRPC/protobuf codec driven by a real `.proto` contract (prost-build)

## Architecture

See [SUMMARY.md](./SUMMARY.md) for architecture, module map, and test index. Plugin design notes: [.agents/plugin-design.md](./.agents/plugin-design.md).

## Roadmap

See [ROADMAP.md](./ROADMAP.md).
