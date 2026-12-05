//! WebSocket transport example: fnrpc calls multiplexed over one WS connection.
//!
//! Run: cargo run -p with-ws
//! Connect a WS client to ws://127.0.0.1:3001/ws and send a WsRequest frame:
//!   {"id":1,"path":"greet","input":"\"world\"","cancel":false}
//! Response: {"id":1,"kind":{"ok":{"data":"\"Hello, world!\""}}}

use axum::{Router, extract::ws::WebSocketUpgrade, response::Response, routing::get};
use fnrpc_axum::ws::AxumWsIo;
use std::sync::Arc;

fnrpc::define_ctx!();

#[fnrpc::rpc_query("post", "greet")]
async fn greet(name: String) -> String {
    format!("Hello, {name}!")
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    axum::extract::State(state): axum::extract::State<Arc<fnrpc_axum::FnrpcState<()>>>,
) -> Response {
    let router = state.router();
    ws.on_upgrade(move |socket| async move {
        let _ = fnrpc_ws::handle_connection(router, (), AxumWsIo(socket)).await;
    })
}

#[tokio::main]
async fn main() {
    let router = Arc::new(fnrpc::router!());
    let state = Arc::new(fnrpc_axum::FnrpcState::from_arc(router, |_| ()));
    let app = Router::new()
        .route("/ws", get(ws_handler))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:3001")
        .await
        .unwrap();
    println!("fnrpc WS server on ws://127.0.0.1:3001/ws");
    axum::serve(listener, app).await.unwrap();
}
