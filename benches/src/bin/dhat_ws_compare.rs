//! WebSocket allocation comparison: fnrpc-ws, fnrpc-xitca, xitca, fnrpc-axum, axum.
//!
//! Real TCP + WS connection per variant; allocation profile covers N call
//! round-trips (handshake and connection setup are excluded from the profile).
//!
//! Usage: cargo run -p benches --bin dhat_ws_compare --features dhat-heap -- [variant] [n]

use dhat::{Alloc, HeapStats, Profiler};

#[global_allocator]
static ALLOC: Alloc = Alloc;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let variant = args.get(1).map(|s| s.as_str()).unwrap_or("all");
    let n: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1000);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    match variant {
        "fnrpc-ws" => rt.block_on(benches::compare::ws::bench_fnrpc_ws(n)),
        "fnrpc-xitca" => rt.block_on(benches::compare::ws::bench_fnrpc_xitca(n)),
        "xitca" => rt.block_on(benches::compare::ws::bench_xitca(n)),
        "fnrpc-axum" => rt.block_on(benches::compare::ws::bench_fnrpc_axum(n)),
        "axum" => rt.block_on(benches::compare::ws::bench_axum(n)),
        "all" => {
            rt.block_on(benches::compare::ws::bench_fnrpc_ws(n));
            rt.block_on(benches::compare::ws::bench_fnrpc_xitca(n));
            rt.block_on(benches::compare::ws::bench_xitca(n));
            rt.block_on(benches::compare::ws::bench_fnrpc_axum(n));
            rt.block_on(benches::compare::ws::bench_axum(n));
        }
        other => {
            eprintln!("Unknown variant: {other}");
            std::process::exit(1);
        }
    }
}
