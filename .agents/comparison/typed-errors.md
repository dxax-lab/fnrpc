# Per-method typed errors: Effect RPC vs fnrpc

## Effect RPC

`Rpc.make(tag, { payload, success, error, defect, ... })` declares an
**independent error schema per procedure** (`Rpc.ts:985-1008`):

- `error` defaults to `Schema.Never`.
- `errorSchema` is part of the procedure definition; `Rpc.Error<R>` extracts
  its type. For streams the stream item can carry its own error type
  (`ErrorExitSchema`).
- Server handlers must return an Exit matching that schema; clients get a
  typed error branch. aacode's `Method::Error` (e.g. `ThreadError`) is the
  same idea expressed in Rust.

## fnrpc today

`RpcFn::exec` returns `Result<Self::Output, RpcErr>` (`handler/mod.rs:60`) —
the error type is **fixed** to `RpcErr { name, code, message, data: Value }`.

The `#[rpc_query]` macro handles three return shapes (`macros/src/func.rs:290`):

| Return type | Wire result |
|---|---|
| `T` | `Ok(T)` |
| `Result<T, RpcErr>` | error forwarded as-is (code/message/data preserved) |
| `Result<T, E>` (non-RpcErr) | `RpcErr::internal(e.to_string())` — code is always `INTERNAL_SERVER_ERROR`, structure lost |

`#[rpc_subscribe]` does the same for stream items (`subscribe.rs:256`).
So there is no per-method typed error today: E is flattened into a string.

## Can the error variant "override" RpcErr?

Three options, in increasing order of fidelity and cost:

**A. Keep as-is** — E must be Display; loses structure and code. Fine for
simple string errors, not for aacode's `ThreadError::TitleRolledBack { title }`.

**B. Serialize E into `RpcErr.data` (small change)** — macro converts
`Err(e)` into `RpcErr::new(type_name::<E>(), e.to_string()).with_data(serde_json::to_value(&e)?)`.
The structured error survives in `data` and the TS client can read it, but the
envelope is still `RpcErr`, so it is *not* a typed error branch. Requires
`E: Serialize`. Good pragmatic middle ground.

**C. Generic error on `RpcFn` (true Effect parity)** — add
`type Error: Serialize + RpcType` to `RpcFn`/`RpcSubscribe`, change exec to
`Result<Output, Self::Error>`, and make the wire `Err` frame encode `Self::Error`
directly (not `RpcErr`). Contract-gen would emit the error type alongside the
output, giving a typed client error branch like Effect's. This touches the
trait, codec plugins, all transports, and the TS client — a breaking change
across the stack.

## Recommendation for aacode

Option B first: it preserves aacode's structured `ThreadError` variants in
`RpcErr.data` with a one-place macro change, no wire-format break, and the
TS/Rust clients can still decode it. Option C only if a typed error union in
generated bindings is actually needed (e.g. exhaustive matching in TS).

Note: `RpcErr.data` is `serde_json::Value` and `#[specta(type = Unknown)]`
under contract-gen, so option B's structured data will appear as `unknown` in
TS today; making it typed would require a contract-gen change as well.

## Design update (2026-12-08): why `{"Err":E}` as Output ADT is wrong

An earlier plan made the whole `Result<T, E>` the procedure's Output so serde
would emit `{"Ok":...}` / `{"Err":...}` in the success body. On reflection this
is the wrong abstraction, for three concrete reasons:

1. **gRPC cannot encode it.** `GrpcCodecPlugin` requires `H::Output: prost::Message`
   (`packages/plugins/codec-grpc/src/lib.rs:49,100,108`); `Result<T,E>` is not a
   Message. gRPC errors belong in `grpc-status` trailers (ROADMAP.md:22), not
   in the response body. An Output-ADT design would force every codec to be
   able to encode arbitrary error types — false for protobuf.
2. **Codec and message-semantics get conflated.** Codecs encode Output bytes;
   errors are a different message kind that transports already model
   (HTTP status, WS `Err` frame, gRPC trailer). Putting E in Output assumes a
   single wire representation for all transports, which does not exist.
3. **Double wrapping on the client.** The TS client already has a
   `Result<Ok, Err>` ADT (`types.ts:41-49`) built by the transport from HTTP
   status / WS frame kind. A second `{"Ok"/"Err"}` layer in the body would
   need unwrapping, and framework errors (RpcErr channel) would still use a
   completely different path — two error systems.

## Revised direction: unified error envelope + typed error schema

Model errors the way Effect RPC does: the **wire error shape is uniform**, but
each procedure declares the schema used to decode it.

- Keep `RpcFn::exec -> Result<Output, RpcErr>` and the RpcErr channel intact —
  every transport already knows how to express it (HTTP status, WS `Err`,
  future gRPC trailer).
- For `Result<T, E>` (E ≠ RpcErr), the macro serializes E into
  `RpcErr.data` and uses E's type name (or a declared code) as `RpcErr.code`.
  The structured error travels through the existing error channel — no
  codec/transport changes, works for JSON, envelope, and gRPC alike.
- Contract-gen emits `error: E` for that procedure (decoded from
  `RpcErr.data`), while framework errors remain `RpcErr`. TS client keeps one
  error path; gRPC maps `RpcErr.code` to `grpc-status` later.

This gives type safety and short user code without forcing error types through
codecs that cannot represent them.

## HTTP status belongs to an optional on-error middleware

Three transports currently hardcode `RpcErr.code -> StatusCode` and disagree
(xitca lacks the BAD_REQUEST -> 400 mapping). Error-to-status is transport
semantics, not RPC core. Decision: default framework errors to **500**; provide
an **opt-in** `ErrorStatusLayer` that rewrites `Err(RpcErr)` into an
`Ok(RpcOutput)` carrying the serialized error body plus an explicit status,
using the existing `HookLayer::after` hook (`middlewares/hook.rs:69-74`) which
already receives `&mut Result<RpcOutput, RpcErr>`. Transports then only honour
`out.http.status` (they already do) and stop mapping codes themselves.

## Proposal: an `RpcError` trait implemented by user error types

Question: RpcErr.code is currently an unconstrained `String`, with conventional
values (`BAD_REQUEST`, `NOT_FOUND`, `INTERNAL_SERVER_ERROR`, ...) matched by
string in three transports. User proposed: let error types implement an
`RpcError` trait; fall back to a default for types that do not.

Key Rust constraint: **no specialization**. A blanket
`impl<T: Display> RpcError for T` conflicts with user `impl RpcError for MyError`,
so "auto default + optional override" cannot be expressed that way.

Viable shape:

```rust
pub trait RpcError: std::fmt::Display + serde::Serialize {
    fn code(&self) -> &str { "INTERNAL_SERVER_ERROR" }
    fn data(&self) -> serde_json::Value { serde_json::to_value(self).unwrap_or_default() }
}
```
- Blanket impls for `String`, `&str`, and `RpcErr` itself keep common errors
  working with no user code.
- Custom errors add `#[derive(RpcError)]` (or a one-line manual impl) to opt
  into a custom `code` and structured `data`.
- The `#[rpc_query]` macro requires `E: RpcError` in the generated bound;
  `Err(e)` becomes `RpcErr::new(e.code(), e.to_string()).with_data(e.data())`.
- Contract-gen emits `error: E` from the declared Err type.

Tradeoff vs the user's "no impl → default" wording: with this shape a custom
error still needs a derive/impl, but the *implementation* is empty when the
defaults suffice. Silent fallback for arbitrary types is not possible on
stable Rust, and would hide mistakes anyway — a compile error telling the user
to derive `RpcError` is safer.

This also gives a natural place to eventually turn `code` into an enum:
the trait's `code()` can return a typed `RpcStatusCode` instead of `&str`, and
the transports' `code.as_str()` matches become exhaustive.

## Implemented (2026-12-08)

- `RpcError` trait in `crates/fnrpc/src/error.rs`: `code()` defaults to the
  Rust type name, `data()` defaults to the serialized error, `into_rpc_err()`
  builds the canonical RpcErr. Blanket impls for `RpcErr`, `String`, `&str`.
- `#[derive(RpcError)]` in `crates/fnrpc-macros/src/rpc_error.rs`, with
  `#[rpc_error(code = "...")]` to override the code.
- `#[rpc_query]` / `#[rpc_subscribe]` now convert `Result<T, E>` errors through
  `E::into_rpc_err()`; structured data and custom code survive on the wire.
- `register_fn_typed::<_, E>` records the typed error for contract-gen;
  `ProcedureMeta.error_ts_ref` is emitted as `error: E` in `Procedures`.
- `middlewares::error_status::error_status_layer(mapper)` is an opt-in
  `HookLayer` that rewrites `Err(RpcErr)` into `Ok(RpcOutput)` with an explicit
  status. Default framework error status in all three HTTP transports is 500;
  the optional layer maps `BAD_REQUEST → 400`, `NOT_FOUND → 404` via
  `default_status`, or a user mapper.
- Tests: typed error code/data on the wire (Rust unit + WS end-to-end),
  contract-gen emits the typed error, plain/`Result<T,RpcErr>` still work.

## User-supplied error-code enums without envelope generics (2026-12-08)

A user asked whether generics could let them supply their own error-code
enum. True generics (`RpcErr<C>` / `RpcStatusCode<C>`) would propagate a type
parameter through RpcFn/router/middleware/transports (~36 files). The same
goal is achieved with `Into<RpcStatusCode>`:

- `#[derive(RpcStatusCode)]` on a unit-only enum generates
  `impl From<MyEnum> for RpcStatusCode`.
- Unit variants map to `RpcStatusCode::Custom("VariantName")` (borrowed, zero
  allocation); `#[rpc_status("CODE")]` or `#[rpc_status(code = "CODE")]` maps a
  variant to a standard or custom code.
- `RpcErr::of(error)` builds the envelope from one argument:
  `RpcErr::of(MyCode::TitleRolledBack)`. (`RpcErr::from` cannot be used for
  this because it conflicts with core's `From<T> for T` when `E = RpcErr`;
  `into_rpc_err()` is the equivalent method form.)
- Type safety and exhaustiveness live in the user's enum; the envelope stays
  one concrete type, so no trait/middleware/transport changes are needed.

This is the lightweight answer to "generic Custom": the *user's type* is
generic/flexible, the *wire envelope* is not.
