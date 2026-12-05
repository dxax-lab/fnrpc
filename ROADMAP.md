# Roadmap

## Performance

- [x] **中间件零开销重构** — 去掉 `Arc<dyn ErasedRpcService>`，`RpcRouter` 泛型化，中间件链 monomorphized
- [x] **`HookLayer` 消除 `input.to_vec()`** — before hook 签名改为 `(&[u8]) -> Result<&[u8], RpcErr>`，不修改 input 时零分配
- [x] **`fnrpc-web` 多路由支持** — `App::build().rpc().static_dir()`，radix tree 匹配，一次 `Box::pin`
- [x] **`HandlerSlot` 优化** — 无中间件时存 `Arc<Handler>` 直接调用（96B/2blks），有中间件时走 `ErasedHandler`（128B/2blks）
- [ ] **`layer_fn` 消除 `Box::pin` 样板** — 当 Rust 稳定 `AsyncFn` trait（`async fn` in traits）后，`layer_fn` 的闭包可以写成 `async |inner, ctx, path, input, is_get, extensions| { ... }`，不需要 `Box::pin(async move { ... })`。跟踪 issue: <https://github.com/rust-lang/rust/issues/29625>

## Development

- [x] **`fnrpc-xitca`** — `FnrpcState` + `handle` 函数，挂载 fnrpc 到 xitca-web
- [x] **`fnrpc-axum`** — `FnrpcState` + `handle` 函数，挂载 fnrpc 到 Axum（2,496B/22blks vs axum 原生 2,373B/20blks）
- [x] **`fnrpc-web` HTTP/2** — `App::run_http2()`（h2c prior-knowledge）；dispatch 对 body 类型泛型化
- [x] **`fnrpc-ws` 框架适配** — `WsIo` trait + `TungsteniteIo` / `AxumWsIo`，可挂 axum `WebSocketUpgrade`
- [x] **编解码插件独立 crate** — `packages/plugins/` 下 `codec-envelope`、`codec-json-schema`、`codec-grpc`
- [x] **JSON Schema 编解码插件** — 裸 JSON wire + 标准 JSON Schema 契约（`__jsonSchemas`），TS 按 `format` 转换 BigInt；core 不再有 BigInt 语义
- [x] **`ContractGenPlugin`** — 可注册多个契约生成后端（ts / rust / json-schema）
- [ ] **`fnrpc-web` 静态文件优化** — 用 `http-file` crate 替换手写的 `tokio::fs::read`
- [x] **文档** — `SUMMARY.md` 更新，API 文档完善
- [ ] **gRPC trailers 适配** — `RpcErr.code` → `grpc-status` header/trailer（transport 层）
- [ ] **xitca WS 适配** — xitca 的 WebSocket 是回调模型（on_msg + msg_sender），需要不同形态的适配器
- [ ] **gRPC 自动注册** — inventory 自动注册 gRPC handler（目前仅手动 `route_grpc`）
