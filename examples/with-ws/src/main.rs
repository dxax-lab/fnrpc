//! Minimal standalone WebSocket server — no HTTP framework required.
//!
//! Run: cargo run -p with-ws
//! Connect a WS client to ws://127.0.0.1:3001 and send a WsRequest frame:
//!   {"id":1,"path":"greet","input":"\"world\"","cancel":false}
//! Response: {"id":1,"kind":{"ok":{"data":"\"Hello, world!\""}}}

use fnrpc::router::RpcRouter;
use std::sync::Arc;

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[fnrpc::rpc(method = "get")]
async fn greet(name: String) -> String {
    format!("Hello, {name}!")
}

#[tokio::main]
async fn main() {
    let router = Arc::new(fnrpc::router!());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3001")
        .await
        .unwrap();
    println!("fnrpc WS server on ws://127.0.0.1:3001");

    while let Ok((socket, _)) = listener.accept().await {
        let router = Arc::clone(&router);
        tokio::spawn(async move {
            match tokio_tungstenite::accept_async(socket).await {
                Ok(ws) => {
                    let _ =
                        fnrpc_ws::handle_connection(router, (), fnrpc_ws::TungsteniteIo(ws)).await;
                }
                Err(e) => eprintln!("WS handshake failed: {e}"),
            }
        });
    }
}
