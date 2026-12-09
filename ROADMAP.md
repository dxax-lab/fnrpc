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
- [x] **类型化 per-procedure 错误** — `RpcError` trait + `#[derive(RpcError)]`，`Result<T,E>` 的 E 序列化进 RpcErr.data，contract-gen 输出 `error: E`
- [x] **fnrpc-runtime 基础** — Protocol 抽象（transport-agnostic）+ ConnHandle（per-connection 身份，wire 帧 deferred）；core 的 BorrowState 已覆盖 typed state extraction，无需额外装配抽象
- [x] **fnrpc-mcp 最小可用** — JSON-RPC 2.0 + stdio/HTTP + tools；server-initiated (sampling/roots/elicitation)、resources/prompts、stateless 2026-07-28 留待后续
- [ ] **gRPC trailers 适配** — `RpcErr.code` → `grpc-status` header/trailer（transport 层）
- [x] **xitca WS 适配** — `XitcaWsIo` + `serve_ws` 桥接回调模型，端到端测试通过
- [x] **WS 控制帧** — ack 背压、ping/pong + 超时、interrupt、eof 半关闭、hello 协商、双向流、Rust 客户端 + retry/heartbeat
- [x] **WS resume 交给应用层** — 库里不做 session store；`examples/with-ws-resume` 演示 `replay(cursor)` procedure，非 resume 用户零开销
- [x] **WS 二进制 codec payload** — `WsPayload` 包装 codec bytes：合法 UTF-8 仍走 JSON string（wire 兼容），二进制自动 base64（`{"b64":...}`），无损且 codec 插件传输无关
- [ ] **gRPC 自动注册** — inventory 自动注册 gRPC handler（目前仅手动 `route_grpc`）
