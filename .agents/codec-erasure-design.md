# Codec erasure: inventory registration + pluggable codec (design, 2026-12-09)

## Problem

`router!()` uses inventory to auto-register procedures with zero token listing.
But `router!(Ctx, codec = MyCodec)` is forbidden: the inventory callback is
`fn(&mut dyn Any)` and downcasts to the concrete `RpcRouterBuilder<Ctx, JsonCodecPlugin>`.
A custom-codec builder is a different type, so the downcast fails.

Root cause: `CodecPlugin::bind<H>` is generic over the handler type `H` (it needs
`H::Input`/`H::Output` at build time to monomorphize serde). Trait objects cannot
have generic methods, and `#[rpc]` macro expansion does not know which codec the
user will pick at `router!()` expansion time. Dioxus hits the same wall and simply
hardcodes its codec; typetag escapes it only because `erased-serde` provides an
object-safe mirror of `serde::Serialize`.

## Goal

Make inventory registration codec-agnostic so `router!(Ctx, codec = MyCodec)`
works, WITHOUT increasing per-request allocations (hard constraint: ALL dhat
numbers below must not regress — measured 2026-12-09, 1000 ops each, default
bare-JSON codec). Zero new `Box::pin` on the no-middleware fast path.

| Scenario | cmd suffix | bytes/op | blks/op |
|---|---|---|---|
| echo (single router) | `fnrpc-web` | 836.0B | 5.0 |
| echo POST | `fnrpc-web-post` | 844.0B | 6.0 |
| echo + middleware | `fnrpc-web-mw` | 836.0B | 5.0 |
| echo (multi + static) | `fnrpc-web-multi` | 1036.0B | 7.0 |
| noop raw | `fnrpc-web-f-text-raw` | 96.0B | 2.0 |
| subscribe | `fnrpc-web-subscribe` | 28.0B | 2.0 |
| SSE (1 event) | `fnrpc-web-sse` | 852.0B | 7.0 |
| fnrpc on xitca-web | `fnrpc-xitca-web` | 1288.0B | 8.0 |
| fnrpc on axum | `fnrpc-axum` | 2375.0B | 21.0 |

These are the current numbers, not the older figures in `benchmark-guide.md`
(845B/6blks etc.) — the codec simplification and macro refactors since then
improved them. Verify ALL of these after each phase:

```
for s in fnrpc-web fnrpc-web-post fnrpc-web-mw fnrpc-web-multi fnrpc-web-f-text-raw fnrpc-web-subscribe fnrpc-web-sse fnrpc-xitca-web fnrpc-axum; do
  cargo run -q -p benches --bin dhat_compare --features dhat-heap -- $s 1000 2>&1 \
    | grep -E '^[^ ].*:.*blks' | tail -1
done
```

## Design: move serde from the codec into a macro-generated typed adapter

The key move is to **erase the codec's generic `bind<H>` into an object-safe
`bind_erased` whose argument is a typed adapter that owns serialization**.

### 1. New object-safe codec trait

```rust
pub trait CodecObj<Ctx: Send + Sync + 'static>: Send + Sync + 'static {
    /// Bind an already-serializing adapter into a wire dispatcher.
    fn bind_erased(&self, adapter: Box<dyn TypedAdapter<Ctx>>) -> Box<dyn HandlerFn<Ctx>>;
    fn bind_subscribe_erased(&self, adapter: Box<dyn TypedSubscribeAdapter<Ctx>>)
        -> Box<dyn SubscribeFn<Ctx>>;
    fn name(&self) -> &'static str;
}
```

`TypedAdapter<Ctx>` is object-safe and owns the typed handler plus the decode/
encode logic:

```rust
pub trait TypedAdapter<Ctx>: Send + Sync {
    /// Decode raw bytes into `H::Input`, call `H::exec`, encode the output.
    /// `codec` routes non-JSON formats through object-safe encode/decode hooks.
    fn call<'a>(
        &'a self,
        ctx: &'a Ctx,
        input: &'a [u8],
        is_get: bool,
        codec: &'a dyn CodecWire,
    ) -> Pin<Box<dyn Future<Output = Result<RpcOutput, RpcErr>> + Send + 'a>>;
}
```

### 2. Object-safe wire codec (typetag-style)

```rust
pub trait CodecWire: Send + Sync {
    fn decode(&self, bytes: &[u8], ty: TypeId) -> Result<Box<dyn Any + Send>, RpcErr>;
    fn encode(&self, value: &dyn Any, ty: TypeId) -> Result<Vec<u8>, RpcErr>;
    fn content_type(&self) -> &'static str;
}
```

Each concrete codec implements `CodecWire` with a registry of per-type decode
functions keyed by `TypeId`. Types register themselves via `inventory` (a
`TypeRegistration { ty: TypeId, decode: fn(&[u8]) -> Box<dyn Any> }`), so the
codec does not need a generic method. This is exactly the typetag/erased-serde
recipe.

### 3. Macro-generated adapter

`#[rpc]` emits, alongside the token struct, an adapter implementing
`TypedAdapter<Ctx>` whose `call` does:

```rust
let typed: H::Input = *codec.decode(input, TypeId::of::<H::Input>())?
    .downcast::<H::Input>().unwrap();
let output = H::exec(ctx, typed).await?;
codec.encode(&output, TypeId::of::<H::Output>())
```

The adapter is concrete (`H` is known at macro time) and can be registered in
inventory as a **non-generic factory**:

```rust
pub struct RpcRegistration {
    pub make_adapter: fn() -> Box<dyn TypedAdapter<Ctx>>,  // object-safe, non-generic value
    // key / method / description / is_tool ...
}
```

### 4. Builder becomes codec-agnostic

```rust
pub struct RpcRouterBuilder<Ctx> {
    codec: Arc<dyn CodecObj<Ctx>>,   // no generic parameter!
    // ...
}
```

`build_from_registry` iterates inventory, calls `make_adapter()`, then
`self.codec.bind_erased(adapter)`. No downcast to a concrete builder type, so
any codec works with inventory.

### 5. `router!(Ctx, codec = MyCodec)`

Now trivially supported: `RpcRouterBuilder::<Ctx>::new().codec(MyCodec::default())`
produces the same builder type regardless of codec; `build_from_registry` works.

## Allocation analysis (why dhat does not regress)

- `bind_erased` is called once per procedure at build time. The `Box<dyn
  TypedAdapter>` is build-time only.
- At request time, `HandlerFn::call` is unchanged: still one `Box::pin` future,
  still decodes directly into `H::Input` and encodes `H::Output` without an
  intermediate `serde_json::Value` on the bare-JSON path.
- The `&dyn CodecWire` passed into `call` can be stored in the bound handler as
  a borrowed reference from the builder's `Arc<dyn CodecObj>`; no per-call
  allocation.
- `TypeId` registry lookup happens at build time (the adapter holds resolved
  decode/encode fn pointers), not per request.
- Net: zero new per-call allocation. Verify with `dhat_compare` after each phase.

## Phases

1. **Adapter + object-safe traits** (core only). Add `TypedAdapter`, `CodecWire`,
   `CodecObj`; make `JsonCodecPlugin` implement them; keep `CodecPlugin` as a
   thin generic-compatible facade for existing custom codecs during migration.
   Verify all 9 dhat scenarios above unchanged.

2. **Builder erasure**. Change `RpcRouterBuilder<Ctx, C>` to
   `RpcRouterBuilder<Ctx>` with `Arc<dyn CodecObj<Ctx>>`. Update route_fn,
   register_fn_in_place, subscribe, codec(), build(). Migrate built-in plugins
   (envelope, json-schema, grpc). Verify all 9 dhat scenarios above unchanged.

3. **Registry factory**. Change `RpcRegistration::register` from
   `fn(&mut dyn Any)` to a non-generic `make_adapter: fn() -> Box<dyn
   TypedAdapter<Ctx>>`. Update `#[rpc]`/`#[rpc_subscribe]` macro emission.
   Verify all 9 dhat scenarios above unchanged.

4. **Type registration for CodecWire**. Add `#[derive(TypeRegistration)]` or
   macro-emitted `inventory::submit!` for each `H::Input`/`H::Output`, so custom
   codecs can decode arbitrary types. Verify all 9 dhat scenarios above unchanged.

5. **`router!(Ctx, codec = MyCodec)`**. Re-enable the parser branch, update the
   expand to call `.codec(...)`, remove the README limitation note, add tests
   with a custom codec + inventory auto-registration.

6. **Cleanup**. Remove the old generic `CodecPlugin` facade if unused; update
   SUMMARY/AGENTS/plugin-design docs.

## Risks

- Phase 2 touches every transport and plugin crate; must run full workspace
  tests after each step.
- `CodecWire::decode` returning `Box<dyn Any + Send>` costs one allocation per
  request **unless** the adapter holds a specialized decode fn pointer
  (`fn(&[u8]) -> Result<T, RpcErr>`) resolved at build time. The design MUST use
  the latter in the hot path: `TypedAdapter` stores `decode: fn(&[u8]) ->
  Result<H::Input, RpcErr>` and `encode: fn(&H::Output) -> Result<Vec<u8>,
  RpcErr>`, obtained from `CodecObj` at bind time. `CodecWire` is only the
  registry used to obtain those fn pointers. With this, the per-call path is
  allocation-identical to today.

## Open questions

- Should `RpcOutput.http` (HTTP headers/status) stay in core? Currently it does;
  the codec's `bare_output` sets `application/json`. With codec erasure, `HttpInfo`
  may need to be produced by the codec too. Keep as-is for phase 1 to limit scope.
- Subscribe adapters need the same treatment; phase 2 covers both paths.
