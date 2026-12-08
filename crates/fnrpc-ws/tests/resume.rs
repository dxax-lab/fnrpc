//! Cross-connection resume with a shared in-memory session store.
use fnrpc::ws_protocol::{WsRequest, WsResponse, WsResponseKind};
use fnrpc_ws::{InMemorySessionStore, handle_connection_with_sessions};
use futures::{SinkExt, StreamExt};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, connect_async, tungstenite::Message};

fnrpc::define_ctx!();

#[fnrpc::rpc_subscribe]
fn two_items(input: String) -> impl futures::Stream<Item = String> {
    futures::stream::iter(vec![format!("{input}-1"), format!("{input}-2")])
}

async fn spawn(store: Arc<InMemorySessionStore>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let router = Arc::new(
        fnrpc::router::RpcRouterBuilder::<()>::new()
            .subscribe(__fnrpc_token_two_items)
            .build(),
    );
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let ws = accept_async(socket).await.unwrap();
            let r = router.clone();
            let s = store.clone();
            tokio::spawn(handle_connection_with_sessions(
                r,
                (),
                fnrpc_ws::TungsteniteIo(ws),
                s,
            ));
        }
    });
    url
}

async fn recv(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> WsResponse {
    loop {
        let msg = ws.next().await.unwrap().unwrap();
        let bytes = match msg {
            Message::Binary(b) => b.to_vec(),
            Message::Text(t) => t.as_bytes().to_vec(),
            _ => continue,
        };
        if let Ok(r) = WsResponse::from_bytes(&bytes) {
            return r;
        }
    }
}

#[tokio::test]
async fn resume_across_connections() {
    let shared = Arc::new(InMemorySessionStore::new());
    let url = spawn(shared.clone()).await;

    // Connection 1: negotiate hello (capture session), start a 2-item stream,
    // read only the first chunk, then disconnect.
    let (mut ws, _) = connect_async(&url).await.unwrap();
    ws.send(Message::Binary(
        serde_json::to_vec(&WsRequest::hello("fnrpc.json.v1"))
            .unwrap()
            .into(),
    ))
    .await
    .unwrap();
    let hello = recv(&mut ws).await;
    let session = match hello.kind {
        WsResponseKind::Hello { session, .. } => session,
        _ => panic!(),
    };
    let start = WsRequest {
        id: 7,
        path: "two_items".into(),
        input: r#""x""#.into(),
        ..Default::default()
    };
    ws.send(Message::Binary(serde_json::to_vec(&start).unwrap().into()))
        .await
        .unwrap();
    let c1 = recv(&mut ws).await;
    match c1.kind {
        WsResponseKind::Chunk { seq, .. } => assert_eq!(seq, 1),
        _ => panic!(),
    }
    drop(ws);

    // Connection 2: resume from cursor 1 — expect only chunk 2 replayed.
    let (mut ws2, _) = connect_async(&url).await.unwrap();
    ws2.send(Message::Binary(
        serde_json::to_vec(&WsRequest::resume(session, vec![(7, 1)]))
            .unwrap()
            .into(),
    ))
    .await
    .unwrap();
    let replayed = recv(&mut ws2).await;
    match replayed.kind {
        WsResponseKind::Chunk { seq, data } => {
            assert_eq!(seq, 2);
            assert_eq!(data, r#""x-2""#);
        }
        _ => panic!(),
    }
}
