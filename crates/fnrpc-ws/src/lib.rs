//! WebSocket transport for fnrpc.
//!
//! One connection multiplexes many calls by request id. The adapter uses
//! [`RpcRouter::dispatch_call`](fnrpc::router::RpcRouter::dispatch_call), so it
//! sees the same `CallResult` abstraction as HTTP transports — no HTTP
//! concepts (`is_get`, `HttpInfo`) leak into the WS path.
//!
//! Subscriptions stream **incrementally**: each item is sent as its own WS
//! message as soon as the handler produces it, and the client can stop a
//! subscription with a `{ "id": N, "cancel": true }` frame.
//!
//! # Usage
//!
//! ```ignore
//! let listener = TcpListener::bind("127.0.0.1:9000").await?;
//! while let Ok((socket, _)) = listener.accept().await {
//!     let ws = tokio_tungstenite::accept_async(socket).await?;
//!     tokio::spawn(fnrpc_ws::handle_connection(router.clone(), ctx.clone(), ws));
//! }
//! ```

use std::collections::HashMap;
use std::sync::Arc;

use fnrpc::handler::CallResult;
use fnrpc::router::RpcRouter;
pub use fnrpc::ws_protocol::{WsRequest, WsResponse, WsResponseKind};
use futures::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Error as TungsteniteError;
use tokio_tungstenite::tungstenite::Message;

/// Serve one WebSocket connection until the peer disconnects.
///
/// `Ctx` is cloned per request (the router hands `&Ctx` to handlers), so the
/// caller supplies an owned context. A new `Extensions` map is created per
/// request, matching the HTTP adapters.
///
/// Responses are sent from a single writer task fed by an mpsc channel, so
/// multiple concurrent calls/subscriptions never race on the WS sink.
pub async fn handle_connection<Ctx>(
    router: Arc<RpcRouter<Ctx>>,
    ctx: Ctx,
    ws: WebSocketStream<TcpStream>,
) -> Result<(), TungsteniteError>
where
    Ctx: Send + Sync + Clone + 'static,
{
    let (mut sink, mut source) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();

    // One cancel sender per active subscription id.
    let mut cancels: HashMap<u64, oneshot::Sender<()>> = HashMap::new();

    loop {
        tokio::select! {
            frame = source.next() => {
                let bytes = match frame {
                    Some(Ok(Message::Text(text))) => text.as_bytes().to_vec(),
                    Some(Ok(Message::Binary(bytes))) => bytes.to_vec(),
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => continue, // ping/pong handled by tungstenite
                    Some(Err(_)) => break,
                };

                let req = match WsRequest::from_bytes(&bytes) {
                    Ok(req) => req,
                    Err(err) => {
                        if let Ok(bytes) = WsResponse::err(0, err).to_bytes() {
                            let _ = tx.send(bytes);
                        }
                        continue;
                    }
                };

                if req.cancel {
                    // Dropping the oneshot sender signals the subscription
                    // task to exit; it sends its own End frame.
                    cancels.remove(&req.id);
                    continue;
                }

                let router = Arc::clone(&router);
                let ctx = ctx.clone();
                let tx = tx.clone();
                let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
                cancels.insert(req.id, cancel_tx);

                // All data the task needs is owned by the task itself, so the
                // future produced by dispatch_call can be awaited inside it.
                tokio::spawn(async move {
                    serve_request(router, ctx, req, tx, cancel_rx).await;
                });
            }
            Some(bytes) = rx.recv() => {
                if sink.send(Message::Binary(bytes.into())).await.is_err() {
                    break;
                }
            }
        }
    }

    cancels.clear();
    let _ = sink.close().await;
    Ok(())
}

/// Serve one request: either one response (unary) or an incremental stream
/// that pushes each chunk as its own WS message.
async fn serve_request<Ctx>(
    router: Arc<RpcRouter<Ctx>>,
    ctx: Ctx,
    req: WsRequest,
    tx: mpsc::UnboundedSender<Vec<u8>>,
    cancel: oneshot::Receiver<()>,
) where
    Ctx: Send + Sync + 'static,
{
    let input = fnrpc::ws_protocol::decode_input(&req.input);
    let mut extensions = fnrpc::Extensions::new();
    let result = match router.dispatch_call(&ctx, &req.path, &input, false, &mut extensions) {
        Ok(result) => result,
        Err(err) => {
            if let Ok(bytes) = WsResponse::err(req.id, err).to_bytes() {
                let _ = tx.send(bytes);
            }
            return;
        }
    };

    match result {
        CallResult::Once(future) => {
            let response = match future.await {
                Ok(out) => WsResponse::ok(req.id, out.data.into_owned()),
                Err(err) => WsResponse::err(req.id, err),
            };
            if let Ok(bytes) = response.to_bytes() {
                let _ = tx.send(bytes);
            }
        }
        CallResult::Stream(stream) => {
            let mut stream = Box::pin(stream);
            tokio::pin!(cancel);
            loop {
                tokio::select! {
                    item = stream.next() => {
                        match item {
                            Some(Ok(bytes)) => {
                                let response = WsResponse::chunk(req.id, bytes.into_owned());
                                if let Ok(bytes) = response.to_bytes() {
                                    if tx.send(bytes).is_err() { break; }
                                }
                            }
                            Some(Err(err)) => {
                                if let Ok(bytes) = WsResponse::err(req.id, err).to_bytes() {
                                    let _ = tx.send(bytes);
                                }
                                break;
                            }
                            None => break,
                        }
                    }
                    _ = &mut cancel => break,
                }
            }
            if let Ok(bytes) = WsResponse::end(req.id).to_bytes() {
                let _ = tx.send(bytes);
            }
        }
    }
}
