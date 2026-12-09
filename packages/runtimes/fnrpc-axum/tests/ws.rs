//! WS over axum: the same fnrpc WS protocol served on an axum-upgraded socket.
fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

use axum::{Router, extract::ws::WebSocketUpgrade, response::Response, routing::get};
use fnrpc_axum::FnrpcState;
use fnrpc_axum::ws::AxumWsIo;
use fnrpc_ws::{WsRequest, WsResponse, WsResponseKind};
use futures::{SinkExt, StreamExt};
use std::sync::Arc;

#[fnrpc::rpc_query("get", "greet")]
async fn greet(name: String) -> String {
    format!("Hello, {name}!")
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    axum::extract::State(state): axum::extract::State<Arc<FnrpcState<()>>>,
) -> Response {
    let router = state.router();
    let ctx = ();
    ws.on_upgrade(move |socket| async move {
        let _ = fnrpc_ws::handle_connection(router, ctx, AxumWsIo(socket)).await;
    })
}

#[tokio::test]
async fn ws_over_axum_handles_call() {
    let router = Arc::new(fnrpc::router!());
    let state = Arc::new(FnrpcState::from_arc(Arc::clone(&router), |_| ()));
    let app = Router::new()
        .route("/ws", get(ws_handler))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let req = WsRequest {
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
        _ => panic!("unexpected message"),
    };
    let resp = WsResponse::from_bytes(&bytes).unwrap();
    match resp.kind {
        WsResponseKind::Ok { data } => {
            assert_eq!(
                serde_json::from_slice::<String>(data.as_bytes()).unwrap(),
                "Hello, world!"
            );
        }
        other => panic!("unexpected response: {other:?}"),
    }
}
