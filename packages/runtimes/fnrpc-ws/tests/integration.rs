//! End-to-end: a WS client calls unary and subscribe procedures through the
//! `fnrpc-ws` adapter, which dispatches via `RpcRouter::dispatch_call`.

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use std::sync::Arc;

use fnrpc::router::RpcRouterBuilder;
use fnrpc::{rpc_query, rpc_subscribe};
use fnrpc_ws::{TungsteniteIo, WsRequest, WsResponse, WsResponseKind, handle_connection};
use futures::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, connect_async, tungstenite::Message};

#[rpc_query]
async fn echo(input: String) -> String {
    input
}

#[rpc_subscribe]
fn echo_stream(input: String) -> impl futures::Stream<Item = String> {
    futures::stream::iter(vec![format!("{input}-1"), format!("{input}-2")])
}

#[rpc_subscribe]
fn slow_stream(input: String) -> impl futures::Stream<Item = String> {
    let mut n = 0u64;
    futures::stream::unfold(n, move |_| {
        let input = input.clone();
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            n += 1;
            Some((format!("{input}-{n}"), n))
        }
    })
}

async fn spawn_server() -> String {
    let router = Arc::new(
        RpcRouterBuilder::<()>::new()
            .route_fn(__fnrpc_echo_struct)
            .subscribe(__fnrpc_echo_stream_struct)
            .subscribe(__fnrpc_slow_stream_struct)
            .build(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            let router = Arc::clone(&router);
            tokio::spawn(handle_connection(router, (), TungsteniteIo(ws)));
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
        cancel: false,
        ..Default::default()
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
            assert_eq!(data, r#""hello""#);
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
        cancel: false,
        ..Default::default()
    };
    sink.send(Message::Binary(serde_json::to_vec(&req).unwrap().into()))
        .await
        .unwrap();

    // Each chunk arrives as its own WS message, pushed incrementally.
    let mut frames = Vec::new();
    for _ in 0..3 {
        let response = source.next().await.unwrap().unwrap();
        let Message::Binary(bytes) = response else {
            panic!("unexpected frame")
        };
        frames.push(WsResponse::from_bytes(&bytes).unwrap());
    }

    assert!(matches!(frames[0].kind, WsResponseKind::Chunk { .. }));
    assert!(matches!(frames[1].kind, WsResponseKind::Chunk { .. }));
    assert!(matches!(frames[2].kind, WsResponseKind::End));
    match &frames[0].kind {
        WsResponseKind::Chunk { data, .. } => {
            assert_eq!(data, r#""tick-1""#);
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn ws_subscription_can_be_cancelled() {
    let url = spawn_server().await;
    let (ws, _) = connect_async(&url).await.unwrap();
    let (mut sink, mut source) = ws.split();
    let req = WsRequest {
        id: 11,
        path: "slow_stream".into(),
        input: r#""x""#.into(),
        cancel: false,
        ..Default::default()
    };
    sink.send(Message::Binary(serde_json::to_vec(&req).unwrap().into()))
        .await
        .unwrap();

    // Consume the first chunk, then cancel.
    let first = source.next().await.unwrap().unwrap();
    let Message::Binary(bytes) = first else {
        panic!("unexpected frame")
    };
    assert!(matches!(
        WsResponse::from_bytes(&bytes).unwrap().kind,
        WsResponseKind::Chunk { .. }
    ));

    let cancel = WsRequest {
        id: 11,
        path: String::new(),
        input: fnrpc_ws::WsPayload::default(),
        cancel: true,
        ..Default::default()
    };
    sink.send(Message::Binary(serde_json::to_vec(&cancel).unwrap().into()))
        .await
        .unwrap();

    // The subscription task stops and emits an End frame (no second chunk).
    let next = source.next().await.unwrap().unwrap();
    let Message::Binary(bytes) = next else {
        panic!("unexpected frame")
    };
    assert!(matches!(
        WsResponse::from_bytes(&bytes).unwrap().kind,
        WsResponseKind::End
    ));
}

#[tokio::test]
async fn ws_unknown_path_returns_error() {
    let url = spawn_server().await;
    let response = call(&url, 9, "no_such_proc", "null").await;
    assert_eq!(response.id, 9);
    assert!(matches!(response.kind, WsResponseKind::Err { .. }));
}

// ── Effect-RPC-style control frames ────────────────────────────────────

#[tokio::test]
async fn ping_pong() {
    let url = spawn_server().await;
    let (mut ws, _) = connect_async(&url).await.unwrap();
    ws.send(Message::Binary(
        serde_json::to_vec(&WsRequest::ping(42)).unwrap().into(),
    ))
    .await
    .unwrap();
    let msg = ws.next().await.unwrap().unwrap();
    let bytes = match msg {
        Message::Binary(b) => b.to_vec(),
        Message::Text(t) => t.as_bytes().to_vec(),
        _ => panic!(),
    };
    let resp = WsResponse::from_bytes(&bytes).unwrap();
    assert!(matches!(resp.kind, WsResponseKind::Pong { nonce: 42 }));
}

#[tokio::test]
async fn ack_backpressure_paces_chunks() {
    let url = spawn_server().await;
    let (mut ws, _) = connect_async(&url).await.unwrap();
    let req = WsRequest {
        id: 9,
        path: "echo_stream".into(),
        input: r#""x""#.into(),
        ack_mode: true,
        ..Default::default()
    };
    ws.send(Message::Binary(serde_json::to_vec(&req).unwrap().into()))
        .await
        .unwrap();

    // First chunk arrives immediately.
    let first = read_response(&mut ws).await;
    assert!(matches!(first.kind, WsResponseKind::Chunk { .. }));

    // Without an ack, no second chunk arrives within 300ms.
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(300),
            read_response(&mut ws)
        )
        .await
        .is_err()
    );

    // Ack the first chunk -> second chunk arrives.
    ws.send(Message::Binary(
        serde_json::to_vec(&WsRequest::ack(9)).unwrap().into(),
    ))
    .await
    .unwrap();
    let second = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        read_response(&mut ws),
    )
    .await
    .unwrap();
    assert!(matches!(second.kind, WsResponseKind::Chunk { .. }));

    ws.send(Message::Binary(
        serde_json::to_vec(&WsRequest::ack(9)).unwrap().into(),
    ))
    .await
    .unwrap();
    let end = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        read_response(&mut ws),
    )
    .await
    .unwrap();
    assert!(matches!(end.kind, WsResponseKind::End));
}

async fn read_response(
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
        if let Ok(resp) = WsResponse::from_bytes(&bytes) {
            return resp;
        }
    }
}

#[tokio::test]
async fn interrupt_stops_stream() {
    let url = spawn_server().await;
    let (mut ws, _) = connect_async(&url).await.unwrap();
    let req = WsRequest {
        id: 4,
        path: "slow_stream".into(),
        input: r#""s""#.into(),
        ..Default::default()
    };
    ws.send(Message::Binary(serde_json::to_vec(&req).unwrap().into()))
        .await
        .unwrap();
    let _first = read_response(&mut ws).await;
    ws.send(Message::Binary(
        serde_json::to_vec(&WsRequest::interrupt(4, "client done"))
            .unwrap()
            .into(),
    ))
    .await
    .unwrap();
    let end = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        read_response(&mut ws),
    )
    .await
    .unwrap();
    assert!(matches!(end.kind, WsResponseKind::End));
}

// ── Typed error over WS ───────────────────────────────────────────────────

#[derive(Debug, serde::Serialize, specta::Type, fnrpc::RpcError)]
#[rpc_error(code = "ROLLBACK")]
struct Rollback {
    title: &'static str,
}
impl std::fmt::Display for Rollback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "rollback: {}", self.title)
    }
}

#[fnrpc::rpc_query]
fn typed_error_ws(ok: bool) -> Result<String, Rollback> {
    if ok { Ok("ok".into()) } else { Err(Rollback { title: "old" }) }
}

#[tokio::test]
async fn typed_error_uses_ws_err_frame() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let router = Arc::new(
        RpcRouterBuilder::<()>::new()
            .route_fn(__fnrpc_typed_error_ws_struct)
            .build(),
    );
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let ws = accept_async(socket).await.unwrap();
            let r = router.clone();
            tokio::spawn(handle_connection(r, (), TungsteniteIo(ws)));
        }
    });

    let mut ws = connect_async(&url).await.unwrap().0;
    ws.send(Message::Binary(
        serde_json::to_vec(&WsRequest {
            id: 1, path: "typed_error_ws".into(),
            input: "false".into(), ..Default::default()
        }).unwrap().into(),
    )).await.unwrap();
    let resp = loop {
        let m = ws.next().await.unwrap().unwrap();
        let bytes = match m { Message::Binary(b) => b.to_vec(), Message::Text(t) => t.as_bytes().to_vec(), _ => continue };
        let resp = WsResponse::from_bytes(&bytes).unwrap();
        if resp.id == 1 { break resp; }
    };
    match resp.kind {
        WsResponseKind::Err { error } => {
            assert_eq!(error.code.as_str(), "ROLLBACK");
            assert_eq!(error.data["title"], "old");
            assert_eq!(error.message, "rollback: old");
        }
        _ => panic!("expected Err frame"),
    }
}
