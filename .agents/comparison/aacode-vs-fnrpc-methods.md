# Writing one RPC method: aacode vs fnrpc

Concrete example: `ThreadSetTitle` (rename a thread), traced through aacode's
source, with the fnrpc equivalent alongside.

## aacode: one method lives in 5+ places

1. **Request struct** — `contracts/src/lib.rs:434`
   ```rust
   pub struct ThreadSetTitleRequest { pub thread_id: ..., pub title: ... }
   ```
2. **`ClientMethod` variant** — `contracts/src/lib.rs:526`
   ```rust
   ThreadSetTitle(ThreadSetTitleRequest),
   ```
3. **Response struct + `ResponseValue` variant** — `lib.rs:1032,1059`
   ```rust
   pub struct ThreadTitleChanged { ... }
   ResponseValue::ThreadTitleChanged(ThreadTitleChanged)
   ```
4. **Method binding row** — `rpc/src/method.rs:236`
   ```rust
   ThreadSetTitle: ThreadSetTitleRequest => ResponseValue::ThreadTitleChanged,
                  ThreadTitleChanged => ThreadError;
   ```
5. **Client call** — `apps/desktop/src/chrome.rs:199`
   ```rust
   self.send_method(ClientMethod::ThreadSetTitle(
       ThreadSetTitleRequest { thread_id, title },
   ));
   ```
6. **Server dispatch arm** — `apps/server/src/domains/mod.rs:120`
   ```rust
   ClientMethod::ThreadSetTitle(request) => call::<ThreadSetTitle>(&ctx, request).await,
   ```
7. **Handler impl** — `apps/server/src/domains/threads.rs:252`
   ```rust
   impl Handler for ThreadSetTitle {
       async fn handle(ctx: &Ctx<'_>, request: ThreadSetTitleRequest)
           -> Result<ThreadTitleChanged, ThreadError> { ... }
   }
   ```

Plus the `value_method!` macro machinery (424-line `method.rs`) that generates
`Method::encode`/`decode`/`encode_response`/`decode_error` for all 29 methods.

A warning in `method.rs` says it explicitly: the contract is in "3 places that
must not drift" — the compiler catches drift only because the macro binds them.

## fnrpc: one function

```rust
#[fnrpc::rpc_query]
async fn thread_set_title(
    ctx: &Ctx,
    input: ThreadSetTitleRequest,
) -> Result<ThreadTitleChanged, RpcErr> {
    let title = ctx.state.threads.set_title(&input.thread_id, input.title).await?;
    Ok(ThreadTitleChanged { thread_id: input.thread_id, title })
}
```

Then register once:
```rust
let router = RpcRouterBuilder::<Ctx>::new()
    .route_fn(__fnrpc_thread_set_title_struct)
    // ... other procedures
    .build();
```

What disappears:
- `ClientMethod` variant, `ResponseValue` variant, `ResponseResult` wrapping
- `Method` impl / macro row — request/response derived from the signature
- handwritten dispatch arm — router matches by the function's method key
- request-id correlation, error-envelope decoding — in the WS/HTTP adapter
- typed client: `client.thread_set_title(input)` instead of hand-building
  `ClientMethod::ThreadSetTitle(...)` and matching the reply variant

What stays: `ThreadSetTitleRequest` and `ThreadTitleChanged` are still normal
serde structs — they are the ACP-domain payloads either way.

## Error model difference

aacode: typed error per method (`type Error: MethodError`, e.g. `ThreadError`
with `TitleRolledBack { title }`), plus framework errors (`ResponseError::Interrupted`)
kept separate. fnrpc: single `RpcErr { name, code, message, data }` — typed at
the wire level only via `code` string. A migration would map `ThreadError` →
`RpcErr` (losing compile-time exhaustiveness, gaining a uniform envelope).

## Subscription side

aacode's `SubscribeShell` / `SubscribeThread` already mirror t3code:
cursor + snapshot + replay-or-`snapshot-required`. In fnrpc these become
`#[rpc_subscribe] fn subscribe_thread(...) -> impl Stream<Item = ...>`;
cursor/replay stays an app-level pattern (see `examples/with-ws-resume`).

## Verdict

aacode's `Method` trait + macros are a local re-implementation of what
`#[rpc_query]` / `#[rpc_subscribe]` + `CodecPlugin` already provide. A port
collapses ~6 declarations per method into 1 function + 1 registration line;
the 424-line `method.rs` and most dispatch glue go away. Cost: error typing
becomes uniform `RpcErr` instead of per-method typed errors.
