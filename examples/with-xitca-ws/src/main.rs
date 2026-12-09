//! fnrpc over xitca-web WebSocket.
//!
//! Run: cargo run -p with-xitca-ws
//! Connect to ws://127.0.0.1:3003/ws and send a WsRequest frame:
//!   {"id":1,"path":"greet","input":"\"world\"","cancel":false}

use fnrpc::router::RpcRouter;
use fnrpc_xitca::ws::serve_ws;
use std::sync::Arc;
use tokio::sync::mpsc;
use xitca_web::{
    App,
    handler::{handler_service, websocket::WebSocket},
    route::get,
};

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[fnrpc::rpc(method = "get")]
async fn greet(name: String) -> String {
    format!("Hello, {name}!")
}

async fn ws_handler(mut ws: WebSocket) -> WebSocket {
    let sender = ws.msg_sender().downgrade();
    let (tx, rx) = mpsc::unbounded_channel();
    let router: Arc<RpcRouter<()>> = Arc::new(fnrpc::router!());
    ws.on_msg(move |_, msg| {
        let tx = tx.clone();
        Box::pin(async move {
            let _ = tx.send(msg);
        })
    });
    tokio::spawn(serve_ws(router, (), sender, rx));
    ws
}

fn main() -> std::io::Result<()> {
    App::new()
        .at("/ws", get(handler_service(ws_handler)))
        .serve()
        .bind("127.0.0.1:3003")?
        .run()
        .wait()
}
