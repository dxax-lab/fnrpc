# fnrpc

## How to work: question everything, especially decisions

Documentation, code comments, and things the user says are all **open to
question** — none is automatically correct. For decision-grade claims (API
shape, architecture, naming, whether an abstraction is needed), do not just
adopt or implement them: look for evidence or discuss the rationale first.
- Before implementing a proposed design, check it against the project's design
  philosophy, actual source, and (where cheap) an experiment or test.
- If an optional property is proposed as a role discriminator (e.g. using a
  `description` field to decide whether a function is an MCP tool), flag the
  conflation before writing code.
- The user values being pushed back on when a proposal is inconsistent; silent
  agreement that later needs reverting is worse than a brief objection.

- Contract generation lives in `fnrpc-contract` crate (NOT core); opt-in. Core has zero specta deps by default; `bigint-schema` is the only opt-in specta feature (runtime BigInt codec). `#[rpc(description = "...", tool)]` — description is generic RPC metadata, tool is bool marker. Enabling `fnrpc-contract` feature on the declaring crate makes the macro emit reflection entries for contract generation.
- specta pinned to `=2.0.0-rc.29` (on crates.io; no `[patch.crates-io]` needed as of 2026-12-10). `specta-serde` (`PhasesFormat`) drives contract generation so `#[serde(rename)]` (incl. enum variant renames) is applied to generated TS; `specta-util`'s `Remapper` rewrites BigInt-style ints to `bigint`. See `gen_ts_client.rs`.
- Features: `default = []` — core has no default features. **Server support (`fnrpc-server`), BigInt schema (`bigint-schema`) and tracing are all opt-in** — server crates forward `fnrpc-server = ["fnrpc/fnrpc-server"]`. Contract generation is NOT a core feature: it lives in the opt-in `fnrpc-contract` crate; enabling the `fnrpc-contract` feature on the crate declaring `#[rpc]` makes the macro emit reflection entries. Core's dependency tree stays free of specta.
- Workspace members: `crates/*`, `benches`, selected `examples/*`, `e2e/fnrpc-axum/server`, `packages/plugins/*`
- Tests:
  - `cargo test -p fnrpc` — core unit + integration tests (78 assertions)
  - `cargo test -p fnrpc --features tracing` — +1 TracingLayer test
  - `cargo test -p fnrpc-web` — 6 integration tests (single/multi router)
  - `cargo test -p fnrpc-web --features file` — +2 static file tests
  - `cargo test -p fnrpc-xitca` — 2 integration tests
  - `cargo test -p fnrpc-axum` — 3 integration tests
  - `cargo test -p fnrpc-mcp` — MCP stdio + HTTP e2e + server-initiated requests (sampling primitive)
  - `cargo test -p fnrpc-cli` — CLI subcommand generation + e2e
  - `cargo test -p fnrpc-runtime` — e2e WS via Protocol abstraction (WsProtocol impl)
  - `cargo test -p fnrpc-ws` — 13 integration tests (unary/stream + client + bidi)
  - `cargo test -p fnrpc-codec-envelope` / `fnrpc-codec-json-schema` / `fnrpc-codec-grpc` — plugin tests
- Regenerate bindings: `cd examples/tauri-solid-tanstack/src-tauri && cargo run --bin gen-fnrpc`
- Release process (Changesets-driven, Rust versions derived from the TS package — do NOT hand-publish): see [`.agents/release.md`](.agents/release.md)
- Codec binding (compile-time, crate-wide) → `.agents/codec-erasure-design.md`: `fnrpc::set_codec!(MyCodec)` generates `crate::__FnrpcCodec`, used by both `#[rpc]` and `router!`; true bytes↔T, zero erasure
- Contract generation → `crates/fnrpc-contract` (TS bindings, JSON Schema, ContractGenPlugin). Core only stores neutral `ProcedureMeta` + inventory; macro emits reflection entries when `fnrpc-contract` feature is on.
- `router!(Ctx, layer: [Layer1, Layer2])` — inventory router with middleware layers; wire codec declared crate-wide via `fnrpc::set_codec!(MyCodec)` (see Codec binding below); no hidden token needed
- Architecture, API, patterns → `SUMMARY.md`
- Benchmark guide → `.agents/benchmark-guide.md`
- Roadmap → `ROADMAP.md`
- Local reference notes → `.agents/learn.local.md` (oRPC / orpc-rs / specta source paths, wire protocol)
- Comparison notes → `.agents/comparison/` (WS protocols: fnrpc / Effect RPC TS / id_effect_rpc; allocation methodology)
- Local design notes → `.agents/raw-handler-response.md` (raw handler status/headers), `.agents/route_bytes-allocation.md` (dhat call-path analysis)
- Plugin system (codec / contract-gen / build-time plugins) → `.agents/plugin-design.md`
- Codec erasure design (inventory + pluggable codec) → `.agents/codec-erasure-design.md`
- Built-in plugins → `packages/plugins/` (one crate per plugin: `codec-envelope`, `codec-envelope-client`, `codec-json-schema`, `codec-grpc`)
- Allocation benchmarks: `cargo run -p benches --bin dhat_compare --features dhat-heap -- [name] [n]`

## Design philosophy

fnrpc is inspired by **Next.js Server Functions** and **TanStack Start Server Functions**, NOT tRPC.

`#[rpc]` is the unified unary procedure macro (default HTTP POST). Multi-parameter handlers get a generated named input struct so parameter names survive into the wire format (`{a, b}`), TS contract, and CLI flags — single-parameter handlers keep their original input type. Query vs
mutation is a client-side choice (TanStack hooks); there is no `KIND =
"query"/"mutate"` split. `#[rpc_query]` / `#[rpc_mutate]` remain as identical
aliases. `#[rpc]` also handles streams: a sync fn returning `impl Stream<Item = T>` is
registered as a subscribe. Streams use kind `"subscribe"`. `#[rpc(method = "get")]`
opts into GET. `#[rpc_query]`/`#[rpc_mutate]`/`#[rpc_subscribe]` are aliases.

Key differences from tRPC:
- No central router/procedure registry — each function is independently importable and callable
- No query/mutate distinction on server or client — clients call the same-named Rust function directly (`agent_add(req).await`); `#[rpc]` generates the client wrapper. The wire key/method are internal to that wrapper, never written by callers.
- The `RpcRouter` exists only as a server-side collection for HTTP transport; on the client, you just call functions
- `query`/`mutate` on the server side are just semantic hints (default HTTP method), not architectural boundaries

## Architecture

```
fnrpc (core)
├── middleware.rs        — RpcService, RpcLayer, PipelineT, combinators
├── middlewares/         — built-in middleware implementations
│   ├── hook.rs         —   HookLayer (before/after hooks)
│   └── tracing.rs      —   TracingLayer (structured logging)
├── router.rs           — RpcRouter, RpcRouterBuilder, InnerService
├── handler.rs           — RpcFn, RawRpcFn, Handler enum
├── handler/rpc_output.rs — RpcOutputFn, RpcOutputHandlerFn (route_raw)
└── output.rs           — RpcOutput, HttpInfo (framework-agnostic output)

fnrpc-ws                — WebSocket transport; owns the WS frame protocol
fnrpc-web               — standalone HTTP server on xitca-http
├── App::new()          — single router, zero Box::pin
└── App::build()        — multi router (RPC + static files), one Box::pin

fnrpc-xitca             — integration with xitca-web
└── FnrpcState + handle — mount fnrpc into xitca-web App

fnrpc-axum              — integration with Axum
└── FnrpcState + handle — mount fnrpc into Axum Router
```

## Crate dependency

```
fnrpc-macros → fnrpc → fnrpc-web
                    → fnrpc-xitca
                    → fnrpc-axum
```

## Benchmark results (dhat, per 1000 ops)

| Benchmark | fnrpc-web | fnrpc-xitca-web | fnrpc-axum | xitca-web | axum |
|---|---|---|---|---|---|
| echo_get | **926B, 9blks** | 1,378B, 12blks | 2,481B, 25blks | 1,048B, 8blks | 2,373B, 20blks |
| echo_get + mw | **926B, 9blks** (zero) | — | — | 1,048B, 8blks | — |
| echo_get (multi + static) | **1,126B, 11blks** | — | — | 1,048B, 8blks | — |
| noop_raw | **96B, 2blks** | 496B, 4blks | — | 176B, 2blks | — |

- fnrpc-web single router: fastest path (926B vs xitca-web 1,378B, axum 2,481B)
- fnrpc-web multi router: 1,126B
- fnrpc-web noop_raw: **96B, 2blks** — matches the theoretical minimum (Handler::call directly)
- fnrpc-xitca-web: xitca-web framework tax (+452B vs fnrpc-web)
- fnrpc-axum: ≈ axum native (+108B, mostly Path+RawQuery extractors)

Re-verified 2026-12-10 with default bare-JSON codec (benchmark URI fixed to hit the real handler; content_type moved to a compile-time constant on RpcOutput); see `.agents/benchmark-guide.md`
for the full 9-scenario table (echo_post, subscribe, sse) — all are memory-baseline
constraints for any refactor.
- **fnrpc-web is 2.8× more allocation-efficient than axum**
