//! Rust WS client: call, ping, and reconnect after a dropped connection.
use fnrpc::router::RpcRouterBuilder;
use fnrpc_ws::client::{RetryPolicy, WsClient};
use fnrpc_ws::{WsResponseKind, handle_connection};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[fnrpc::rpc(method = "get")]
async fn echo(input: String) -> String {
    input
}

fn router() -> Arc<fnrpc::router::RpcRouter<()>> {
    Arc::new(
        RpcRouterBuilder::<()>::new()
            .route_fn(__fnrpc_echo_struct)
            .build(),
    )
}

async fn spawn_server(listener: TcpListener) {
    let r = router();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let ws = accept_async(socket).await.unwrap();
            let r = Arc::clone(&r);
            tokio::spawn(handle_connection(r, (), fnrpc_ws::TungsteniteIo(ws)));
        }
    });
}

#[tokio::test]
async fn client_call_and_ping() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    spawn_server(listener).await;

    let client = WsClient::connect(&url).await.unwrap();
    let resp = client.call("echo", r#""hello""#).await.unwrap();
    match resp.kind {
        WsResponseKind::Ok { data } => assert_eq!(data, r#""hello""#),
        _ => panic!(),
    }
    client.ping(7).await.unwrap();
}

#[tokio::test]
async fn retry_policy_delays() {
    use fnrpc_ws::client::RetryPolicy;
    assert!(matches!(RetryPolicy::Never.delay(0), None));
    let fixed = RetryPolicy::Fixed {
        max: 2,
        delay: Duration::from_millis(10),
    };
    assert!(fixed.delay(0).is_some());
    assert!(fixed.delay(1).is_some());
    assert!(fixed.delay(2).is_none());
    let exp = RetryPolicy::Exponential {
        max: 3,
        base: Duration::from_millis(10),
        cap: Duration::from_millis(100),
    };
    assert_eq!(exp.delay(0), Some(Duration::from_millis(10)));
    assert_eq!(exp.delay(1), Some(Duration::from_millis(20)));
    assert_eq!(exp.delay(3), None);
}

#[tokio::test]
async fn negotiate_hello() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    spawn_server(listener).await;
    let mut client = WsClient::connect(&url).await.unwrap();
    let n = client.negotiate("fnrpc.json.v1").await.unwrap();
    assert_eq!(n.codec, "fnrpc.json.v1");
    assert!(n.max_frame > 0);
    assert!(n.window > 0);
    assert_eq!(client.negotiated(), Some(&n));
}

#[tokio::test]
async fn heartbeat_keeps_healthy_connection_alive() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    spawn_server(listener).await;
    let hb = fnrpc_ws::client::Heartbeat {
        interval: Duration::from_millis(20),
        timeout: Duration::from_millis(50),
        enabled: true,
    };
    let client = WsClient::connect_with_all(&url, RetryPolicy::Never, hb)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    let resp = client.call("echo", r#""still alive""#).await.unwrap();
    match resp.kind {
        WsResponseKind::Ok { data } => assert_eq!(data, r#""still alive""#),
        _ => panic!(),
    }
}
