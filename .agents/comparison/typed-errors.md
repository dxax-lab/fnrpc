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
