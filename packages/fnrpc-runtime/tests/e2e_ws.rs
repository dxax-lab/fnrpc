//! End-to-end: fnrpc-runtime Server over WS, typed error, ConnHandle identity.

fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use fnrpc::error::RpcStatusCode;
use fnrpc::state::StateRef;
use fnrpc_runtime::{ConnHandle, Server, router};
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
struct AppState {
    label: String,
}
impl fnrpc::state::BorrowState<String> for AppState {
    fn borrow_state(&self) -> &String {
        &self.label
    }
}

#[derive(Debug, serde::Serialize, specta::Type, fnrpc::RpcError)]
#[rpc_error(code = "NOT_FOUND")]
struct NotFound {
    id: u64,
}
impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not found: {}", self.id)
    }
}

#[fnrpc::rpc_query]
async fn find(_ctx: &AppState, label: StateRef<'_, String>, id: u64) -> Result<String, NotFound> {
    if id == 0 {
        Ok(label.to_string())
    } else {
        Err(NotFound { id })
    }
}

#[tokio::test]
async fn server_serves_ws_with_typed_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);

    let rt = router::<AppState>().route_fn(__fnrpc_find_struct).build();
    let server = Server::new(
        rt,
        AppState {
            label: "app".into(),
        },
    );
    tokio::spawn(server.serve_ws(addr.to_string()));

    // Wait for bind by retrying connect.
    // Give the server a moment to bind by polling with a real WS handshake.
    let mut connected = false;
    for _ in 0..50 {
        if let Ok(stream) = tokio::net::TcpStream::connect(addr).await {
            if let Ok((ws, _)) = tokio_tungstenite::client_async("ws://localhost", stream).await {
                connected = true;
                drop(ws);
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(connected, "server did not start");

    // Real RPC call through the runtime server: success + typed error.
    let client = fnrpc_ws::client::WsClient::connect(format!("ws://{addr}"))
        .await
        .unwrap();
    let ok = client.call("find", r#"0"#).await.unwrap();
    assert!(
        matches!(ok.kind, fnrpc_ws::WsResponseKind::Ok { .. }),
        "{ok:?}"
    );
    let err = client.call("find", r#"7"#).await.unwrap();
    match err.kind {
        fnrpc_ws::WsResponseKind::Err { error } => {
            assert_eq!(error.code.as_str(), "NOT_FOUND");
            assert_eq!(error.data["id"], 7);
        }
        _ => panic!("expected typed error"),
    }
    // ConnHandle wire skeletons report UNIMPLEMENTED until MCP lands.
    let handle = ConnHandle::new(42, tokio::sync::mpsc::unbounded_channel().0);
    assert_eq!(handle.id(), 42);
    assert!(
        handle
            .request("elicitation/create", serde_json::json!({}))
            .await
            .is_err()
    );
    assert!(
        handle
            .notify("notifications/progress", serde_json::json!({}))
            .is_err()
    );
    let _ = RpcStatusCode::BadRequest; // enum reachable
}
