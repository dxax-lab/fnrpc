//! fnrpc over xitca-web WebSocket: end-to-end RPC call.
use fnrpc::router::RpcRouter;
use fnrpc_xitca::ws::serve_ws;
use futures::{SinkExt, StreamExt};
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

#[tokio::test]
async fn rpc_call_over_xitca_ws() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let _ = xitca_web::App::new()
                .at("/ws", get(handler_service(ws_handler)))
                .serve()
                .bind(&addr.to_string())
                .unwrap()
                .run()
                .wait();
        });
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    eprintln!("client connecting to {addr}");
    let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let req = fnrpc_ws::WsRequest {
        id: 1,
        path: "greet".into(),
        input: fnrpc_ws::WsPayload::from(
            serde_json::to_string(&serde_json::json!("world")).unwrap(),
        ),
        cancel: false,
        ..Default::default()
    };
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::to_string(&req).unwrap().into(),
        ))
        .await
        .unwrap();

    let msg = socket.next().await.unwrap().unwrap();
    let bytes = match msg {
        tokio_tungstenite::tungstenite::Message::Binary(b) => b.to_vec(),
        tokio_tungstenite::tungstenite::Message::Text(t) => t.as_bytes().to_vec(),
        _ => panic!("unexpected"),
    };
    let resp = fnrpc_ws::WsResponse::from_bytes(&bytes).unwrap();
    match resp.kind {
        fnrpc_ws::WsResponseKind::Ok { data } => {
            assert_eq!(
                serde_json::from_slice::<String>(data.as_bytes()).unwrap(),
                "Hello, world!"
            );
        }
        other => panic!("unexpected: {other:?}"),
    }
}
