# WebSocket protocol feature comparison

Sources (local checkouts):

- fnrpc: `/home/aa/repos/env_ls/fnrpc` (this repo)
- Effect RPC (TS): `/home/aa/repos/server_ls/learn_ls/effect/packages/effect/src/rpc/`
- id_effect_rpc (Rust): `/home/aa/repos/server_ls/learn_ls/id_effect/crates/id_effect_rpc/`

## Feature matrix

| Feature | Effect RPC (TS) | id_effect_rpc (Rust) | fnrpc-ws |
|---|---|---|---|
| Multiplex by call id | yes (`RequestId`) | yes (`CallId`) | yes (`u64 id`) |
| Unary call | yes | yes | yes |
| Server streaming | yes | yes | yes (`Chunk`/`End`) |
| Client backpressure | `Ack` per chunk (`supportsAck`) | credit window (`Hello.window`, `Grant`) | `ack_mode` + `WsRequest::ack` |
| Interrupt | `Interrupt` + interruptors | `Cancel` | `cancel` / `interrupt(reason)` |
| Half-close | `Eof` | `End` | `WsRequest::eof` (per-call + connection-level) |
| Heartbeat | `Ping`/`Pong` + timeout | application `Ping`/`Pong` | `ping`/`Pong` + liveness timeout (`Heartbeat`) |
| Reconnect | `retryTransientErrors` + `retryPolicy` | no client-side retry in WS client | `RetryPolicy` (Never/Fixed/Exponential) |
| Protocol negotiation | no | `Hello` (codec/max_frame/window/session) + subprotocol | `hello` -> `Hello{codec,max_frame,window,session}` |
| Bidirectional stream | no | yes (`WsCall::send`/`next`) | `WsRequest::item` + `BidiFn`/`BidiRegistry` |
| Resume | no | `Resume{session, calls:[{id,cursor}]}` + `Cursor` | `resume(session, calls)` with in-memory chunk buffer |
| Binary codec | via `RpcSerialization` pluggable | postcard (`idrpc.postcard.v1`, typed codecs) | codec bytes carried as JSON string; postcard not implemented |
| Binary codec | via `RpcSerialization` pluggable | postcard (`idrpc.postcard.v1`, typed codecs) | codec bytes carried as JSON string via `from_utf8_lossy`; binary codecs are lossy |

### How id_effect_rpc solves binary codecs over WS

No UTF-8 conversion at all — the codec determines the **WS message kind**:

- JSON codec (`idrpc.json.v1`) → every frame is `Message::Text`, a JSON object
  whose `payload` is a JSON value.
- postcard codec (`idrpc.postcard.v1`) → every frame is `Message::Binary`, the
  **whole frame** serialized with postcard. `encode_frame(Frame<Vec<u8>>)` /
  `decode_frame(bytes)` in `codec/postcard.rs`; typed codecs for each procedure
  come from `RpcGroup` (`WireSchema::with_serde` bridges), so the client knows
  how to encode input / decode output without a self-describing format.
- The codec is negotiated at connection level in `Hello`, then fixed for the
  connection; a server that cannot serve postcard refuses the upgrade (415),
  never silently falls back to JSON.

So there is no "binary payload inside a JSON string" case: binary codecs get
binary frames end-to-end. fnrpc currently uses `String::from_utf8_lossy` on
`input`/`data`, which corrupts protobuf/postcard bytes. Adopting id_effect's
model means: codec-aware frame encoding (JSON text vs binary frame) plus
connection-level codec negotiation. Our `Hello` frame already carries a
`codec` field, so the negotiation half exists; the frame-encoding half does not.

### Effect RPC (TS) serialization

`RpcSerialization` is a pluggable service (`packages/effect/src/rpc/RpcSerialization.ts`):
`json`, `ndjson`, `jsonRpc`, `ndJsonRpc`, and `schemaBinary`. `SchemaBinary`
(`packages/effect/src/encoding/SchemaBinary.ts`) is a compact codec derived
from the encoded side of a Schema: row runs, string back-references for
schema evolution, and an optional fingerprint mode (8-byte layout hash,
positional layout, smaller frames but requires identical layouts). Like
id_effect_rpc's postcard support, serialization is negotiated/configured
per-connection and is independent of the transport.

### fnrpc-specific note: both ends are Rust

fnrpc's main target is Rust↔Rust. The `WsIo` trait is already a raw byte
channel (`Vec<u8>`) and adapters already send `Message::Binary` — so the
transport imposes no UTF-8 constraint. The loss is purely in the serde
representation of `WsRequest.input` / `WsResponse.data` (`String` built with
`from_utf8_lossy`).

Since both ends are Rust, the simplest fix is to encode the **whole frame**
with postcard (serde derives already exist) into a binary WS message, selected
via the existing `Hello.codec` negotiation, while keeping the JSON text frame
for TS clients. Unlike id_effect_rpc, no typed codec bridges are needed for
the frame envelope itself — serde derive suffices. Payload codecs (JSON,
protobuf, postcard) remain opaque bytes inside the envelope and need no
UTF-8 conversion.

**Correction — no WS-specific codec abstraction is needed.** `CodecPlugin` is
already transport-independent: it is bound into `RpcRouterBuilder<Ctx, C>` and
all transports (HTTP incl. its SSE streaming response form, WS) dispatch
through the same `router.dispatch_call()`. SSE is not a separate transport.
Payload codecs are shared; only the WS **frame envelope** is WS-specific. The
lossy conversion is in `WsRequest.input` / `WsResponse.data` being `String`
fields built with `from_utf8_lossy`, while `RpcStatusCodec`/`CodecPlugin` produce raw
`Vec<u8>` (e.g. `GrpcCodecPlugin::encode_frame` returns protobuf bytes).

So the real choice is narrower than a pluggable frame-codec trait:
1. Make binary codec plugins emit UTF-8-safe payloads (e.g. base64) — no WS
   change, TS-compatible, but codec plugins become transport-aware.
2. Add a binary-frame variant to the WS envelope only — keeps codec plugins
   transport-independent, changes one WS-specific place (similar to socket.io
   attachments or socketioxide's msgpack parser, but only for the envelope).

socketioxide's `Parse` trait looks like a frame codec, but its `Packet` *is* the
transport format; fnrpc already has `CodecPlugin` for that role. Do not add a
second codec abstraction.

### How Effect RPC makes codec and transport orthogonal

Effect RPC has **two independent services**:

- `RpcSerialization` (`RpcSerialization.ts`): the wire encoding — json,
  ndjson, jsonRpc, ndJsonRpc, schemaBinary. Provides `makeUnsafe() -> Parser`
  (`decode(data)`, `encode(msg)`), `contentType`, `includesFraming` (whether
  the serialization does its own message framing), and `codecFor` (the
  schema codec for payload holes).
- `Protocol` (`RpcClient.ts:935`, `RpcServer.ts:1196`): the transport —
  http, socket, websocket, stdio, worker. Every `makeProtocol*` / `layerProtocol*`
  yields `RpcSerialization.RpcSerialization` from the Effect context, so any
  transport composes with any serialization; `Protocol.codecFor` re-passes the
  serialization's `codecFor` so payload codecs stay with the serialization,
  not the transport.

That is the clean answer to "can I change codec and change transport
independently": yes, because encoding and transport are separate injected
services, and the payload codec is derived from the serialization layer.

fnrpc has the analogous split already: `CodecPlugin` is bound into the router
(payload codec, transport-independent) and `WsIo` is the transport adapter.
The only missing piece is not a new codec layer — it is that the WS envelope
currently hardcodes a JSON `String` representation for codec-produced bytes.
fnrpc now has that binary-payload variant: `WsPayload` serializes valid UTF-8
bytes as a plain JSON string (historical wire format) and other bytes as
`{"b64":"..."}`. Codec plugins still emit raw `Vec<u8>` and stay transport-
independent; only the WS envelope handles the UTF-8 concern. This gives the
same orthogonality as Effect: change codec via router, transport via adapter.

### socket.io (cloned at `/home/aa/repos/lib_ls/learn_ls/socket.io`)

socket.io-parser protocol v5 handles binary by **attachments**: a packet whose
data contains binary is encoded as `BINARY_EVENT`/`BINARY_ACK`; the binary
values are extracted (`deconstructPacket`), replaced with
`{"_placeholder": true, "num": N}`, and `attachments: N` is set. The encoder
then emits the JSON packet string followed by N raw binary WS frames;
`BinaryReconstructor` puts them back on decode. Non-binary packets stay a
single JSON text frame.

This is more machinery than fnrpc needs: fnrpc's payload is a single opaque
byte blob, not a nested object tree with several binary leaves. The relevant
idea is simply "JSON header frame + separate binary frame for payload" (or,
since both ends are Rust, just postcard-encode the whole frame).

### socketioxide (Rust socket.io server, cloned at `/home/aa/repos/lib_ls/learn_ls/socketioxide`)

The Rust implementation makes the parser a **pluggable trait**:
`socketioxide_core::parser::Parse` with `encode(packet) -> Value`,
`decode_str`, `decode_bin`, `encode_value`, `decode_value`. Default
`CommonParser` implements the standard JSON + attachments protocol. The
optional `msgpack` feature enables `MsgPackParser`, which msgpack-encodes the
**whole packet into one binary frame**; `decode_str` simply returns
`UnexpectedStringPacket` — once msgpack is selected, every frame is binary,
there is no mixed string/binary mode. Both peers select the same parser via
feature flags.

This is the mature version of the design fnrpc needs for its Rust-client
binary-codec scenario: a frame-codec abstraction where JSON is one impl and
postcard/msgpack is another, selected by both ends. fnrpc already has a
frame type (`WsRequest`/`WsResponse`, serde-derived) and a codec negotiation
field (`Hello.codec`); what is missing is the frame-codec abstraction itself
and routing incoming bytes to `decode_str` vs `decode_bin`.
| TLS | via `Socket` layer | built-in rustls + custom CA + platform verifier | `tls` feature + `connect_wss` (platform roots) |
| Frame size limit | no | `max_frame` from Hello + fuzz tests | `MAX_FRAME_BYTES` enforced on recv |

## Effect RPC (TS) heartbeat implementation

`makePinger` in `RpcClient.ts:1452-1490`:

- `pingInterval` defaults to 5s; `pingTimeout` defaults to the interval.
- State: `lastSeen` timestamp, `awaitingResponse` flag, a `Latch`.
- A forked forever loop ticks every `pingInterval`:
  - if `awaitingResponse && now - lastSeen > timeoutMillis` -> open the latch;
  - else set `awaitingResponse = true` and write a ping frame.
- `onFrame()` runs on **every decoded frame** (not just Pong), refreshing
  `lastSeen` and clearing `awaitingResponse`.
- `pinger.timeout` (latch.await) is raced against the socket read loop. On
  timeout the socket is cleaned up, `onPingTimeout` fires, and in-flight calls
  fail with `SocketReadError`.

Key insight: "any decoded frame counts as liveness" — a server that keeps
pushing data is never declared dead even if it never answers a ping explicitly.
fnrpc now implements the same liveness model in `Heartbeat`: any decoded
frame refreshes `last_seen`, and a missing frame within `timeout` after a
ping breaks the socket and triggers reconnect.

## id_effect_rpc resume model

- `Hello.session` binds a connection to a session id.
- `Cursor` = `c1.<base64(source:u8 || position:u64-be)>`;
  sources: `Events` (global event position) and `Sequence` (per-session seq).
- `Resume{session, calls:[ResumeCall{id, cursor}]}` replays from a cursor.
- Resume authority is the `SessionId`, not the cursor (cursor is opaque, not a
  capability). Bound to the principal that created the session.

fnrpc's default `InMemorySessionStore` keeps the last 1024 chunks per call
and replays after a cursor across connections; the store is pluggable for
durable backends.

## Cross-connection resume: Effect TS has no such feature

Effect RPC (TS) deliberately keeps durability out of the transport. When a
TS user needs "continue after reconnect", the standard answer is layered:

1. **RPC transport**: `retryTransientErrors` + `retryPolicy` reconnect the
   socket. Crucially the retry only applies to `SocketOpenError` (failure to
   open a connection), not to a call that was already executing. When the
   socket dies, in-flight calls fail via `broadcastError` / `SocketReadError`;
   only *new* calls succeed. There is no stream resume at this layer — this
   is connection retry, not durable execution.
2. **`@effect/cluster`** — but note its purpose is **sharded distributed
   parallelism**, not client resume. Entities are assigned to shards and
   runners; `MessageStorage` persists requests/replies so a request abandoned
   by one runner can be redelivered to another (server-side failover). A
   redelivered request is deduplicated and its stored reply returned —
   idempotency, not byte-level stream replay.
3. **Durable workflows** (`ClusterWorkflowEngine`) — workflow executions,
   signals, and resumes are persisted cluster entity messages. This is
   server-side durable execution: the workflow continues regardless of any
   client connection.

So Effect's philosophy is: **RPC is a transport; durability belongs to the
application/cluster layer**. It does not put session/cursor state in the
protocol. `packages/effect/src/cluster/` is built *on top of* the RPC layer
(`Entity.ts`, `Runners.ts`, `Sharding.ts` import `rpc/RpcClient`/`RpcServer`),
but its durability exists for **server-side failover and distributed
execution**, not for continuing a client's stream across a reconnect.
There is no Effect API for "client reconnects and resumes a dropped stream".
Verified in `RpcClient.ts`: socket failure calls `broadcastError`, which
`clearEntries(Exit.die(...))` — every in-flight stream queue is failed with
`ClientProtocolError`; no cursor/position is recorded and nothing is replayed.
After reconnect the client can only issue new calls. So fnrpc's `Resume` is a
feature Effect RPC does not have at all.

What a TS user actually does instead: every RPC call is an
`Effect<A, RpcClientError>`, so they wrap the call in `Effect.retry` with a
`Schedule` (the library itself does this at the transport layer for
`SocketOpenError` only). On a dead socket the call fails, and retrying means
**re-issuing the whole call from scratch** — for a stream that means
re-subscribing and receiving all items again, unless the application builds
its own dedup/cursor logic around the results.

### Real-world evidence: T3 Code

T3 Code (`/home/aa/repos/ade_ls/learn_ls/t3code`) is a heavy Effect RPC user.
Its client-runtime implements durable subscriptions in
`packages/client-runtime/src/rpc/client.ts:302-500`:

- `subscribeDynamicMapped` watches session changes with
  `SubscriptionRef.changes(supervisor.session)` and `Stream.switchMap`; a new
  session (i.e. reconnect) automatically re-subscribes every stream.
- A stream that fails on a *healthy* session is also re-subscribed, with
  backoff (`retryAfter` / `streamFailureRetries`).
- The test named `resumesOnTheSameSession` (`client.test.ts:342`) asserts
  `subscriptions === 2` and that the second subscription emits a fresh
  `resumedValue` — i.e. the stream restarts from the beginning. There is no
  cursor or item-level replay anywhere.
- One special case: `searchThreadStream` is deliberately *not* re-subscribed
  on a healthy session; it parks until the next session to avoid an infinite
  search.

So even a sophisticated Effect RPC user implements "resume" as
**resubscribe-from-scratch plus app-level state reconciliation**, not as
protocol-level stream continuation.

id_effect_rpc (Rust) made the opposite choice: it pushes durability down
into the WS protocol (`Hello.session`, `Cursor`, `Resume`), which requires the
server to maintain a session store and replay buffered chunks.

Client-side stream resume is **not in the library at all**. It is demonstrated
in `examples/with-ws-resume`: the application records stream items in its own
store and exposes a `replay(cursor)` subscription; a reconnecting client calls
that procedure. This keeps `fnrpc-ws` minimal and, crucially, means users who
resubscribe-from-scratch (like T3 Code) pay zero resume cost. It also gives
applications full control over the store (memory, Postgres, Redis, ...).


### The local answer: aa-workflow

There is already a Rust durable-execution engine at
`/home/aa/repos/lib_ls/aa-workflow` (Rust counterpart to TanStack Workflow /
Effect's `ClusterWorkflowEngine`):

- Code is the DAG: `ctx.step(id, f)` is the only checkpointed side effect;
  the engine replays the handler from the start on each drive, short-circuiting
  successful steps by `step_id`.
- `RunStore` is the persistence contract: `append_event(run_id,
  expected_next_index, event)` with optimistic concurrency, `get_events`,
  `subscribe` (replay from an index + live tail), and buffered signals.
  Postgres and in-memory stores exist.
- Reusing `run_id` in `RunWorkflowOptions` means resume.

But be careful with the analogy. aa-workflow (like `ClusterWorkflowEngine`)
is **server-side durable execution** — it keeps a workflow running across
runner failures. fnrpc's `Resume` is a **client-side stream replay** — a client
reconnects and wants the rest of a dropped stream. These are different problems:

| Concern | Effect / aa-workflow | fnrpc WS resume |
|---|---|---|
| Server execution survives failure | `MessageStorage` / `RunStore` | not related |
| Client stream survives reconnect | **no such API** | `Resume{cursor}` (this repo) |

The fields do look similar (`run_id` vs `session`, event index vs chunk `seq`,
`subscribe(from_index)` vs `Resume(cursor)`), but the similar shapes solve
different problems. If a fnrpc user needs durable *server* execution, they can
put aa-workflow behind a procedure (the procedure drives a workflow and streams
its events). If they need client-side stream resume, that stays in fnrpc.
Do not conflate the two by trying to make aa-workflow be fnrpc's session store.

## Gaps worth closing (in rough priority order)

1. postcard codec plugin (codec-layer concern, not WS transport).
2. Durable session store backend (fnrpc's default is in-memory; a durable
   backend can be supplied by implementing `SessionStore`). (codec-layer concern, not WS transport).

Done since this note was written: ping timeout detection (liveness from any
frame, per TS Effect RPC), `MAX_FRAME_BYTES` enforcement on recv, and `Eof`
half-close (per-call drops the bidi item sender so the handler ends normally;
id=0 marks the connection closed to new calls while existing ones finish).

## File transfer / uploads

Effect RPC has no built-in file-upload mechanism. `Protocol.supportsTransferables`
is true **only** for the worker transport (JS `Transferable` / zero-copy
ArrayBuffer between workers); HTTP, socket, and websocket protocols report
`false`. Large payloads are expected to go through a separate HTTP endpoint.

Real-world evidence — T3 Code (`/home/aa/repos/ade_ls/learn_ls/t3code`):
- The RPC `attachmentsCreateUploadUrl` (`apps/server/src/ws.ts:3359`) only
  **signs an upload URL** (`issueAttachmentUploadUrl`).
- Actual bytes go to an independent HTTP route
  `/api/attachments/upload/...` (`ATTACHMENT_UPLOAD_ROUTE_PREFIX` in
  `apps/server/src/assets/AttachmentUpload.ts`).
- RPC messages carry only attachment metadata (id / name / mimeType /
  sizeBytes) from `packages/contracts/src/assets.ts`.

So the control-plane-via-RPC + data-plane-via-HTTP split is what a heavy
Effect RPC user actually does. fnrpc does not need a file-transfer feature in
the RPC/WS layer to match this; a signed-URL pattern works the same way.

The same split applies to **server-to-client** file delivery: RPC returns a
signed asset URL (`ASSET_ROUTE_PREFIX = "/api/assets"` in
`AssetAccess.ts:77`, token TTL 1 hour) and the client fetches bytes over plain
HTTP — `assetFileResponse` / `assetResponseHeaders` in `http.ts` set
`Content-Type` and `Content-Disposition`. Uploads and downloads are symmetric:
RPC = control plane (sign URLs, metadata), HTTP = data plane (bytes).

## Effect MCP is built on Effect RPC

Effect's MCP implementation (`packages/effect/src/ai/McpClient.ts`,
`McpServer.ts`, `McpProtocol.ts`) is a large real-world validation of the
orthogonal RPC design:

- Each MCP protocol version defines its message set as **RpcGroups**:
  `McpSchema.ClientRpcs`, `ClientNotificationRpcs`, `ServerRequestRpcs`,
  `ServerNotificationRpcs` (see `internal/mcpProtocol/v2026_07_28.ts:747`).
- The server runs them with `RpcServer.make(clientRpcs, ...)` (`McpServer.ts:2584`);
  reverse-direction calls use `RpcClient.makeNoSerialization(...)` (`:1199`).
- Serialization is a custom `RpcSerialization` service derived from
  `RpcSerialization.jsonRpc({ controlMessages: false })`
  (`mcpJsonRpcSerialization`, `McpServer.ts:3232`) — the same pluggable
  serialization used by plain Effect RPC.
- Transport is independent: `stdio`, `http`, and `custom` layers
  (`McpClient.ts:958` `Transport` interface; `McpServer.ts` layerHttp/layerStdio).
- Client `callTool` returns tool-reported errors as **results**; with a schema
  they become a typed `ToolError` reason preserving the original result — same
  "typed error as data" idea as fnrpc's `RpcError`.

So MCP — a protocol with multiple versions, bidirectional requests,
notifications, and several transports — is expressed entirely as RPC groups +
serialization + transport. fnrpc's `RpcFn` + `CodecPlugin` (payload codec) +
transport adapter + typed error envelope is the Rust counterpart of this
architecture.

## Why Effect expresses transports as Layers

In Effect, `Layer<ROut, E, RIn>` (`Layer.ts:1-14`) is a **construction recipe
for dependency injection**: `ROut` = services provided, `RIn` = services
required, `E` = errors during construction. Layers manage scoped resources,
memoize shared services, and compose.

The transport is **not** the Layer itself — the runtime transport is a service
object (e.g. `McpClient.Transport` at `McpClient.ts:958`, with `request` /
`notify` / `isCallable`). The Layer is how that service is **built and wired**:

- `McpServer.layer` returns `Layer<McpServer | ..., ..., RpcServer.Protocol | ...>`
  (`McpServer.ts:2684`) — it *requires* a `RpcServer.Protocol` as input (RIn).
- `layerHttp` / `layerStdio` build that Protocol and register with `HttpRouter`
  or spawn a subprocess; you inject them with
  `Layer.provide(layerProtocolHttp(...))`.
- Transports have lifecycle (bind port, spawn process, accept connections) and
  dependencies (HttpRouter, SocketServer) — exactly what Layer's scope and RIn
  model. They are composable and memoizable (one HTTP server, many consumers).

So "transport is a Layer" really means: the transport's **construction and
injection** is a Layer; its **runtime behavior** is a service object. Rust has
no equivalent of Layer — fnrpc models this with explicit adapters
(`WsIo`, `fnrpc-web` / `fnrpc-axum` / `fnrpc-xitca` handlers) constructed in
`main`. The tradeoff: Effect gets compile-time dependency wiring and scoped
lifecycle; fnrpc gets zero-cost concrete types with no DI machinery.

## Serialization is a Service + Layer too; naming if fnrpc adopted assembly

Effect's `RpcSerialization` is a `Context.Service` (runtime object with
`makeUnsafe` / `contentType` / `codecFor`). Its constructors
`layerJson` / `layerNdjson` / `layerJsonRpc` / `layerSchemaBinary` are
`Layer.succeed(RpcSerialization)(json)` — the service wrapped as an injectable
layer (`RpcSerialization.ts:683-746`). So Effect uses the same Service + Layer
mechanism uniformly for serialization, protocol, and transport — "Layer" is
the injection mechanism, not a particular runtime concept.

If fnrpc introduced an assembly/DI mechanism, `Layer` is a bad name because
`RpcLayer` already means middleware (`HookLayer`, `TracingLayer`). Suggested
naming from the **construction/assembly perspective**:

| Effect | fnrpc suggestion |
|---|---|
| `Layer<ROut,E,RIn>` | `Provider<Provides, Requires>` (or `Assembly`) |
| `layerProtocolHttp` | `http_transport()` |
| `Layer.provide` | `.provide(...)` / `.install(...)` |
| `Layer.succeed` | `Provider::fixed(service)` |

Recommendation: **do not introduce it yet**. fnrpc's dependency graph is
shallow (router + codec + transport) and Rust generics already express the
assembly (`RpcRouterBuilder<Ctx, C>` where C is the codec). A DI mechanism
would add concepts against fnrpc's zero-cost philosophy. Revisit only if a
combinatorial surface appears (e.g. MCP server: multiple protocol versions ×
serializations × transports) where compile-time assembly pays for itself.
