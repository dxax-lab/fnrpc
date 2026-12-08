# Design philosophy landscape — where fnrpc sits

The user wants to establish fnrpc's foundational philosophy before adding
more abstractions (e.g. whether to introduce a DI/assembly mechanism). This
document maps known schools and states fnrpc's current stance.

## Correction: Layer is dependency management

Effect's `Layer<ROut, E, RIn>` is a **dependency-injection construct**: it
declares what a service provides, what it requires, and its construction
lifecycle (scoped acquisition/release, memoization, substitution for tests).
It is not about "network layers" and not primarily about "construction
perspective" — those were imprecise framings. Its value is DI: replacing
services, managing lifetimes, and composing a dependency graph.

## Known schools (user is familiar with 1–3)

### 1. Vercel / Next.js — framework-as-convention
- **Philosophy**: file-system routing, convention over configuration,
  full-stack integration (Server Functions), framework owns the build/deploy.
- **Type flow**: server functions are callable from client; types via TS
  inference + bundler. Runtime is tightly coupled to the framework.
- **Relevance to fnrpc**: the "Server Functions" idea — import a server
  function and call it directly — is fnrpc's explicit inspiration.

### 2. TanStack (Start / Query / Router) — typed client state
- **Philosophy**: headless, framework-agnostic core with adapters; types
  flow from server to client via contract generation; client owns caching/state.
- **Notable**: TanStack Start Server Functions; Query's cache keys and
  typed query options; no single monolithic runtime.
- **Relevance**: fnrpc's TanStack Query integration and "no .query/.mutate
  on client, just call()" echo this school.

### 3. Effect — typed effects + DI
- **Philosophy**: everything is a composable value (`Effect<R,E,A>`);
  services are injected via `Context` + `Layer`; errors and dependencies are
  in the type; strong emphasis on scoped lifecycle and testability.
- **Protocol/transport**: serialization is a Service (`RpcSerialization`),
  wrapped as a Layer for injection (`layerJson` etc.); transports are
  Protocols provided by Layers (`layerHttp`, `layerStdio`). Effect RPC,
  MCP, and the entire ecosystem are built on these primitives.
- **Relevance**: fnrpc borrows the orthogonality (codec/serialization
  independent of transport) and typed errors, but deliberately avoids
  carrying the DI machinery into Rust.

### 4. Rust ecosystem schools (user less familiar)

#### Tower — Service/combinator composition
- `Service<Request>` + `Layer` (middleware) + combinators. Protocol-agnostic,
  built around request/response. Zero-cost static dispatch via generics.
- fnrpc's `RpcService` / `RpcLayer` / `PipelineT` mirror Tower's combinator
  model. Note: fnrpc's "Layer" means middleware (Tower sense), NOT DI
  (Effect sense) — a terminology collision to be aware of.
- Source: `/home/aa/repos/lib_ls/learn_ls/tower`

#### Axum — extractors + handler functions
- Handlers are plain async functions with extractors; the router is mostly
  type-driven. Minimal ceremony, compile-time checked.
- fnrpc's `#[rpc_query] async fn` + `RpcRouterBuilder` follows this
  "functions as handlers" style.

#### rspc — tRPC-like for Rust (archived)
- Procedure builder with typed input/output, TS bindings. Note: no longer
  maintained; its design is a reference point, not a model to copy.
- Source: `/home/aa/repos/lib_ls/learn_ls/rspc`

#### jsonrpsee — protocol-first Rust RPC
- JSON-RPC 2.0 as a first-class protocol with client/server/macros; separate
  transports (HTTP, WS, IPC). More protocol-centric than fnrpc.
- Source: `/home/aa/repos/lib_ls/learn_ls/jsonrpsee`

## fnrpc's current foundational philosophy (synthesis)

1. **Server Functions, not tRPC** — each function is independently
   importable/callable; no central procedure registry on the client.
2. **Compile-time typed, zero-cost** — generics and traits over runtime DI;
   no `Box::pin` on the hot path; `default-features = false` removes specta.
3. **Orthogonal axes** — procedure (RpcFn) × payload codec (CodecPlugin) ×
   transport (WS / HTTP incl. SSE response form / Tauri IPC) × contract-gen,
   each replaceable. SSE is an HTTP response form, not a separate transport.
4. **Typed errors as envelope + schema** — one RpcErr envelope across all
   transports; per-procedure error schema via `RpcError` + contract-gen.
5. **Transport owns transport semantics** — HTTP status mapping is opt-in
   middleware (`error_status_layer`), not baked into RPC core.
6. **Explicit over implicit** — adapters constructed in `main`, no DI
   container; costs a little wiring but keeps types concrete and direct.

## Open question: DI/assembly mechanism?

Effect's Layer solves a real problem (multi-dimensional composition with
lifecycle), but fnrpc's dependency graph is shallow. Adding a `Provider`/
`Provider` abstraction would conflict with principle 2 and 6 unless a
combinatorial surface appears (e.g. an MCP server with multiple protocol
versions × serializations × transports). Decision: defer, revisit with a
concrete need.
