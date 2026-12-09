//! Client-side stream resume built entirely with public fnrpc APIs.
//!
//! The library has no resume code: the application records each stream item
//! in its own store and exposes a `replay` subscription. After reconnecting,
//! a client calls `replay(cursor)` — a normal fnrpc call — to receive the
//! items it missed. No library-level SessionStore, no wire protocol changes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;

// The application's own store. A global is used here for simplicity; a real
// app would use a shared handle from its own state / database.
fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
type Store = Arc<Mutex<HashMap<String, Vec<String>>>>;
fn store() -> &'static Store {
    static STORE: std::sync::OnceLock<Store> = std::sync::OnceLock::new();
    STORE.get_or_init(Default::default)
}

#[fnrpc::rpc_subscribe]
fn events(input: String) -> impl futures::Stream<Item = String> {
    let store = store().clone();
    let key = input.clone();
    let items = vec![
        format!("{input}-1"),
        format!("{input}-2"),
        format!("{input}-3"),
    ];
    // Record every item into the app store before sending it.
    futures::stream::iter(items).map(move |item| {
        store
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_default()
            .push(item.clone());
        item
    })
}

/// Replay items after `cursor` for a key (a normal subscription).
#[fnrpc::rpc_subscribe]
fn replay(key: String, cursor: usize) -> impl futures::Stream<Item = String> {
    let items = store()
        .lock()
        .unwrap()
        .get(&key)
        .map(|v| v.iter().skip(cursor).cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    futures::stream::iter(items)
}

#[tokio::main]
async fn main() {
    let router = Arc::new(
        fnrpc::router::RpcRouterBuilder::<()>::new()
            .subscribe(__fnrpc_events_struct)
            .subscribe(__fnrpc_replay_struct)
            .build(),
    );
    let listener = TcpListener::bind("127.0.0.1:9004").await.unwrap();
    eprintln!("ws://127.0.0.1:9004 — call events(input), then replay(input, cursor)");
    while let Ok((socket, _)) = listener.accept().await {
        let ws = accept_async(socket).await.unwrap();
        let router = router.clone();
        tokio::spawn(fnrpc_ws::handle_connection(
            router,
            (),
            fnrpc_ws::TungsteniteIo(ws),
        ));
    }
}
