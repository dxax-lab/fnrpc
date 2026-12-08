# Does fnrpc cover T3 Code's RPC/WS needs?

Sources: T3 Code at `/home/aa/repos/ade_ls/learn_ls/t3code`, fnrpc at this repo.

T3 Code is a heavy Effect RPC user: hundreds of Rpc.make methods in
`packages/contracts/src/rpc.ts`, ~20 stream methods, scope-based authorization
middleware, and a custom durable-subscription layer. It does **not** use
`@effect/cluster` (verified from package.json).

## Capability matrix

| T3 Code need | How T3 Code does it | fnrpc coverage |
|---|---|---|
| Unary calls (most methods) | `Rpc.make` + `call()` | `#[rpc_query]` / `#[rpc_mutate]` + `call()` — covered |
| Server streaming (20 methods) | `Rpc.make` stream + `subscribe()` | `#[rpc_subscribe]` + `Chunk`/`End` frames — covered |
| Interrupt running calls | `Interrupt` frame | `interrupt(reason)` frame — covered |
| Ack backpressure | `supportsAck` per chunk | `ack_mode` + `WsRequest::ack` — covered |
| Heartbeat / liveness | pingInterval + timeout + hooks | `Heartbeat` + liveness timeout — covered |
| Reconnect + retry | `retryTransientErrors` + `RetryPolicy` | `RetryPolicy` (Never/Fixed/Exponential) — covered |
| Method-level auth scopes | `RpcScopeAuthorization` middleware | `RpcLayer` middleware + `Ctx` + `Extensions` — covered (mechanism, not the scope system itself) |
| Instrumentation | `RpcInstrumentation` middleware | `HookLayer` / `TracingLayer` — covered |
| Typed client/server contracts | `Schema` + generated RpcGroup | `specta` type reflection + contract-gen plugins (`ts`/`rust`/`json-schema`) — covered |
| Client stream resume | none in lib; resubscribe-from-scratch in app | none in lib; `examples/with-ws-resume` shows app-level `replay(cursor)` — equivalent |
| Durable execution | not used (no cluster) | not in fnrpc; `aa-workflow` is the local engine if needed |
| File upload (client→server) | RPC signs URL + HTTP POST | RPC procedure + HTTP handler — covered |
| File download (server→client) | RPC returns signed URL + HTTP GET | same — covered |
| Postcard/msgpack payload | not used (JSON only) | `WsPayload` base64 fallbacks make binary codecs lossless — covered ahead of need |

## What is *not* covered / needs app-level work

1. **Auth scope system** — fnrpc gives you middleware + `Ctx`, but T3 Code's
   `AuthScope` declarations and per-method permission checks are an app-level
   concern, not a framework feature in either RPC. Need to build the equivalent
   on top of `Ctx`/`Extensions`.
2. **Typed-error contract** — T3 Code's `Rpc.make` declares typed error schemas;
   fnrpc has `RpcErr` (name/code/message/data). Type-level error contracts are
   weaker, but wire-level is covered.
3. **Hundreds of generated methods** — T3 Code's `WsRpcGroup` is generated from
   schema; fnrpc's `RpcRouterBuilder` is explicit registration. No inventory
   auto-registration for plain RPC (only gRPC auto-register is a ROADMAP item),
   but `#[rpc_*]` macros make each function independently importable, which is
   the fnrpc design philosophy.
4. **Devtools / traces** — T3 Code has `RpcInstrumentation`; fnrpc has
   `TracingLayer`. Equivalent at a high level.

## Verdict

All **protocol-level** capabilities T3 Code uses are covered by fnrpc, plus
binary-codec support and a Rust client. The remaining gaps are app-level
systems (auth scopes, codegen volume, typed-error contracts) that are not
RPC/transport features in Effect either.
