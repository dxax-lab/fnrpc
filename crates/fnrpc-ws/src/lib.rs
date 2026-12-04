//! WebSocket transport for fnrpc.
//!
//! One connection multiplexes many calls by request id. The adapter uses
//! [`RpcRouter::dispatch_call`](fnrpc::router::RpcRouter::dispatch_call), so it
//! sees the same `CallResult` abstraction as HTTP transports — no HTTP
//! concepts (`is_get`, `HttpInfo`) leak into the WS path.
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

use std::pin::Pin;
use std::sync::Arc;

use fnrpc::handler::CallResult;
use fnrpc::router::RpcRouter;
pub use fnrpc::ws_protocol::{WsRequest, WsResponse, WsResponseKind};
use futures::{SinkExt, StreamExt, stream::FuturesUnordered};
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Error as TungsteniteError;
use tokio_tungstenite::tungstenite::Message;

/// Serve one WebSocket connection until the peer disconnects.
///
/// `Ctx` is cloned per request (the router hands `&Ctx` to handlers), so the
/// caller supplies an owned context. A new `Extensions` map is created per
/// request, matching the HTTP adapters.
pub async fn handle_connection<Ctx>(
    router: Arc<RpcRouter<Ctx>>,
    ctx: Ctx,
    ws: WebSocketStream<TcpStream>,
) -> Result<(), TungsteniteError>
where
    Ctx: Send + Sync + Clone + 'static,
{
    let (mut sink, mut source) = ws.split();

    // Each active request produces at most one response stream; we collect
    // their first/next frame here so a long-running subscription never blocks
    // new requests from being accepted.
    let mut pending =
        FuturesUnordered::<Pin<Box<dyn futures::Future<Output = Option<Vec<u8>>> + Send>>>::new();

    loop {
        tokio::select! {
            frame = source.next() => {
                match frame {
                    Some(Ok(Message::Text(text))) => {
                        match WsRequest::from_bytes(text.as_bytes()) {
                            Ok(req) => {
                                let router = Arc::clone(&router);
                                let ctx = ctx.clone();
                                pending.push(Box::pin(async move {
                                    dispatch_one(router, ctx, req).await
                                }));
                            }
                            Err(err) => {
                                // Malformed frame: reply with an error using id 0
                                // (no reliable id available) and keep the connection.
                                let response = WsResponse::err(0, err).to_bytes().ok();
                                if let Some(bytes) = response {
                                    let _ = sink.send(Message::Binary(bytes.into())).await;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        match WsRequest::from_bytes(&bytes) {
                            Ok(req) => {
                                let router = Arc::clone(&router);
                                let ctx = ctx.clone();
                                pending.push(Box::pin(async move {
                                    dispatch_one(router, ctx, req).await
                                }));
                            }
                            Err(err) => {
                                let response = WsResponse::err(0, err).to_bytes().ok();
                                if let Some(bytes) = response {
                                    let _ = sink.send(Message::Binary(bytes.into())).await;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => { /* ping/pong/frame handled by tungstenite */ }
                    Some(Err(_)) => break,
                }
            }
            maybe_response = pending.next(), if !pending.is_empty() => {
                match maybe_response {
                    Some(Some(bytes)) => {
                        if sink.send(Message::Binary(bytes.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(None) | None => { /* request finished */ }
                }
            }
        }
    }

    let _ = sink.close().await;
    Ok(())
}

/// Dispatch one WS request through the unified `CallResult` path and produce
/// the response bytes to send back.
async fn dispatch_one<Ctx>(router: Arc<RpcRouter<Ctx>>, ctx: Ctx, req: WsRequest) -> Option<Vec<u8>>
where
    Ctx: Send + Sync + 'static,
{
    let input = fnrpc::ws_protocol::decode_input(&req.input);
    let mut extensions = fnrpc::Extensions::new();

    let result = match router.dispatch_call(&ctx, &req.path, &input, false, &mut extensions) {
        Ok(result) => result,
        Err(err) => return WsResponse::err(req.id, err).to_bytes().ok(),
    };

    match result {
        CallResult::Once(future) => match future.await {
            Ok(out) => WsResponse::ok(req.id, out.data.into_owned())
                .to_bytes()
                .ok(),
            Err(err) => WsResponse::err(req.id, err).to_bytes().ok(),
        },
        CallResult::Stream(stream) => {
            // Collect the whole stream into one batch of frames. This keeps
            // the adapter simple; a future version can stream chunks by
            // holding the stream in a per-connection task map.
            let mut frames = Vec::new();
            let mut stream = Box::pin(stream);
            while let Some(item) = stream.next().await {
                let frame = match item {
                    Ok(bytes) => WsResponse::chunk(req.id, bytes.into_owned()),
                    Err(err) => WsResponse::err(req.id, err),
                };
                if let Ok(bytes) = frame.to_bytes() {
                    frames.push(bytes);
                }
            }
            if let Ok(bytes) = WsResponse::end(req.id).to_bytes() {
                frames.push(bytes);
            }
            // Newline-delimited JSON: one WS message carries all frames, and
            // the client splits on '\n'. This avoids holding a per-request
            // sender task alive for the duration of a subscription.
            let mut out = Vec::new();
            for frame in frames {
                out.extend_from_slice(&frame);
                out.push(b'\n');
            }
            Some(out)
        }
    }
}
