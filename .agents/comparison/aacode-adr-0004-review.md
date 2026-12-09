# Review: aacode ADR 0004 ("keep WS + serde enum, don't migrate to fnrpc")

Source: `/home/aa/repos/ide_ls/aacode/docs/decisions/0004-ws-serde-over-fnrpc.md`
(accepted 2026-11-29). Reviewed 2026-12-08.

## The ADR's core premise is wrong

ADR 0004 rejects fnrpc mainly because "both ends are Rust (GUI is iced), so
fnrpc's core TS-type-generation value is unused." But aacode's actual
architecture target is **t3code-like**, per
`/home/aa/repos/ide_ls/aacode/docs/architecture-boundaries.md:8`:

> t3code provide the architectural shape: an independent server process holds
> environment/projects/sessions; clients sync state over WS and consume thread
> events via subscriptions; multiple clients can connect to one server.

That is exactly the set of needs fnrpc covers — see `t3code-requirements.md`
in this directory: unary calls, server streams, ack backpressure, interrupt,
heartbeat, reconnect, middleware/ctx, typed contracts, binary payloads, and
signed-URL file transfer. If fnrpc covers t3code's RPC/WS needs, it covers
aacode's *target* needs too. "Both ends are Rust" removes one benefit (TS
bindings) but does not remove the others.

## ADR 0004 claims that are now stale

| ADR claim (2026-11-29) | Status 2026-12-08 |
|---|---|
| "no WebSocket server implementation anywhere in the repo" | fnrpc-ws exists: `WsIo` + TungsteniteIo/AxumWsIo/XitcaWsIo |
| "no Rust typed client" | `fnrpc_ws::client::WsClient` exists (call/bidi/ping/retry/heartbeat) |
| "transports only HTTP GET/POST + SSE + Tauri IPC" | WS transport added |
| "type system relies on specta::Type" | specta lives in the opt-in `fnrpc-contract` crate; core `default = []` has zero specta deps (only `bigint-schema` opt-in pulls it in) |
| "external ACP types can't derive, need Unknown wrapper or wire change" | If TS bindings are off, no specta derive is required; serde codecs remain |
| "SSE reconnect lacks event id" | WS resume/cursor exists (app-level example) |
| "fnrpc unfinished: SSE error protocol mismatch" | SSE path unchanged; needs re-verification |
| "specta depends on git patch" | Still true, but only affects users enabling specta features |

The ADR's own re-evaluation trigger — "fnrpc gains Rust typed client + bidi
transport, and can accept external crate types" — is now met for the first two
conditions (specta optionality affects the third).

## Correction: aacode's client↔server WS is already RPC-shaped, not ACP-shaped

I previously wrote that aacode's WS carries ACP session semantics and cannot
be mapped to fnrpc procedures. That was wrong. Verified in source:

- The client connects to the **server**, not to an agent. The server owns the
  environment/projects/sessions and spawns/discovers ACP agents
  (`architecture-boundaries.md`). ACP session semantics live on the
  server↔agent side; they should not define the client↔server protocol.
- `packages/contracts/src/lib.rs` `ClientMethod` is already a procedure enum:
  wire form `{"method":"...","payload":{...}}` (v5 note: "request payload
  structured"). It contains SubscribeShell/SubscribeThread/SettingsGet/
  ProjectAdd/Prompt/Cancel/... — procedure calls plus subscriptions.
- `SubscribeShell` / `SubscribeThread` already implement the t3code pattern:
  cursor (`after_sequence`), snapshot, replay-or-`snapshot-required`. The
  comments explicitly say "aligned with t3code subscribeShell/subscribeThread".
- ACP domain types (`PermissionPrompt`, `ElicitationPrompt`) appear only as
  **payload fields** inside procedures/events — exactly like t3code uses
  `Schema` types as payloads. That is not "ACP semantics leaking into the
  transport"; it is normal typed payloads.

So the architecture is: client↔server = RPC (procedure + subscribe),
server↔agent = ACP. That is precisely the shape fnrpc supports. The previous
claim that migration would need a "re-modelling exercise from ACP session
state machine to procedures" was incorrect — the modelling is already done.

## What still stands

- aacode's `ClientMethod` is hand-written rather than generated from a schema;
  fnrpc would require registering each as a `#[rpc_*]` function. This is a
  mechanical port of ~50 methods, not a semantic redesign.
- External ACP types still need serde support (but not specta if TS bindings off).
- The decision to use axum Router for HTTP structure remains sound regardless.

## Conclusion

ADR 0004 should be marked **superseded / needs re-evaluation**, not because
the old facts were false at the time, but because its central premise
("Rust-only ⇒ fnrpc has no value") contradicts aacode's stated t3code-like
architecture target, and its factual blockers have been removed. A new ADR is
warranted: re-evaluate fnrpc as the RPC/WS layer for aacode's t3code-like
architecture, with `default-features = false` to avoid specta entirely.

## Would migrating to fnrpc reduce code volume?

Yes, substantially — because aacode has already re-invented part of fnrpc.

Concrete numbers (aacode):

- `packages/contracts/src/lib.rs`: 1757 lines — `ClientMethod` (~29 variants),
  `ServerFrame`, `ThreadEvent`, `ShellEvent`, request structs, response enums.
- `packages/rpc/src/`: 1984 lines across 4 files (`method.rs` 424 lines alone),
  implementing a `Method` trait + 4 declarative macros
  (`value_method!`, `unit_value_method!`, `payload_ack_method!`, `ack_method!`)
  that bind each method's request/response/error at compile time. The file
  header explicitly says it is "aligned with Effect RPC's `Rpc.make`".
- Plus the transport layer: request/response correlation, error decoding,
  subscribe cursor/replay (`snapshot-required`), and dispatch tables.

With fnrpc, the equivalent of each `value_method!` row is just:

```rust
#[fnrpc::rpc_query]
async fn thread_set_title(input: ThreadSetTitleRequest) -> ThreadTitleChanged { ... }
```

- No `ClientMethod` variant to add (the function *is* the method).
- No `Method` impl / macro row (the macro derives request/response/error from
  the signature + `RpcErr`).
- No `ResponseValue` variant or `ResponseResult` wrapping (fNRPC envelopes it).
- No manual request-id correlation, error decoding, or dispatch table.
- Subscriptions become `#[rpc_subscribe]`; the existing cursor/replay pattern
  maps to fnrpc's stream + app-level replay example.

Rough estimate: the 424-line `method.rs` and most of the dispatch/transport
glue (~1000+ lines across `hub.rs`/`lib.rs`) collapse into procedure
definitions plus one `RpcRouterBuilder` registration chain. The remaining
contract structs stay (they are the ACP domain payloads either way). Net
saving is on the order of a thousand lines, plus less type-duplication risk
(one declaration instead of 3-4 places that "三处写偏都编译不过" warns about).

Caveat: this is a code-volume estimate from source inspection, not a port.
The migration still needs to express the ~29 methods and the subscription
events as procedures/streams, and to decide error mapping (`Method::Error` →
`RpcErr`).
