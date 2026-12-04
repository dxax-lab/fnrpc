//! End-to-end: a WS client calls unary and subscribe procedures through the
//! `fnrpc-ws` adapter, which dispatches via `RpcRouter::dispatch_call`.

use std::sync::Arc;

use fnrpc::router::RpcRouterBuilder;
use fnrpc::{rpc_query, rpc_subscribe};
use fnrpc_ws::{WsRequest, WsResponse, WsResponseKind, handle_connection};
use futures::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[rpc_query]
async fn echo(input: String) -> String {
    input
}

#[rpc_subscribe]
fn echo_stream(input: String) -> impl futures::Stream<Item = String> {
    futures::stream::iter(vec![format!("{input}-1"), format!("{input}-2")])
}

async fn spawn_server() -> String {
    let router = Arc::new(
        RpcRouterBuilder::<()>::new()
            .route_fn(echo)
            .subscribe(echo_stream)
            .build(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            let router = Arc::clone(&router);
            tokio::spawn(handle_connection(router, (), ws));
        }
    });

    format!("ws://{addr}")
}

async fn call(url: &str, id: u64, path: &str, input: &str) -> WsResponse {
    let (ws, _) = connect_async(url).await.unwrap();
    let (mut sink, mut source) = ws.split();
    let req = WsRequest {
        id,
        path: path.into(),
        input: input.into(),
    };
    let bytes = serde_json::to_vec(&req).unwrap();
    sink.send(Message::Binary(bytes.into())).await.unwrap();

    let response = source.next().await.unwrap().unwrap();
    match response {
        Message::Binary(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            // A stream reply is newline-delimited; take the first frame.
            WsResponse::from_bytes(text.lines().next().unwrap().as_bytes()).unwrap()
        }
        other => panic!("unexpected WS frame: {other:?}"),
    }
}

#[tokio::test]
async fn ws_unary_call() {
    let url = spawn_server().await;
    let response = call(&url, 1, "echo", r#""hello""#).await;
    assert_eq!(response.id, 1);
    match response.kind {
        WsResponseKind::Ok { data } => {
            assert_eq!(data, r#"{"json":"hello","meta":[]}"#);
        }
        other => panic!("expected ok, got {other:?}"),
    }
}

#[tokio::test]
async fn ws_subscribe_emits_chunks_then_end() {
    let url = spawn_server().await;
    let (ws, _) = connect_async(&url).await.unwrap();
    let (mut sink, mut source) = ws.split();
    let req = WsRequest {
        id: 7,
        path: "echo_stream".into(),
        input: r#""tick""#.into(),
    };
    sink.send(Message::Binary(serde_json::to_vec(&req).unwrap().into()))
        .await
        .unwrap();

    let response = source.next().await.unwrap().unwrap();
    let Message::Binary(bytes) = response else {
        panic!("unexpected frame")
    };
    let frames: Vec<WsResponse> = String::from_utf8_lossy(&bytes)
        .lines()
        .map(|line| WsResponse::from_bytes(line.as_bytes()).unwrap())
        .collect();

    assert_eq!(frames.len(), 3); // 2 chunks + end
    assert!(matches!(frames[0].kind, WsResponseKind::Chunk { .. }));
    assert!(matches!(frames[1].kind, WsResponseKind::Chunk { .. }));
    assert!(matches!(frames[2].kind, WsResponseKind::End));
    match &frames[0].kind {
        WsResponseKind::Chunk { data } => {
            assert_eq!(data, r#"{"json":"tick-1","meta":[]}"#);
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn ws_unknown_path_returns_error() {
    let url = spawn_server().await;
    let response = call(&url, 9, "no_such_proc", "null").await;
    assert_eq!(response.id, 9);
    assert!(matches!(response.kind, WsResponseKind::Err { .. }));
}
