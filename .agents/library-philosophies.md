# Library design philosophies — the three families and beyond

This is about **library design philosophy**, not RPC or server frameworks.
The user named three families that are clearly distinct worldviews. This
document abstracts each to its core principle, adds Rust-ecosystem examples,
and locates fnrpc.

## The three families (user-named)

### 1. Vercel / Next.js — "the framework owns the world"
Core: convention, integration, and ownership of the full lifecycle
(build → deploy → runtime). The user adopts a worldview; configuration is
expressions of that worldview (file-system routes, server functions).
- Library relationship: you build **inside** it.
- Strength: coherence, zero wiring, end-to-end types by construction.
- Cost: lock-in; the framework's assumptions become yours.

### 2. TanStack — "headless core, bring your own everything"
Core: a library owns **one concern** (state, data, routing) and stays
ignorant of UI, transport, and framework. Adapters connect it to the world.
- Library relationship: you **compose** it with your choices.
- Strength: portable, no framework tax, types flow through contract generation.
- Cost: more assembly; you decide the pieces.

### 3. Effect — "everything is a typed value"
Core: effects, services, errors, streams are all first-class **values** with
types describing requirements (`R`) and failures (`E`). Systems are built by
composing values and injecting dependencies (`Layer` = DI).
- Library relationship: you **program in** it; it is closer to a language
  with a runtime than a conventional library.
- Strength: dependency and failure are in the type; uniform composition.
- Cost: steep learning curve, distinct idioms, pervasive abstraction.

These are three different answers to "what is a library": a **world** to
live in, a **part** to plug in, or a **language** to think in.

## Rust ecosystem — where its libraries sit

Rust's type system and zero-cost ethos push most libraries toward the
TanStack/composable end, but there are recognizable variants:

- **Tower (`Service` + `Layer`)** — composable middleware/combinators with
  static dispatch. "Layer" here = middleware, not DI. A library of
  **building blocks**, not a framework.
- **Axum** — handlers as async functions + extractors; router is
  type-driven. Framework-shaped but thin; it stays close to the std/Tower
  model rather than owning your world.
- **Serde** — the archetypal "headless core": a trait + derive macros,
  zero runtime, format-agnostic. Everything plugs into it.
- **Bevy / Dioxus / Leptos** — closer to family 1: they own an app model
  (ECS, VDOM/reactivity) and you build inside it.
- **Effect-like in Rust?** No direct equivalent. Rust uses traits +
  generics + typestate to put requirements/failures in types, but lacks a
  unified DI/runtime language like Effect. Closest philosophical cousins
  are typestate builders and `async_trait`-free trait designs.

## fnrpc's position

fNRPC is **family 2 (TanStack-like) expressed in Rust idioms**:
- headless core (`fnrpc`), adapters for HTTP (with SSE streaming response),
  WS, and Tauri IPC; transport and codec are orthogonal and replaceable.
  SSE is not a separate transport — it is an HTTP response form
  (`text/event-stream`).
- Server Functions inspiration (family 1's idea) but implemented as
  independently callable functions, not a framework-owned world.
- Typed errors/procedures in the type system (a touch of family 3's spirit)
  but **no DI runtime/Layer** — deliberately, because Rust generics already
  express wiring and the dependency graph is shallow.

Open question the user is exploring: should fnrpc borrow from family 3
(Effect) more deeply — e.g. an explicit assembly/DI mechanism? Current
stance: only if a combinatorial need appears; otherwise it conflicts with
Rust's zero-cost, explicit-wiring norms.

## Design decisions (user-stated, 2026-12-08)

### Writing ergonomics: axum-like, but Rust macros > JS conventions
The user values axum's "plain async function + extractor" ergonomics, and
believes Rust macros give more controllable code-generation than JS-style
convention/configuration (Next.js).  So fnrpc should stay with
`#[rpc_query] async fn` and explicit, readable wiring — not a convention
heavy framework that owns the world.

### Naming: "Layer" is fine for Tower (onion/middleware), wrong for DI
- Tower's `Layer` = middleware wrapping a Service, an onion view. Keep it.
- Effect's `Layer` = dependency injection. The user rejects this name for
  dependency assembly. If fnrpc adds assembly, use a different name
  — do not overload `Layer`. If the underlying concept is identical to
  core's `BorrowState`, do not introduce a second name at all (user correction).

### Dependency assembly lives OUTSIDE core
The core must stay ignorant of transport protocols and assembly, just as
Effect RPC consumes Context/Layer from the base `effect` crate rather than
owning DI (`RpcClient.ts:31`, `RpcServer.ts:29` import Layer; `rpc` is a
consumer, not the owner). Concretely for fnrpc:
- `fnrpc` core: RpcFn, handler, codec trait, router — no assembly concept.
- A separate crate **`fnrpc-runtime`** provides the assembly mechanism and
  wires codecs + transports. ("assembly" is rejected — it reads as "汇编".)
- Transport-specific assembly (HTTP incl. SSE, WS, Tauri adapters) lives in
  their own crates, depending on core + runtime, never the reverse.

This keeps the dependency direction one-way: transports → fnrpc-runtime →
core. Core never imports runtime or any transport, matching the Effect RPC
precedent and preserving fnrpc's zero-cost, transport-agnostic core.

## Role markers vs optional metadata (2026-12-08, user correction)

Do not use optional documentation fields (e.g. `description`) to decide a
function's role (is it an MCP tool?). Two reasons: (1) the metadata is
optional in the protocol, so the mapping is arbitrary; (2) a server may have
some functions that are RPC-only and others that are both RPC and tool —
role must be explicit. Use a dedicated attribute (`#[mcp_tool]`) that emits a
separate registry entry; keep core `RpcRegistration` free of MCP concepts.

I failed to push back when the user first proposed overloading `description`;
the user corrected me. The general rule: when an optional property is proposed
as a role discriminator, flag the conflation before implementing.
