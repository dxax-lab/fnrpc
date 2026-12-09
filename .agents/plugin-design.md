# Plugin system design

Build-time extensibility added 2026-12-01. Reference: oRPC's
`HandlerPlugin.init(options)` / `LinkPlugin.init(options)` model
(`packages/shared/src/plugin.ts`, `packages/server/src/adapters/standard/plugin.ts`).

## Why plugins, not more middleware

Middleware intercepts a call on every request and only sees bytes/Ctx. A plugin
runs **once at router build time** and changes what a "call" means. oRPC makes
this distinction explicit: its plugins transform `StandardHandlerOptions` /
`StandardLinkOptions` in `init()`; the interceptors they prepend are a
*consequence* of that transformation, not the plugin itself.

fnrpc now has three distinct extension points:

| Extension point | Runs | Object-safe | Registered with |
|---|---|---|---|
| `CodecPlugin<Ctx>` | once per procedure, at `route_fn` (monomorphized) | no (`bind<H>` is generic) | `.codec(...)` |
| `ContractGenPlugin` | once, on demand | yes | `.contract_gen(...)` |
| `RpcPlugin<Ctx>` | once, before handlers | yes | `.plugin(...)` |

`OrderablePlugin` (`name` / `before` / `after`) + `sort_plugins` mirror oRPC's
`OrderablePlugin` and `sortPlugins` (topological, cycle panics). Only
`RpcPlugin` instances are sorted today; codec selection is a type change rather
than an ordering problem.

## 1. Codec plugin — user-controlled serialization

`crates/fnrpc/src/codec/mod.rs`:

```rust
pub trait CodecPlugin<Ctx: Send + Sync + 'static>: Send + Sync + 'static {
    fn bind<H>(&self, handler: H) -> Box<dyn HandlerFn<Ctx>>
    where H: RpcFn<Ctx> + 'static;
    fn name(&self) -> &'static str { "json" }
}
```

`bind` is called inside `route_fn<H>` while `H::Input` / `H::Output` are still
concrete. The plugin returns an object-safe `HandlerFn<Ctx>` that owns the
entire wire protocol: request bytes → `H::Input`, `H::exec`, `H::Output` →
response bytes (plus headers). Because monomorphization happens at build time,
the per-request cost is exactly what it was before — one vtable call, no new
`Box::pin`, no allocation. The zero-`Box::pin` `HandlerSlot::Raw` fast path is
unchanged.

`JsonCodecPlugin` (default) emits **bare JSON** — no envelope, no schema
reflection. Input goes `bytes → T::Input` directly via `serde_json::from_slice`
orpc-rs / id_effect_rpc / `rpc` style. `EnvelopeCodecPlugin` is an optional
plugin that restores the historical `{ json, meta }` wire format with
schema-driven BigInt encode/decode. Server and client codecs are **paired by
name**: TS `BareCodecPlugin.name === "json"`,
`EnvelopeCodecPlugin.name === "json-envelope"`, matching `CodecPlugin::name()`
on the server. Codecs are **plugins** on both sides, passed explicitly to the
transport. The default `BareCodecPlugin` is pure identity — the default client
bundle contains no envelope logic at all (`serialize`/`deserialize` live only
in `src/plugins/envelope-serializer.ts`, imported solely by
`EnvelopeCodecPlugin`). Contract generation does NOT emit a codec name — TS clients
must explicitly pass their plugin, never auto-detect or derive it from a
generated constant.

`fnrpc::direct::{RpcFnDirect, RpcSubscribeDirect}` remain for in-process direct
calls (JSON Value + BigInt schema reflection); they are NOT codec plugins and
dispatch never goes through them — it goes through the codec.
`RpcRouter::protocol` exposes the active codec's name to generators.

Built-in codec plugins live in `crates/` (one crate each):
`fnrpc-codec-envelope` (`{ json, meta }`), `fnrpc-codec-json-schema` (plain JSON
+ JSON Schema contract), `fnrpc-codec-grpc` (protobuf + gRPC framing, dedicated
`route_grpc` path with `prost::Message` bound). Core keeps only the default
bare-JSON codec (`codec/json.rs`) and the codec infrastructure
(`codec/schema.rs` for BigInt reflection).

## 2. Contract generation — lives in `fnrpc-contract` (NOT core)

`crates/fnrpc-contract/src/contract_gen.rs`:

```rust
pub trait ContractGenPlugin: Send + Sync + 'static {
    fn name(&self) -> &'static str;          // "ts", "rust", "json-schema", ...
    fn output_path(&self) -> &'static str;   // "bindings.ts", ...
    fn generate(&self, input: &ContractGenInput<'_>) -> String;
}
```

Core stores only neutral `ProcedureMeta` (key/kind/method/input_rust/output_rust,
no specta types). The `#[rpc]` macro emits a `ContractReflection` inventory entry
**only when the declaring crate enables feature `fnrpc-contract`**, carrying
`register`/`refs` closures. `fnrpc-contract` walks `router.procedures()`, matches
by key, and enriches them into `ContractProcedure` with specta-derived TS refs
and JSON Schemas.

Built in: `TsContractGenPlugin` (TS bindings), `RustContractGenPlugin` (transport-agnostic
`Client<T>`), and — in `fnrpc-codec-json-schema` — `JsonSchemaContractGenPlugin`
(JSON Schema draft 2020-12, `__jsonSchemas`). A `gen-fnrpc` binary calls
`generate_ts_client()` / `write_ts_client()` and writes the generated files.

Consumer crates that generate bindings must enable `fnrpc-contract` feature so
the macro emits reflection; core itself has zero specta dependencies.

## 3. Build-time plugin — configuration transforms

`crates/fnrpc/src/plugin.rs`. `RpcPlugin::init(&mut PluginContext)` may add
contract generation backends and middleware layers. Plugin-contributed middleware is
merged into the builder's normal LIFO layer list, so it behaves exactly like
`.layer(...)` added at the same point.

## API sketch

```rust
// Preferred: inventory auto-registration + middleware layers.
let router = fnrpc::router!(Ctx, layer: [AuthLayer, TracingLayer]);

// Contract generation is a separate step in a gen-fnrpc binary:
let procedures = fnrpc_contract::gen_ts_client::enrich(&router);
let types = fnrpc_contract::reflect::collect_types();
let ts = fnrpc_contract::TsContractGenPlugin.generate(
    &fnb_contract::ContractGenInput { procedures: &procedures, types: &types, protocol: "json" }
);
```

## Unified dispatch (`CallResult`) — 2026-12-04

Query/mutate and subscribe now share one erased dispatch abstraction:
`RpcRouter::dispatch_call` returns `CallResult::Once(boxed future)` or
`CallResult::Stream(boxed stream)`. The unary variant reuses the existing
`HandlerFn::call` box (via `Handler::call_boxed`), so unifying dispatch adds
**zero allocations** to the fast path — dhat before/after is identical
(845B/6blks echo_get, 45.2B/4blks subscribe, 1543B/14blks SSE).

`CodecPlugin` gained `bind_subscribe` on the *same* trait (no separate
`SubscribeCodecPlugin`): a custom protocol is implemented once and covers
every procedure kind. The default returns a `NOT_IMPLEMENTED` error stream so
existing codecs keep compiling. Transports (`fnrpc-web`, `fnrpc-axum`,
`fnrpc-xitca`) now go through `dispatch_call`; `fnrpc-tauri` still uses
`dispatch_subscribe` directly (no HTTP framing to unify).

## Compile-time procedure registry (PoC) — 2026-12-04

`#[rpc_query]` / `#[rpc_mutate]` / `#[rpc_subscribe]` now submit a
`RpcRegistration` into an `inventory` registry at link time. A router can
discover every procedure with `RpcRouterBuilder::<()>::new().build_from_registry()`
— no central list of `route_fn(...)` calls. This aligns fnrpc with its stated
Next.js / TanStack Start inspiration (compile-time collection), following
Dioxus's `ServerFunction::collect()` pattern.

PoC scope:
- Only `Ctx = ()` procedures auto-register (handlers with a custom context
  still use explicit `route_fn`).
- Explicit registrations are kept; auto-registered duplicates are skipped.
- `RpcRegistration` is const-constructible; `fnrpc::inventory_submit!` is a
  re-export so users need no direct `inventory` dependency.
- dhat unchanged (845B/6blks echo_get, 28B/2blks subscribe) — registration
  is build-time only.

Open questions before making this the default: Ctx type matching/erasure,
multiple routers, duplicate detection across targets, and whether to deprecate
explicit registration.

## xitca-style context state extraction — 2026-12-04

Added `fnrpc::state` with `BorrowState<T>` + `StateRef` / `StateOwn` and
`#[derive(fnrpc::State)]` (`#[borrow]` fields), following xitca-web's design.
A router still has one concrete `Ctx` type; handlers can extract typed pieces
of it at compile time (blanket impl for `T`, `Box<T>`, `Rc<T>`, `Arc<T>`).
No `Box<dyn Any>` lookup at request time — dhat unchanged.

**Measured cost of runtime lookup** (temporary `ctx_bench` experiment, 2M calls; results recorded here, benchmark removed):
compile-time generic context access = 41-55ms; runtime `http::Extensions::get::<T>()` = 778-786ms (~15-19x slower). Erased context is CPU-expensive even though heap allocation is identical. This is why the xitca-style compile-time approach was chosen.

**ctx-bound handlers now auto-register too.** The proc macro reads the
`ctx: &MyCtx` parameter and generates a register function that downcasts the
builder to `RpcRouterBuilder<MyCtx>`; `build_from_registry::<Ctx>` matches by
`TypeId` at build time. The downcast happens once at router build — never per
request — so dispatch remains compile-time typed (xitca-style, zero runtime
state lookup). No-ctx handlers blanket-register into unit routers (and can be
explicitly `route_fn`'d into any Ctx router).

## WebSocket transport — 2026-12-04

`fnrpc-ws` (`packages/runtimes/fnrpc-ws/`) serves RPC over a multiplexed WS connection.
It uses `dispatch_call` directly, so the WS path sees the same `CallResult`
abstraction as HTTP and no HTTP concepts leak in.

- Wire protocol lives in `fnrpc::ws_protocol` (runtime-agnostic): request
  `{id, path, input}`; responses `Ok{data}` / `Err{error}` / `Chunk{data}` /
  `End`, mirroring `andrewgazelka/rpc`'s `Ok|Err|StreamChunk|StreamEnd` and
  jsonrpsee's subscription ids.
- Codec payloads are carried as strings; the WS layer only frames, never
  interprets them — serialization stays a codec concern.
- `handle_connection(router, ctx, ws)` drives one connection. Each request is
  a spawned task; responses funnel through one mpsc channel into a single WS
  writer, so concurrent calls/subscriptions never race on the sink.
- **Incremental streaming**: each subscribe item is sent as its own WS
  message as soon as the handler produces it. A `{id, cancel: true}` frame
  drops the subscription's oneshot sender, the task exits its `select!`, and
  emits an `End` frame.
- 4 integration tests (unary, subscribe chunks+end, unknown path, cancel) pass.

## Known gaps

- `RpcOutput.http: Option<HttpInfo>` and `dispatch(..., is_get: bool)` still
  carry HTTP concepts in core. The WS adapter avoids them entirely via
  `dispatch_call`; a future cleanup can remove them from core.
- Reflection entries are only emitted when the declaring crate enables
  feature `fnrpc-contract`; a crate that enables `bigint-schema` on fnrpc must
  declare the matching feature for multi-param generated input structs.

## Tests

`cargo test -p fnrpc --test plugins` — 6 tests covering custom codec (unary +
subscribe), multiple contract generation backends, ordering, plugin-contributed middleware,
and unified `CallResult` dispatch.
Full regression: `cargo test -p fnrpc -p fnrpc-web -p fnrpc-xitca -p fnrpc-axum`.


## Attribute-declared extractors (Dioxus-style signature, compile-time extraction)

`#[fnrpc::rpc_query(extract(name: T, ...))]` / `extract(name: clone T)` lets
a handler keep context/extractor params out of its signature, like Dioxus
server functions where `#[server(..., headers: HeaderMap)]` injects values:

```rust
#[fnrpc::rpc_query(extract(db: Arc<String>))]
async fn db_info(db: &Arc<String>) -> String { ... }

#[fnrpc::rpc_query(extract(user: clone User))]
async fn greet(user: User) -> String { ... }
```

The macro marks named params as extractors: `extract(name: T)` injects a
`&T` borrowed via `BorrowState<T>`; `extract(name: clone T)` injects a cloned
`T` via `state_owned`. Unlike Dioxus, which uses a task-local and clones
request parts per extraction (`FullstackContext::extract`), fnrpc resolves
the borrow at compile time — no task-local, no `Box<dyn Any>` lookup, no
clone unless `clone` is requested. The handler signature stays clean while
dispatch allocation is unchanged.

Three ways to access context now coexist:
1. `ctx: &MyCtx` parameter (raw context)
2. `StateRef<'_, T>` / `StateOwn<T>` parameter (xitca-style extractor param)
3. `extract(...)` attribute (Dioxus-style signature, compile-time bound)


## Rust client typed calls (PoC, 2026-12-05)

Dioxus server functions use `#[cfg(feature = "server")]` inside a single
same-named wrapper: the client branch encodes arguments and fetches the
endpoint; the server branch runs the original body and registers via
inventory. Dioxus does NOT hardcode HTTP in the macro — `fetch_client` is a
trait method (`EncodeRequest`); the transport is chosen by the argument type
via `IntoRequest` impls (`Json<T>` → HTTP JSON, `Form<T>`, `MultipartFormData`,
`Streaming<T>`, websocket, etc.). `ClientRequest` is a transport-neutral
request description (url/headers/method/extensions).

`packages/clients/fnrpc-client` (typed `call::<H, T>()`) proves fnrpc can do typed calls without
contract generation: a `#[rpc]` handler generates a zero-sized token struct named
after the function, carrying `Input`/`Output`/`KEY`/`METHOD` via `RpcFn`.
NOTE: this token approach was superseded by the same-named function PoC below
(no token; the client depends on the server crate). `call::<H, T>(input)` uses that type information to serialize the
input and deserialize the output — no generated bindings, same Rust types on
both sides. Transport is a compile-time type parameter (`Transport` trait),
modeled after Dioxus `IntoRequest` rather than a runtime config object.

Verified: mock transport tests (key/method/serde encoding) and a real HTTP
end-to-end call against `with-inventory-ctx` (greet → "Hello, world!").

Not yet done: making the macro emit a same-named wrapper with cfg branches
(i.e. literally calling `greet(...)` in Rust client code); matching fnrpc's
codec plugins (bare vs envelope) and subscribe/SSE on the Rust client.


## Same-named RPC functions (PoC, 2026-12-05)

Dioxus's `#[server]` wrapper switches behavior inside one same-named function
using `#[cfg(feature="server")]` blocks: client branch encodes args and
fetches; server branch runs the original body. We agreed this is the right
API shape for fnrpc too (better than a separate `call::<H,T>()`).

`#[fnrpc::rpc_same_name]` (in `fnrpc-macros`, re-exported from `fnrpc`) proves the mechanism:

```rust
#[fnrpc::rpc_same_name("greet")]
pub async fn greet(name: String) -> String { format!("Hello, {name}!") }
```

Generates one `pub async fn greet` whose body has two cfg'd blocks:
`#[cfg(not(feature="client"))]` runs the original body; `#[cfg(feature="client")]`
calls `__fnrpc_client_call_body::<H>(input)` (or `_query` for GET procedures). The same call `greet("world").await`
returns "Hello, world!" in the server build and "REMOTE:world" in the client
build; verified by `examples/same-name-poc` (with/without `--features client`).

Dioxus solves the name-collision question by not generating a type token at
all — it deprecated its old generated struct ("the function itself is used
directly"). fnrpc's PoC was revised to match: no token. The client branch
binds arguments into one `input` and delegates to the client crate.

Design rules confirmed with the user:
- The Rust client DEPENDS ON the server crate; the same function is imported
  and switches behavior by feature. No contract generation needed for Rust clients.
- Codec plugin (bare/envelope wire format) and transport plugin
  (HTTP/WS/Tauri) are SEPARATE concerns, both explicitly chosen by the client.
- `__protocol` in TS bindings was WRONG and has been removed. Cross-language
  clients (TS) must explicitly pass their codec plugin — never auto-detect,
  never derive the plugin from a generated constant. TS `fetchTransport` no
  longer accepts a `protocol` argument.



## Same-named functions unified into #[rpc_query] / #[rpc_subscribe] (2026-12-05)

Dioxus generates no struct token: its registry stores `fn() -> MethodRouter`
function pointers, so the function itself is the only interface. fnrpc needs
a concrete `RpcFn` implementor for its codec-bound router, so it keeps a
hidden implementor type — **renamed to `__fnrpc_<name>_struct`** and no longer exposed
as the value `name`. Both macros now generate a same-named wrapper function:

- default build: `greet(...)` runs the original body locally
- `--features fnrpc-client`: `greet(...)` delegates to `__fnrpc_client_call_body::<H>(input)`

Because the token moved out of the value namespace, explicit registrations
changed from `route_fn(greet)` to `route_fn(__fnrpc_greet_struct)`; prefer `router!()` which needs no explicit token
(inventory-based `router!()` users are unaffected). The standalone
`#[rpc_same_name]` attribute was removed; everything uses the main macros.
`examples/same-name-poc` verifies both builds.


### Why fnrpc cannot fully drop the token (unlike Dioxus)

Dioxus stores `fn() -> MethodRouter` function pointers and has no pluggable
codec — its wire encoding is hardcoded in the generated client/server code.
fnrpc has a runtime `CodecPlugin` object whose `bind::<H>()` needs
`H: RpcFn<Ctx>` with `Input`/`Output` associated types to wire serde to the
transport. A plain function pointer cannot carry those associated types, so
a hidden implementor type (`__fnrpc_<name>_struct`) is still required. It is
`#[doc(hidden)]`, never named in user code, and users only call the
same-named function. Fully removing it would mean hardcoding JSON codec and
dropping codec plugins — a separate design decision.


## Transport layering (from id_effect_rpc, 2026-12-05)

id_effect_rpc puts the transport abstraction in the **base/service layer**,
not in generated client code:

- `TransportCall { tag, version, kind, payload }` — a transport-neutral call
  description.
- `RpcTransport` trait (`service.rs:450`) — `unary` is required; stream kinds
  default to `Unsupported`. Implemented by `LocalTransport`, `HttpTransport`,
  `WsTransport`, etc.
- Generated `<Service>Client<T: RpcTransport>` — calls `call_unary(&self.transport, ...)`
  without knowing the concrete protocol.

**Conclusion for fnrpc**: transport plugins belong at the base layer, not in
the generated same-named function. The generated function should delegate to
an explicit transport chosen at client construction. HTTP/2 is not a new RPC
transport — it is a version of the HTTP transport, configured at the base
(ALPN/TLS on client, xitca `HttpServiceBuilder` config on server). The RPC
core and generated client code stay version-agnostic.

`RpcClientConfig::transport` in id_effect_rpc only selects the **stream**
transport (Http/Ws/Sse); unary calls always go over HTTP. For fnrpc, HTTP/1
vs HTTP/2 should similarly be a server-builder config, not a core concept.


### gRPC support and the codec/wire distinction (2026-12-05, corrected)

Two different "T"s must not be confused:

1. The codec's T = a wire MESSAGE type. id_effect_rpc's codec does
   `bytes <-> WireCall/WireResult` (e.g. `decode_envelope` at server/http.rs:768).
2. The user handler's T = the procedure input/output. It is extracted from
   the message's payload by a SECOND step (schema/serde: `start_unary(entry,
   call.payload, ...)` at dispatch.rs:224). Chain:
   bytes --codec--> WireCall --dispatch--> payload --schema--> T.

fnrpc today has NO message layer: path is in the URL, body is directly T's
JSON, so codec T == user T in a single step. The `{ json, meta }` envelope is
part of that direct `bytes <-> user T` conversion, so it belongs to fnrpc's
codec.

"Wire protocol" = the message semantics layer: call ids, tags, error unions,
stream frames/cursors, status trailers. gRPC has it (path = tag, length-
prefixed frame = payload, grpc-status trailer = exit). fnrpc lacks it, which
is why gRPC needs a new layer between codec and transport to carry trailers.

gRPC layers:
- Codec: protobuf + 5-byte length-prefixed message framing (`bytes <-> T`).
- Wire/RPC semantics: `/svc/method` path, `grpc-status` trailers, stream rules.
- Transport: HTTP/2 delivery.

So native gRPC support needs a codec plugin (protobuf+framing) and a
transport plugin (HTTP/2 + gRPC path/trailers). fnrpc's current `CodecPlugin`
owns the full `bytes <-> T` behavior including framing, which is fine; it
does not yet have a separate wire-message layer, which gRPC needs for
status trailers and stream semantics.


## HTTP/2 support (2026-12-05)

Added `fnrpc-web` feature `http2` with `App::run_http2(addr)`:
- Uses `HttpServiceBuilder::h2().io_uring()` (h2c prior-knowledge; TLS/ALPN
  possible via a custom builder).
- `single_call` was generified over the request body type
  (`B: Body<Data = Bytes> + Unpin`), so the same dispatch code serves both
  HTTP/1 (`RequestBody`) and HTTP/2 (`h2::RequestBody`). `build_response`
  returns protocol-agnostic `Response<ResponseBody>`.
- Verified: `curl --http2-prior-knowledge` got "Hello, world!" from the
  real `App::run_http2()` server; HTTP/1 requests are rejected (h2-only).

Per the transport-layering decision, HTTP/2 is a base-layer config, not an
RPC-core concept. gRPC would build on this (HTTP/2 transport + protobuf
codec + gRPC wire framing) but needs the three-layer split described above.


### Measured cost of a message-semantics layer (2026-12-05)

Benchmark (`tmp/layerbench`, removed after measurement; release, 2M calls):
- direct `bytes -> T`: 266 ns/op
- layered `bytes -> WireCall<T> -> payload`, payload typed directly: 652 ns/op
  => +386 ns/op, +1 heap block/op (~10 B)
- layered with payload as `serde_json::Value`: 1427 ns/op => +1205 ns/op

The cost is dominated by the intermediate `Value` tree, NOT by the extra
message struct. A typed `WireCall<T>` costs only ~386 ns and one extra block.
id_effect_rpc uses a `Value` payload (self-describing, schema validation,
batch) and budgets ~3µs total RPC overhead; a typed-message design in fnrpc
could stay under 0.5µs.

Conclusion: adding a message-semantics layer (for gRPC trailers/status etc.)
has a real but small cost if payloads stay typed; avoid a Value middle step.


### We already have RPC message semantics (2026-12-05, correction)

fnrpc does NOT need a new message-semantics layer: it already has one,
transport-neutral:

- `RpcErr { name, code, message, data }` — error semantics independent of HTTP
- `RpcOutput { data: Cow<[u8]>, http: Option<HttpInfo> }` — payload separated
  from transport-specific extras (status/headers); tauri/SSE use None
- `CallResult { Once(Future), Stream }` — streaming semantics
- SSE `data: ...\n\n` event framing

This mirrors xitca's `Service<Req>` design: the core is transport-neutral,
and each transport adapter (fnrpc-web / axum / tauri / ws) maps the protocol
into these types. xitca handlers do not know HTTP either — `handler_service`
wraps an async fn into `Service<Req>`, and `HttpServiceBuilder` adapts the
protocol.

Therefore gRPC does not need a new core layer: map gRPC path to procedure
key (already have), `grpc-status` trailer to `RpcErr.code`, and message
framing + protobuf to a codec plugin. The adapter lives in the transport
layer, not the core.


## WebSocket framework adapters (2026-12-05)

fnrpc-ws was a standalone server: handle_connection took
`WebSocketStream<TcpStream>` and could not be mounted on axum/xitca WS
upgrades. Refactored to:

- Core protocol (`WsRequest`/`WsResponse`/`WsResponseKind`) stays in fnrpc,
  transport-neutral.
- `WsIo` trait (RPITIT): `recv`/`send`/`close` over bytes.
- `TungsteniteIo<WebSocketStream<S>>` adapter keeps the standalone server.
- `AxumWsIo` in fnrpc-axum lets `handle_connection` run on an axum
  `WebSocketUpgrade` — verified end-to-end (RPC call over axum WS).

xitca-web's WebSocket uses a callback model (on_msg/on_err + msg_sender)
rather than Stream/Sink, so its adapter needs a different shape (future work).


## gRPC codec feasibility (2026-12-05)

Verified: a prost-generated Message can derive Serialize/Deserialize/specta::Type
alongside Message, satisfying all RpcFn bounds. So the core trait bounds are
not the blocker for having protobuf types as handler inputs.

The blocker is `CodecPlugin::bind<H>()` where `H: RpcFn<Ctx>`: the codec must
turn bytes into `H::Input`, whose bound is only DeserializeOwned — it cannot
call `prost::Message::decode::<H::Input>()`. Options:
1. New trait `GrpcMessage` with decode/encode, implemented for generated
   protobuf types via derive; change CodecPlugin::bind to accept handlers
   whose Input: GrpcMessage (new trait/method, or relax the bound).
2. Go through serde Value as intermediate (protobuf bytes -> Value -> T) —
   needs a schema mapping and adds an allocation; ugly.
3. A dedicated `GrpcCodecPlugin` path in router that requires the extra
   bound explicitly.

xitca avoids this entirely: its `Grpc<T>` extractor requires `T: Message`
directly because `Service<Req>` has no serde bound on Req. fnrpc's serde
bounds in RpcFn are the structural difference.


## gRPC plugin PoC (2026-12-05, branch grpc-plugin)

Per the "gRPC is a plugin" decision: `packages/plugins/codec-grpc` adds
`GrpcCodecPlugin` + `GrpcRouterExt::route_grpc()` with the extra
`H::Input/Output: prost::Message` bound, without changing `RpcFn` or
`CodecPlugin::bind`.

Core change: extracted `RpcRouterBuilder::register_bound_handler(key, kind,
method, Box<dyn HandlerFn>)` from `register_fn_in_place` so plugins can insert
handlers they bound themselves with extra trait requirements.

`GrpcHandler<Ctx, H>` decodes the 5-byte gRPC frame + protobuf on request and
encodes the same on response. `RpcErr` carries status via `code`; a transport
adapter maps it to `grpc-status` trailers (future work).

Verified: a `#[rpc_query] HelloRequest -> HelloRequest` handler registered via
`route_grpc` and dispatched with a framed protobuf message round-trips
correctly. Full suite and dhat (845B/6blks) pass.


### Direct-call helpers moved out of codec (2026-12-05, resolved)

The old `RpcFnExt`/`SubscribeExt` hardcoded JSON + BigInt reflection; they were
never codec plugins. They are now `fnrpc::direct::{RpcFnDirect,
RpcSubscribeDirect}` in a dedicated module, documented as in-process direct
invocation helpers. Router dispatch has always been codec-based and unaffected.

### JSON Schema codec plugin (2026-12-05)

`fnrpc-codec-json-schema` is the third codec option alongside bare JSON and
the envelope plugin:

- Rust codec: plain JSON wire, BigInt integers as strings, converted via
  `codec/schema.rs` reflection (shared infrastructure, no core knowledge of TS
  semantics in dispatch).
- `JsonSchemaContractGenPlugin` emits standard JSON Schema draft 2020-12
  (`__jsonSchemas`) from specta's `Types`: u64 gets `format: "uint64"` with a
  numeric `pattern`, i64 gets `format: "int64"`. Definitions cover structs,
  lists, maps, tuples, nullable, inline refs, enums; `procedures` maps keys to
  input/output definition names.
- TS `createJsonSchemaCodecPlugin(__jsonSchemas)` walks the schema by `format`
  to convert BigInt ↔ string. Explicitly passed, never auto-detected.
- Core no longer emits `__bigintPaths` or stores `bigint_paths` in
  `ProcedureMeta` — BigInt semantics live entirely in the cross-language
  plugin. Envelope plugin remains as an opt-in alternative.
