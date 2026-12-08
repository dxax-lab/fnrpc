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
| "type system relies on specta::Type" | specta is optional (`ts-bindings`/`contract-gen`); `default-features = false` gives a specta-free runtime core |
| "external ACP types can't derive, need Unknown wrapper or wire change" | If TS bindings are off, no specta derive is required; serde codecs remain |
| "SSE reconnect lacks event id" | WS resume/cursor exists (app-level example) |
| "fnrpc unfinished: SSE error protocol mismatch" | SSE path unchanged; needs re-verification |
| "specta depends on git patch" | Still true, but only affects users enabling specta features |

The ADR's own re-evaluation trigger — "fnrpc gains Rust typed client + bidi
transport, and can accept external crate types" — is now met for the first two
conditions (specta optionality affects the third).

## Important nuance: t3code WS is RPC, aacode WS is ACP

Verified in source:

- **t3code** WS is pure RPC. `packages/contracts/src/rpc.ts` defines every
  method with `Rpc.make(method, {payload, success, error})` and groups them in
  `WsRpcGroup`; the server dispatches through
  `RpcServer.make(ServerWsRpcGroup, ...)` with
  `{ [WS_METHODS.xxx]: (input) => ... }` handlers, wrapped by
  `RpcScopeAuthorization` / `RpcInstrumentation` middleware. Semantics are
  procedure-call + subscribe — the same model as fnrpc.
- **aacode** WS carries ACP session semantics: `ClientMethod::ElicitationDecide`,
  `PermissionDecide`, `ThreadEvent::PermissionRequested`, etc.
  (`packages/contracts/src/lib.rs`, `packages/apps/cli/src/remote.rs`).
  It is a bidirectional session protocol with a tagged enum, not a procedure
  registry.

So "fnrpc covers t3code's needs ⇒ covers aacode's target needs" holds for the
**transport/RPC capabilities** (unary, stream, ack, heartbeat, reconnect,
middleware, auth, file transfer). It does **not** mean aacode can mechanically
replace its ACP message enum with fnrpc procedures — the ACP session state
machine (session/elicitation/permission turns) would need to be re-expressed
as procedures + streams. That is the real migration design question.

## What still stands

- aacode's WS protocol carries ACP semantics (session/elicitation/permission),
  not fnrpc's procedure-call semantics; migration is not automatic — it is a
  re-modelling exercise, not a transport swap.
- External ACP types still need serde support (but not specta if TS bindings off).
- The decision to use axum Router for HTTP structure remains sound regardless.

## Conclusion

ADR 0004 should be marked **superseded / needs re-evaluation**, not because
the old facts were false at the time, but because its central premise
("Rust-only ⇒ fnrpc has no value") contradicts aacode's stated t3code-like
architecture target, and its factual blockers have been removed. A new ADR is
warranted: re-evaluate fnrpc as the RPC/WS layer for aacode's t3code-like
architecture, with `default-features = false` to avoid specta entirely.
