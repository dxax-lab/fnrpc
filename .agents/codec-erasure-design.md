# Codec binding: final design (2026-12-09)

## History (superseded)

Several erased/Value-based approaches were tried and reverted:
1. `CodecObj` with `decode_value`/`encode_value` — imposed a `serde_json::Value`
   intermediate on every typed conversion.
2. `FrameCodec` (framing-only) — removed `Value` from the trait but hardcoded
   `serde_json` in the adapter, so T's codec still wasn't owned by the codec.
3. Both required elaborate erased machinery (`TypedAdapter`, `RegistrationSink`,
   `register_erased`) to bridge link-time inventory registration with a
   runtime codec type.

All of that is **deleted**. See git history if needed.

## Final design: compile-time codec via `set_codec!`

`#[rpc]` and `router!` cannot pass type information to each other directly —
process macros are expanded independently. The existing `define_ctx!` solves
this with a fixed-path type alias (`crate::__FnrpcCtx`); we use the same trick
for the codec:

```rust
fnrpc::set_codec!(MyCodec);   // generates pub type __FnrpcCodec = MyCodec;

#[fnrpc::rpc]                 // references crate::__FnrpcCodec
async fn add(a: i32, b: i32) -> i32 { a + b }

let router = fnrpc::router!();  // builds RpcRouterBuilder<Ctx, crate::__FnrpcCodec>
```

The alias is resolved at **type-check time**, so placement (before/after
`#[rpc]`) is irrelevant — exactly like `define_ctx!`.

### Consequences

- `CodecPlugin::bind<H>` is called with the concrete codec and concrete `H`
  at compile time — true **bytes ↔ T** codec ownership, no Value, no erasure.
- Inventory registration works: its callback downcasts to
  `RpcRouterBuilder<Ctx, crate::__FnrpcCodec>` and calls the same fast
  `register_fn_in_place`.
- Router-level codec is preserved: one `set_codec!` declares the wire format
  for the whole service.
- Zero runtime overhead; all 9 dhat scenarios unchanged.

### Constraints

- `set_codec!` must be called at crate root in every crate that defines `#[rpc]`
  procedures or uses `router!`. (Analogous to `define_ctx!`.)
- Only one codec per crate (same constraint as `__FnrpcCtx`).
- `router!(codec = MyCodec)` is intentionally rejected with a message pointing
  to `set_codec!`.
