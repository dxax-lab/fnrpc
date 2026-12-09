//! WebSocket transport mounted on an axum WebSocketUpgrade via AxumWsIo.
//!
//! Run: cargo run -p with-ws-with-axum
//! Connect to ws://127.0.0.1:3002/ws and send WsRequest frames.

use axum::{Router, extract::ws::WebSocketUpgrade, response::Response, routing::get};
use fnrpc_axum::ws::AxumWsIo;
use std::sync::Arc;

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[fnrpc::rpc(method = "get")]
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

    let listener = tokio::net::TcpListener::bind("127.0.0.1:3002")
        .await
        .unwrap();
    println!("fnrpc WS-over-axum server on ws://127.0.0.1:3002/ws");
    axum::serve(listener, app).await.unwrap();
}
