# Decouple serde from RpcFn (2026-12-09) — COMPLETED

## Problem

`RpcFn::Input: DeserializeOwned` / `Output: Serialize` hardcodes serde as the
only serialization mechanism. gRPC's `prost::Message` types don't implement
serde by default, forcing a separate `route_grpc` registration path and
breaking API consistency. The user's question: serde is just one serialization
format — why is it fixed in the handler trait?

## Design: codec-owned bytes↔T, emitted by the macro

Serde and contract generation are orthogonal:
- serde = runtime bytes↔T (codec's job)
- specta::Type = type shape for TS/JSON Schema (contract gen's job, opt-in)

Decouple them completely. `RpcFn` no longer requires serde; it exposes codec
operations as associated functions that the macro implements per procedure,
using the crate-wide codec from `set_codec!`.

### Core trait changes

```rust
pub trait RpcFn<Ctx>: Send + Sync {
    type Input: RpcType;          // no serde bounds
    type Output: RpcType;
    const KEY: &'static str;
    const METHOD: &'static str = "POST";

    // codec-owned bytes↔T, emitted by #[rpc] macro using set_codec!
    fn decode_input(bytes: &[u8], is_get: bool) -> Result<Self::Input, RpcErr>;
    fn encode_output(out: &Self::Output) -> Result<Vec<u8>, RpcErr>;

    fn exec(ctx: &Ctx, input: Self::Input) -> BoxFuture<Result<Self::Output, RpcErr>>;
}
```

### Macro generation

For `set_codec!(JsonCodecPlugin)`, `#[rpc]` emits:
```rust
fn decode_input(bytes, is_get) -> Result<Input, RpcErr> {
    // GET: ?input=<json> path; POST: direct
    serde_json::from_slice/decode...
}
fn encode_output(out) -> Result<Vec<u8>, RpcErr> {
    serde_json::to_vec(out)...
}
```

For `set_codec!(GrpcCodecPlugin)`, the same `#[rpc]` emits prost decode/encode.
No separate `route_grpc` macro — API consistency restored.

### Phases

1. Change `RpcFn`/`RpcSubscribe` traits (remove serde bounds, add decode_input/
   encode_output / decode_stream_item).
2. Update `#[rpc]`/`#[rpc_subscribe]` macros to emit the codec operations
   based on `crate::__FnrpcCodec`.
3. Update codec handlers (`BareJsonHandler`, envelope, json-schema) to call
   `H::decode_input`/`H::encode_output` instead of doing serde themselves.
4. gRPC: implement codec operations via prost; remove `route_grpc` special
   path; `set_codec!(GrpcCodecPlugin)` + `#[rpc]` just works.
5. Contract generation: ensure specta remains opt-in and independent.
6. Verify: all 9 dhat scenarios unchanged; full tests; custom codec test
   showing a non-serde codec (prost-like) works with plain `#[rpc]`.

### Constraints

- All 9 dhat scenarios must stay identical (hard constraint).
- `decode_input`/`encode_output` are associated functions (no self), monomorphized
  into handlers — zero runtime dispatch overhead.
- GET `?input=<json>` handling moves into codec-generated decode_input.


## Outcome

All phases landed. `RpcFn`/`RpcSubscribe` no longer require serde; instead
they expose `decode_input`/`encode_output`/`encode_item` associated functions.
`#[rpc]` emits these using `crate::__FnrpcCodec` via `CodecOps` /
`CodecStreamOps`. Each codec implements those traits with its own bounds:
- JSON: `DeserializeOwned` / `Serialize`
- Envelope: + `specta::Type`, BigInt schema transforms, full `{json,meta}` envelope
- JSON Schema: + `specta::Type`, BigInt-as-string
- gRPC: `prost::Message + Default`

Serde is now just one codec's choice, not a framework-wide requirement.
Contract generation (specta) is independent and opt-in as before.

gRPC now uses the **same `#[rpc]` macro** — `set_codec!(GrpcCodecPlugin)` is
all that is needed. The old `route_grpc` path remains but is no longer required.
API consistency restored.

All 9 dhat scenarios unchanged; full workspace tests pass.
