//! A realistic fnrpc server using the current design:
//! - One application-wide Ctx declared once with define_ctx!
//! - Handlers declared with #[rpc(method = "get")]/#[rpc]/#[rpc]
//! - Router built with router!() — no manual route_fn list
//! - Mounted into axum via fnrpc-axum

// 1. Declare the single Ctx for this application.
fnrpc::define_ctx!(MyCtx);
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

use std::sync::Arc;

use axum::{Router, routing::get};
use fnrpc::state::StateRef;
use fnrpc_axum::{FnrpcState, handle};

/// The application context: shared state + per-request data.
#[derive(Clone, fnrpc::State)]
pub struct MyCtx {
    #[borrow]
    pub db: Arc<String>, // pretend DB handle
    #[borrow]
    pub request_id: u64,
}

// 2. Define handlers. No Ctx parameter needed for simple ones —
//    they bind to the application Ctx automatically.
#[fnrpc::rpc(method = "get")]
async fn greet(name: String) -> String {
    format!("Hello, {name}!")
}

// 3. A handler that needs state: StateRef extractor as a direct parameter.
#[fnrpc::rpc(method = "get")]
async fn db_info(StateRef(db): StateRef<'_, Arc<String>>) -> String {
    // A real await while holding the borrowed StateRef.
    tokio::task::yield_now().await;
    format!("db={db}")
}

// 3b. Same thing with an attribute-declared extractor — the handler signature
//     stays free of context/extractor params (Dioxus-style, but compile-time
//     BorrowState extraction, so no runtime lookup). `extract(db: T)` injects
//     a `&T`; use `extract(db: clone T)` to inject an owned `T`.
#[fnrpc::rpc(extract(db: Arc<String>))]
async fn db_info_attr(db: &Arc<String>) -> String {
    format!("db-attr={db}")
}

// 4. A handler with an explicit Ctx parameter (also works).
#[fnrpc::rpc(method = "get")]
async fn whoami(ctx: &MyCtx) -> u64 {
    ctx.request_id
}

// 5. A subscription — also auto-registered.
#[fnrpc::rpc]
fn tick(n: u32) -> impl futures::Stream<Item = u32> {
    futures::stream::iter(1..=n)
}

#[tokio::main]
async fn main() {
    // 6. Build the router from the inventory — one line, no route_fn list.
    let router = fnrpc::router!();

    // 7. Verify all four procedures were discovered.
    println!(
        "procedures: {:?}",
        router
            .procedures()
            .iter()
            .map(|p| p.key)
            .collect::<Vec<_>>()
    );

    // 8. Wire into axum.
    let state = Arc::new(FnrpcState::new(router, |headers| MyCtx {
        db: Arc::new("postgres://local".into()),
        request_id: headers
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
    }));
    let app = Router::new()
        .route("/{*path}", get(handle::<MyCtx>).post(handle::<MyCtx>))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await.unwrap();
    println!("listening on http://0.0.0.0:3000");
    axum::serve(listener, app).await.unwrap();
}
