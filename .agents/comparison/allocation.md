# WS allocation comparison

Benchmark: `benches/src/bin/dhat_ws_compare.rs` (`dhat_ws_compare`), module
`benches/src/compare/ws.rs`. Run with:

```sh
cargo run -p benches --bin dhat_ws_compare --features dhat-heap -- all 1000
```

## Methodology

- Real TCP + WebSocket connection per variant; handshake is excluded from the
  dhat profile (the Profiler is created after connect).
- N request/echo round-trips inside the profiled region.
- Every response is checked for content; a warning is printed if any
  round-trip is missed.
- `fnrpc-*` variants send a `WsRequest` and receive a `WsResponse` — a full
  RPC call (JSON serialization, protocol structs, dispatch).
- Raw framework variants echo a text frame — framework WS overhead only.
  These are **not** equivalent workloads; compare fnrpc variants among
  themselves, and raw variants among themselves.

## Results (1000 ops)

| Variant | Total | Per op |
|---|---|---|
| `fnrpc-ws/echo` | 2,053,066 B | 2053 B / 18.0 blks |
| `fnrpc-axum/echo` | 2,053,994 B | 2054 B / 18.0 blks |
| `fnrpc-xitca/echo` | 6,247,968 B | 6248 B / 21.0 blks |
| `xitca-web/ws-echo` | 4,542,686 B | 4543 B / 4.1 blks |
| `axum/ws-echo` | 123 B | 0.1 B / 0.0 blks |

## Notes

- `fnrpc-ws` and `fnrpc-axum` are effectively identical — `AxumWsIo` adds no
  measurable per-call allocation.
- `fnrpc-xitca` is ~3x: the mpsc bridge and `ResponseWeakSender::upgrade()`
  plus xitca's callback model.
- `axum/ws-echo` being ~zero is real, not a measurement bug: tokio-tungstenite's
  `Utf8Bytes` is reference-counted, so echoing the same frame allocates
  nothing. Verified three ways: content checked on every response, result
  invariant from 10 to 10000 ops, and a dhat probe (64 B Vec per op) was
  measured correctly (+640 B for 10 ops).
