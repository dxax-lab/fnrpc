//! Bidirectional stream: client pushes items, server echoes them back as chunks.
use fnrpc_ws::{WsRequest, WsResponse, WsResponseKind};
use fnrpc_ws::{BidiFn, BidiRegistry, WsResponse as WsResp, handle_connection_bidi};
use futures::{SinkExt, StreamExt};
use std::pin::Pin;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::{accept_async, connect_async, tungstenite::Message};

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

struct EchoBidi;
impl BidiFn for EchoBidi {
    fn exec(
        &self,
        id: u64,
        mut items: mpsc::Receiver<Vec<u8>>,
        tx: mpsc::UnboundedSender<Vec<u8>>,
    ) -> Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async move {
            while let Some(bytes) = items.recv().await {
                let resp = WsResp::chunk(id, bytes);
                if let Ok(b) = resp.to_bytes() {
                    if tx.send(b).is_err() {
                        break;
                    }
                }
            }
            if let Ok(b) = WsResp::end(id).to_bytes() {
                let _ = tx.send(b);
            }
        })
    }
}

#[tokio::test]
async fn bidi_echo() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let router = Arc::new(fnrpc::router::RpcRouterBuilder::<()>::new().build());
    let bidi = BidiRegistry::new().register("echo_bidi", EchoBidi);
    let bidi_for_server = bidi.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let ws = accept_async(socket).await.unwrap();
            let r = router.clone();
            tokio::spawn(handle_connection_bidi(
                r,
                (),
                fnrpc_ws::TungsteniteIo(ws),
                bidi_for_server.clone(),
            ));
        }
    });

    let (mut ws, _) = connect_async(&url).await.unwrap();
    // Start the bidi call.
    let start = WsRequest {
        id: 1,
        path: "echo_bidi".into(),
        ..Default::default()
    };
    ws.send(Message::Binary(serde_json::to_vec(&start).unwrap().into()))
        .await
        .unwrap();
    // Push two items.
    for s in ["one", "two"] {
        let item = WsRequest::item(1, s);
        ws.send(Message::Binary(serde_json::to_vec(&item).unwrap().into()))
            .await
            .unwrap();
    }

    let mut chunks = Vec::new();
    for _ in 0..2 {
        let msg = ws.next().await.unwrap().unwrap();
        let bytes = match msg {
            Message::Binary(b) => b.to_vec(),
            Message::Text(t) => t.as_bytes().to_vec(),
            _ => panic!(),
        };
        let resp = WsResponse::from_bytes(&bytes).unwrap();
        match resp.kind {
            WsResponseKind::Chunk { data, .. } => chunks.push(data),
            _ => panic!(),
        }
    }
    assert_eq!(chunks, vec!["one".to_string(), "two".to_string()]);
}

#[tokio::test]
async fn eof_half_closes_bidi_input() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let router = Arc::new(fnrpc::router::RpcRouterBuilder::<()>::new().build());
    let bidi = BidiRegistry::new().register("echo_bidi", EchoBidi);
    let bidi_for_server = bidi.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let ws = accept_async(socket).await.unwrap();
            let r = router.clone();
            tokio::spawn(handle_connection_bidi(
                r,
                (),
                fnrpc_ws::TungsteniteIo(ws),
                bidi_for_server.clone(),
            ));
        }
    });

    let (mut ws, _) = connect_async(&url).await.unwrap();
    let start = WsRequest {
        id: 5,
        path: "echo_bidi".into(),
        ..Default::default()
    };
    ws.send(Message::Binary(serde_json::to_vec(&start).unwrap().into()))
        .await
        .unwrap();
    ws.send(Message::Binary(
        serde_json::to_vec(&WsRequest::item(5, "x")).unwrap().into(),
    ))
    .await
    .unwrap();
    ws.send(Message::Binary(
        serde_json::to_vec(&WsRequest::eof(5)).unwrap().into(),
    ))
    .await
    .unwrap();

    let chunk = loop {
        let msg = ws.next().await.unwrap().unwrap();
        let bytes = match msg {
            Message::Binary(b) => b.to_vec(),
            Message::Text(t) => t.as_bytes().to_vec(),
            _ => continue,
        };
        let resp = fnrpc_ws::WsResponse::from_bytes(&bytes).unwrap();
        if let WsResponseKind::Chunk { data, .. } = resp.kind {
            break data;
        }
    };
    assert_eq!(chunk, "x");
    // After eof the handler ends normally.
    let end = loop {
        let msg = ws.next().await.unwrap().unwrap();
        let bytes = match msg {
            Message::Binary(b) => b.to_vec(),
            Message::Text(t) => t.as_bytes().to_vec(),
            _ => continue,
        };
        let resp = fnrpc_ws::WsResponse::from_bytes(&bytes).unwrap();
        if matches!(resp.kind, WsResponseKind::End) {
            break;
        }
    };
    let _ = end;
}
