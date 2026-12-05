# fnrpc

**Rust + TypeScript 全栈类型安全 RPC —— 定义一次函数，为任意语言生成客户端。**

fnrpc 借鉴 Next.js / TanStack Server Functions 而非 tRPC：每个 procedure 都是可独立导入的 Rust 函数。路由只是服务端给传输层用的集合，客户端直接调用函数。

## 特性

- **单一数据源** — Rust 函数 + specta schema 驱动 TypeScript 类型与 JSON Schema 契约（契约生成可关闭；`default-features = false` 时 core 完全不依赖 specta）
- **可插拔编解码插件** — 裸 JSON（默认）、`{ json, meta }` 信封、JSON Schema、gRPC/protobuf
- **可插拔契约生成** — TypeScript、Rust、JSON Schema，可同时注册多个
- **多种传输** — Axum、xitca-web、独立 HTTP/1 + HTTP/2、Tauri IPC、WebSocket
- **订阅** — HTTP 上 SSE、WS 上增量帧，以 `AsyncIterable` 类型暴露
- **中间件** — HookLayer、TracingLayer、自定义类型化中间件；monomorphized，无中间件时零开销
- **BigInt 安全** — u64/i64 通过 schema 驱动的编解码跨语言无损传输（无需运行时元数据）
- **TanStack Query** — `@fnrpc/tanstack-query` 提供 query/mutation/stream/live 工具函数

## 快速开始

### 1. 定义 RPC

```rust
use fnrpc::{rpc_query, rpc_mutate, rpc_subscribe, RpcErr};

// 单参数、无上下文
#[rpc_query]
async fn health_check() -> String {
    "ok".into()
}

// 多参数查询，带上下文
#[rpc_query]
async fn get_user(ctx: &Ctx, id: i64) -> Result<User, RpcErr> {
    todo!()
}

// 变更 — 结构化入参
#[derive(specta::Type, serde::Deserialize)]
struct CreateUserInput {
    name: String,
    email: String,
}

#[rpc_mutate]
async fn create_user(ctx: &Ctx, input: CreateUserInput) -> Result<User, RpcErr> {
    todo!()
}

// 订阅 — 同步函数，返回 Stream
#[rpc_subscribe]
fn watch_user(ctx: &Ctx, id: i64) -> impl futures::Stream<Item = Result<UserUpdate, RpcErr>> {
    todo!()
}
```

所有宏参数都是可选的。`method` 对 `#[rpc_query]` 默认 GET、`#[rpc_mutate]` 默认 POST。procedure key（wire 路径）按 `<namespace>/<name>` 生成：`name` 默认是 Rust 函数名，`namespace` 默认为空（所以默认 key 就是函数名）。`path` 直接覆盖整个 key：

```rust
#[rpc_query]                                        // key = "greet"
#[rpc_query(namespace = "users")]                   // key = "users/greet"
#[rpc_query(namespace = "users", name = "get")]     // key = "users/get"
#[rpc_query(path = "custom.path")]                  // key = "custom.path"
```

`#[query]` 默认 GET（input 来自 `?input=<json>`），`#[mutate]` 使用 POST。订阅在 HTTP 上以 SSE 提供，在 WS 上以多路复用帧提供。

### 2. 构建路由

使用编译期（inventory）注册时，只需声明一次上下文并用 `router!` 宏：

```rust
fnrpc::define_ctx!(Ctx);

// 可直接附加契约生成插件：
let router = fnrpc::router!(Ctx, contract_gen = fnrpc::TsContractGenPlugin);
```

或者显式构建，这样还能选择编解码插件：

```rust
use fnrpc::router::RpcRouterBuilder;

let router = RpcRouterBuilder::<Ctx>::new()
    .codec(fnrpc::codec::JsonCodecPlugin)   // 默认；替代方案见下文
    .route_fn(health_check)
    .route_fn(get_user)
    .route_fn(create_user)
    .subscribe(watch_user)
    .layer(HookLayer::new().before(|ctx, path, input| tracing::info!("{path} invoked")))
    .contract_gen(fnrpc::TsContractGenPlugin)
    .build();
```

> 注意：`router!()` 自动注册可以搭配契约生成/构建期插件，但不能搭配非默认编解码插件（inventory 回调会 downcast 到默认 codec 的 builder）。需要自定义 codec 时请按上面方式显式注册 handler。

### 3. 接入传输层

Axum：

```rust
use std::sync::Arc;
use axum::Router;
use fnrpc_axum::{FnrpcState, handle};

let state = Arc::new(FnrpcState::new(router, |headers| Ctx {
    db: db_pool.clone(),
    user_id: extract_user_id(headers),
}));
let app = Router::new()
    .route("/fnrpc/{*path}", axum::routing::get(handle::<Ctx>).post(handle::<Ctx>))
    .with_state(state);
```

独立服务器（`fnrpc-web`）：

```rust
fnrpc_web::App::new(router, |_| ()).run("127.0.0.1:3000").await?;
// HTTP/2（h2c prior-knowledge），feature "http2"：
fnrpc_web::App::new(router, |_| ()).run_http2("127.0.0.1:3000").await?;
```

WebSocket（`fnrpc-ws`）—— **独立服务，无需任何 HTTP 框架**：

```rust
let router = Arc::new(fnrpc::router!());
let listener = TcpListener::bind("127.0.0.1:3001").await?;
while let Ok((socket, _)) = listener.accept().await {
    let router = Arc::clone(&router);
    tokio::spawn(async move {
        let ws = tokio_tungstenite::accept_async(socket).await.unwrap();
        let _ = fnrpc_ws::handle_connection(router, (), fnrpc_ws::TungsteniteIo(ws)).await;
    });
}
```

要把同一套 RPC 协议挂到 axum 的 `WebSocketUpgrade` 上，改用 `AxumWsIo`（见 [with-ws-with-axum](./examples/with-ws-with-axum)）：

```rust
ws.on_upgrade(move |socket| async move {
    let _ = fnrpc_ws::handle_connection(router, ctx, fnrpc_axum::ws::AxumWsIo(socket)).await;
});
```

### 4. 使用 Rust 客户端（核心用法）

客户端**导入服务端的函数定义** —— 无需生成 bindings，也无需写 token 类型。和 Dioxus server functions 一样，默认就是客户端 stub：任何 crate 导入该函数即得到类型安全的 RPC 调用。服务端 crate 显式开启 `fnrpc-server` feature 才运行真实函数体：

```toml
# 服务端 crate Cargo.toml —— 显式选择运行 procedure 函数体：
[features]
fnrpc-server = []

# 客户端 crate Cargo.toml —— 只需依赖 API crate，无需任何 feature：
[dependencies]
my-api = { path = "../my-api" }
```

```rust
// my-api/src/lib.rs —— 一份定义，两端共用：
#[fnrpc::rpc_query]
pub async fn greet(name: String) -> String {
    format!("Hello, {name}!")
}

// 客户端 crate —— 导入并直接调用；函数体是类型安全的 RPC stub：
use my_api::greet;
let msg = greet("world".to_string()).await;   // -> "Hello, world!"
```

客户端调用 `__fnrpc_client_call`（用 `fnrpc_client::set_raw_transport` 设置传输）。适用于任何 Rust 客户端（native、Tauri desktop、wasm）—— 无需按 target 判断。可运行的双模式演示见 [`examples/same-name-poc`](./examples/same-name-poc)。

宏的客户端分支会调用 `__fnrpc_client_call(key, method, input)`，`fnrpc-client` 提供 glue。首次调用前用 `fnrpc_client::set_raw_transport(...)` 安装自定义传输（Tauri IPC、WebSocket、进程内 mock）——默认是 `http::HttpTransport`。信封 wire 格式由 `fnrpc_codec_envelope_client::decode` 还原 `{ json, meta }`。自包含示例见 [`examples/same-name-poc`](./examples/same-name-poc)。同一个 Rust 函数签名既是服务端 handler 也是客户端调用 —— 这是 fnrpc 的核心思想。

### 5. 生成 TypeScript 类型

```rust
// scripts/gen_fnrpc.rs
fn main() {
    let router = build_router();
    fnrpc::write_ts_client(&router, Path::new("../src/bindings.ts"))
        .expect("contract generation failed");
}
```

使用 JSON Schema 编解码插件时，还可以生成 schema 契约：

```rust
use fnrpc_codec_json_schema::JsonSchemaContractGenPlugin;
let router = RpcRouterBuilder::<Ctx>::new()
    /* ... */
    .contract_gen(JsonSchemaContractGenPlugin)
    .build();
let schema_ts = router.generate_client("json-schema").unwrap(); // __jsonSchemas
```

### 6. 前端调用

```typescript
import { createClient, fetchTransport } from "@fnrpc/client";
import type { Procedures } from "./bindings";
import { __procedureMeta } from "./bindings";

// 裸 JSON（默认）：无需插件
const transport = fetchTransport({ url: "http://localhost:3000/fnrpc" });
export const fnrpc = createClient<Procedures>(transport, __procedureMeta);
```

使用 JSON Schema 编解码时，显式传入生成的契约（绝不自动探测）：

```typescript
import { createJsonSchemaCodecPlugin } from "@fnrpc/client";
import { __jsonSchemas } from "./json-schema";

const transport = fetchTransport({
  url: "http://localhost:3000/fnrpc",
  plugin: createJsonSchemaCodecPlugin(__jsonSchemas),
});
```

## 客户端调用

```typescript
const user = await fnrpc.get_user(42);                 // 单参数
const sum = await fnrpc.add([1, 2]);                    // 多参数 => 元组
const created = await fnrpc.create_user({ name: "A", email: "a@b.c" });

const stream = await fnrpc.watch_user(42);
for await (const update of stream) console.log(update);
```

POST 订阅支持大入参；通过 `AbortSignal` 取消：

```typescript
const controller = new AbortController();
const stream = await fnrpc.watch_user(42, controller.signal);
setTimeout(() => controller.abort(), 5000);
```

错误处理：

```typescript
import { isRpcError } from "@fnrpc/client";
try {
  await fnrpc.get_user(999);
} catch (err) {
  if (isRpcError(err)) console.log(err.code, err.message, err.data);
}
```

## TanStack Query 集成

```typescript
import { createTanstackQueryUtils } from "@fnrpc/tanstack-query";
export const client = createTanstackQueryUtils(fnrpc);

// React
const { data: user } = useQuery(client.get_user.queryOptions(42));
const mutation = useMutation(client.create_user.mutationOptions());
const { data: updates } = useQuery(client.watch_user.streamedOptions(42));
const { data: last } = useQuery(client.watch_user.liveOptions(42));
```

## 编解码插件

| 插件 | Wire 格式 | TS 对应 |
|---|---|---|
| `fnrpc::codec::JsonCodecPlugin`（默认） | 裸 JSON | 无需插件（`BareCodecPlugin`） |
| `fnrpc-codec-envelope` | `{ json, meta }` | `EnvelopeCodecPlugin` (server) / `fnrpc-codec-envelope-client` (client decode) |
| `fnrpc-codec-json-schema` | 裸 JSON + JSON Schema 契约 | `createJsonSchemaCodecPlugin(__jsonSchemas)` |
| `fnrpc-codec-grpc` | protobuf + 5 字节 gRPC 帧 | （专用 `route_grpc` 注册） |

JSON Schema 编解码插件生成 draft 2020-12 标准契约，大整数用 `format` 描述：

```json
{
  "type": "object",
  "properties": {
    "id":    { "type": "string", "format": "uint64", "pattern": "^[0-9]+$" },
    "score": { "type": "string", "format": "int64",  "pattern": "^-?[0-9]+$" }
  },
  "required": ["id"]
}
```

## 包清单

| 包名 | 说明 |
|---------|-------------|
| `fnrpc` | 核心：traits、路由、中间件、代码生成、默认 JSON codec |
| `fnrpc-macros` | 过程宏：`#[rpc_query]`、`#[rpc_mutate]`、`#[rpc_subscribe]`、`router!`、`define_ctx!` |
| `fnrpc-web` | 独立 HTTP/1 + HTTP/2 服务器 |
| `fnrpc-axum` / `fnrpc-xitca` | 框架集成（RPC + axum 上的 WS 适配器） |
| `fnrpc-ws` | WebSocket 传输（多路复用调用、增量订阅） |
| `fnrpc-client` | Rust 客户端：同名调用 glue + 自定义传输、类型化 `call::<H, T>()` |
| `packages/plugins/codec-envelope` | `{ json, meta }` 服务端编解码（可选） |
| `packages/plugins/codec-envelope-client` | 客户端 `{ json, meta }` 解码 |
| `packages/plugins/codec-json-schema` | JSON Schema 编解码 + 契约生成 |
| `packages/plugins/codec-grpc` | gRPC/protobuf 编解码插件 |
| `@fnrpc/client` | TypeScript 类型安全客户端，基于 Proxy；fetch、Tauri、WS 传输 |
| `@fnrpc/tanstack-query` | TanStack Query 工具函数 |

## 示例

- [tauri-solid-tanstack](./examples/tauri-solid-tanstack) — Tauri + SolidJS + TanStack Query
- [with-inventory-ctx](./examples/with-inventory-ctx) — 使用 `router!` 的编译期注册
- [with-ws](./examples/with-ws) — 独立 WebSocket 服务器（无 HTTP 框架）
- [with-ws-with-axum](./examples/with-ws-with-axum) — 挂到 axum `WebSocketUpgrade` 的 WebSocket 传输
- [with-grpc](./examples/with-grpc) — 由 `.proto` 契约驱动的 gRPC/protobuf 编解码（prost-build）

## 架构

详细架构与模块索引见 [SUMMARY.md](./SUMMARY.md)，插件设计笔记见 [.agents/plugin-design.md](./.agents/plugin-design.md)。

## 路线图

见 [ROADMAP.md](./ROADMAP.md)。
