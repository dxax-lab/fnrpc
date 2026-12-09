//! WebSocket per-call allocation comparison.
//!
//! Each variant runs a real server on an ephemeral port. The client connects,
//! completes the WS handshake (outside the profiler), then performs N
//! request/response round-trips while dhat records allocations.
//!
//! fnrpc variants send a `WsRequest` frame and receive a `WsResponse`; raw
//! framework variants echo a text frame — they measure the framework's own
//! per-message WS overhead.

use std::sync::Arc;

use dhat::{HeapStats, Profiler};
use fnrpc_ws::protocol::WsRequest;
use futures::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::tungstenite::Message;

type ClientWs = tokio_tungstenite::WebSocketStream<MaybeTlsStream<TcpStream>>;

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[fnrpc::rpc(method = "get")]
async fn ws_echo(input: String) -> String {
    input
}

fn report(name: &str, n: usize) {
    let s = HeapStats::get();
    eprintln!(
        "{name}: {:>9}B, {:>7} blks  ({:>7.1}B, {:>6.1}blks/op)",
        s.total_bytes,
        s.total_blocks,
        s.total_bytes as f64 / n as f64,
        s.total_blocks as f64 / n as f64
    );
}

fn free_addr() -> std::net::SocketAddr {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let a = l.local_addr().unwrap();
    drop(l);
    a
}

async fn connect(addr: std::net::SocketAddr, path: &str) -> ClientWs {
    // Retry briefly while the server starts.
    for _ in 0..50 {
        if let Ok((ws, _)) = tokio_tungstenite::connect_async(format!("ws://{addr}{path}")).await {
            return ws;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("could not connect to ws://{addr}{path}");
}

/// Drive N fnrpc call round-trips on a connected socket.
async fn drive_fnrpc(ws: &mut ClientWs, n: usize, name: &str) {
    let input = serde_json::to_string(&serde_json::json!("hello")).unwrap();
    let req = WsRequest {
        id: 1,
        path: "ws_echo".into(),
        input: input.clone().into(),
        cancel: false,
        ..Default::default()
    };
    let frame = Message::Text(serde_json::to_string(&req).unwrap().into());
    let _p = Profiler::builder()
        .file_name("benches/target/dhat-ws-heap.json")
        .build();
    let mut got = 0usize;
    for _ in 0..n {
        ws.send(frame.clone()).await.unwrap();
        while let Some(msg) = ws.next().await {
            if let Ok(Message::Text(t)) = msg {
                if t.as_bytes() != b"hello" {
                    eprintln!("WARNING {name}: unexpected echo: {t:?}");
                }
                got += 1;
                break;
            }
            if let Ok(Message::Binary(b)) = msg {
                if b.as_ref() != b"hello" {
                    eprintln!("WARNING {name}: unexpected echo: {b:?}");
                }
                got += 1;
                break;
            }
        }
    }
    if got != n {
        eprintln!("WARNING {name}: only {got}/{n} responses received");
    }
    report(name, n);
    drop(_p);
}

/// Drive N raw echo round-trips on a connected socket.
async fn drive_raw(ws: &mut ClientWs, n: usize, name: &str) {
    let frame = Message::Text("hello".into());
    let _p = Profiler::builder()
        .file_name("benches/target/dhat-ws-heap.json")
        .build();
    let mut got = 0usize;
    for _ in 0..n {
        ws.send(frame.clone()).await.unwrap();
        while let Some(msg) = ws.next().await {
            if let Ok(Message::Text(t)) = msg {
                if t.as_bytes() != b"hello" {
                    eprintln!("WARNING {name}: unexpected echo: {t:?}");
                }
                got += 1;
                break;
            }
            if let Ok(Message::Binary(b)) = msg {
                if b.as_ref() != b"hello" {
                    eprintln!("WARNING {name}: unexpected echo: {b:?}");
                }
                got += 1;
                break;
            }
        }
    }
    if got != n {
        eprintln!("WARNING {name}: only {got}/{n} responses received");
    }
    report(name, n);
    drop(_p);
}

// ── 1. fnrpc-ws standalone (tokio-tungstenite + TungsteniteIo) ──────────

pub async fn bench_fnrpc_ws(n: usize) {
    let router = Arc::new(
        fnrpc::router::RpcRouterBuilder::<()>::new()
            .route_fn(__fnrpc_ws_echo_struct)
            .build(),
    );
    let addr = free_addr();
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    let r = Arc::clone(&router);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let r = Arc::clone(&r);
            tokio::spawn(async move {
                let ws = tokio_tungstenite::accept_async(socket).await.unwrap();
                let _ = fnrpc_ws::handle_connection(r, (), fnrpc_ws::TungsteniteIo(ws)).await;
            });
        }
    });
    let mut ws = connect(addr, "/").await;
    drive_fnrpc(&mut ws, n, "fnrpc-ws/echo").await;
}

// ── 2. fnrpc-xitca (XitcaWsIo) ───────────────────────────────────────────

pub async fn bench_fnrpc_xitca(n: usize) {
    use fnrpc_xitca::ws::serve_ws;
    use tokio::sync::mpsc;
    use xitca_web::handler::{handler_service, websocket::WebSocket};
    use xitca_web::{App, route::get};

    async fn handler(mut ws: WebSocket) -> WebSocket {
        let sender = ws.msg_sender().downgrade();
        let (tx, rx) = mpsc::unbounded_channel();
        let router: Arc<fnrpc::router::RpcRouter<()>> = Arc::new(
            fnrpc::router::RpcRouterBuilder::<()>::new()
                .route_fn(__fnrpc_ws_echo_struct)
                .build(),
        );
        ws.on_msg(move |_, msg| {
            let tx = tx.clone();
            Box::pin(async move {
                let _ = tx.send(msg);
            })
        });
        tokio::spawn(serve_ws(router, (), sender, rx));
        ws
    }

    let addr = free_addr();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let _ = App::new()
                .at("/ws", get(handler_service(handler)))
                .serve()
                .bind(&addr.to_string())
                .unwrap()
                .run()
                .wait();
        });
    });
    let mut ws = connect(addr, "/ws").await;
    drive_fnrpc(&mut ws, n, "fnrpc-xitca/echo").await;
}

// ── 3. raw xitca-web websocket echo ──────────────────────────────────────

pub async fn bench_xitca(n: usize) {
    use xitca_web::handler::{handler_service, websocket::WebSocket};
    use xitca_web::{App, route::get};

    async fn handler(mut ws: WebSocket) -> WebSocket {
        ws.on_msg(|tx, msg| {
            Box::pin(async move {
                if let xitca_web::handler::websocket::Message::Text(t) = msg {
                    let _ = tx.text(t.as_bytes().to_vec()).await;
                }
            })
        });
        ws
    }

    let addr = free_addr();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let _ = App::new()
                .at("/ws", get(handler_service(handler)))
                .serve()
                .bind(&addr.to_string())
                .unwrap()
                .run()
                .wait();
        });
    });
    let mut ws = connect(addr, "/ws").await;
    drive_raw(&mut ws, n, "xitca-web/ws-echo").await;
}

// ── 4. fnrpc-axum (AxumWsIo) ─────────────────────────────────────────────

pub async fn bench_fnrpc_axum(n: usize) {
    use axum::{Router, extract::ws::WebSocketUpgrade, response::Response, routing::get};
    use fnrpc_axum::ws::AxumWsIo;

    async fn handler(ws: WebSocketUpgrade) -> Response {
        let router: Arc<fnrpc::router::RpcRouter<()>> = Arc::new(
            fnrpc::router::RpcRouterBuilder::<()>::new()
                .route_fn(__fnrpc_ws_echo_struct)
                .build(),
        );
        ws.on_upgrade(move |socket| async move {
            let _ = fnrpc_ws::handle_connection(router, (), AxumWsIo(socket)).await;
        })
    }

    let addr = free_addr();
    tokio::spawn(async move {
        let app = Router::new().route("/ws", get(handler));
        let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
        let _ = axum::serve(listener, app).await;
    });
    let mut ws = connect(addr, "/ws").await;
    drive_fnrpc(&mut ws, n, "fnrpc-axum/echo").await;
}

// ── 5. raw axum websocket echo ───────────────────────────────────────────

pub async fn bench_axum(n: usize) {
    use axum::{
        Router,
        extract::ws::{Message, WebSocketUpgrade},
        response::Response,
        routing::get,
    };

    async fn handler(ws: WebSocketUpgrade) -> Response {
        ws.on_upgrade(|mut socket| async move {
            while let Some(Ok(Message::Text(t))) = socket.next().await {
                let _ = socket.send(Message::Text(t)).await;
            }
        })
    }

    let addr = free_addr();
    tokio::spawn(async move {
        let app = Router::new().route("/ws", get(handler));
        let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
        let _ = axum::serve(listener, app).await;
    });
    let mut ws = connect(addr, "/ws").await;
    drive_raw(&mut ws, n, "axum/ws-echo").await;
}
