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

pub mod client;

use std::collections::HashMap;
use std::sync::Arc;

use fnrpc::handler::CallResult;
use fnrpc::router::RpcRouter;
pub use fnrpc::ws_protocol::{WsRequest, WsResponse, WsResponseKind};
use futures::{SinkExt, StreamExt};
use tokio::sync::{mpsc, oneshot};

/// Maximum accepted frame size (1 MiB).
pub const MAX_FRAME_BYTES: u32 = 1024 * 1024;
/// Default ack window for backpressure-enabled subscriptions.
pub const DEFAULT_WINDOW: u32 = 8;

/// A transport-neutral WebSocket byte channel. Implement this for any WS
/// library (tungstenite, axum's WebSocket, xitca's WS, ...) so the same
/// multiplexed call/subscription logic can be reused.
pub trait WsIo: Send {
    /// Receive the next message's bytes, or `None` when the peer closed.
    fn recv(&mut self)
    -> impl std::future::Future<Output = Option<Result<Vec<u8>, String>>> + Send;
    /// Send a binary message.
    fn send(
        &mut self,
        bytes: Vec<u8>,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;
    /// Close the channel.
    fn close(&mut self) -> impl std::future::Future<Output = Result<(), String>> + Send;
}

/// Adapter for `tokio_tungstenite::WebSocketStream<S>`.
pub struct TungsteniteIo<S>(pub tokio_tungstenite::WebSocketStream<S>);

impl<S> WsIo for TungsteniteIo<S>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    async fn recv(&mut self) -> Option<Result<Vec<u8>, String>> {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        loop {
            match self.0.next().await {
                Some(Ok(Message::Binary(b))) => return Some(Ok(b.to_vec())),
                Some(Ok(Message::Text(t))) => return Some(Ok(t.as_bytes().to_vec())),
                Some(Ok(Message::Close(_))) | None => return None,
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Some(Err(e.to_string())),
            }
        }
    }
    async fn send(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        use futures::SinkExt;
        use tokio_tungstenite::tungstenite::Message;
        self.0
            .send(Message::Binary(bytes.into()))
            .await
            .map_err(|e| e.to_string())
    }
    async fn close(&mut self) -> Result<(), String> {
        use futures::SinkExt;
        SinkExt::close(&mut self.0).await.map_err(|e| e.to_string())
    }
}

/// Serve one WebSocket connection until the peer disconnects.
///
/// `Ctx` is cloned per request (the router hands `&Ctx` to handlers), so the
/// caller supplies an owned context. A new `Extensions` map is created per
/// request, matching the HTTP adapters.
///
/// Responses are sent from a single writer task fed by an mpsc channel, so
/// multiple concurrent calls/subscriptions never race on the WS sink.
pub async fn handle_connection<Ctx, W: WsIo>(
    router: Arc<RpcRouter<Ctx>>,
    ctx: Ctx,
    ws: W,
) -> Result<(), String>
where
    Ctx: Send + Sync + Clone + 'static,
    W: 'static,
{
    handle_connection_impl(router, ctx, ws, None, None).await
}

/// Serve one request: either one response (unary) or an incremental stream
/// that pushes each chunk as its own WS message.
async fn serve_request<Ctx>(
    router: Arc<RpcRouter<Ctx>>,
    ctx: Ctx,
    req: WsRequest,
    tx: mpsc::UnboundedSender<Vec<u8>>,
    cancel: oneshot::Receiver<()>,
    mut ack_rx: Option<mpsc::Receiver<()>>,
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
            let mut seq = 0u64;
            tokio::pin!(cancel);
            loop {
                tokio::select! {
                    item = stream.next() => {
                        match item {
                            Some(Ok(bytes)) => {
                                seq += 1;
                                let response = WsResponse::chunk_seq(req.id, bytes.into_owned(), seq);
                                if let Ok(bytes) = response.to_bytes() {
                                    if tx.send(bytes).is_err() { break; }
                                }
                                // Ack-based backpressure: wait for the client to
                                // consume this chunk before producing the next.
                                if let Some(rx) = &mut ack_rx {
                                    if rx.recv().await.is_none() { break; }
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

// ── Bidirectional streams ─────────────────────────────────────────────────

use std::future::Future;
use std::pin::Pin;

/// A procedure whose input is a stream of items from the client.
///
/// Bidi handlers are registered separately from the normal router; they
/// receive an item receiver and produce a stream of output items.
pub trait BidiFn: Send + Sync + 'static {
    /// Start this call with the item stream supplied by the client.
    fn exec(
        &self,
        id: u64,
        items: mpsc::Receiver<Vec<u8>>,
        tx: mpsc::UnboundedSender<Vec<u8>>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>>;
}

/// A collection of bidi handlers keyed by procedure path.
#[derive(Clone, Default)]
pub struct BidiRegistry {
    handlers: HashMap<String, Arc<dyn BidiFn>>,
}

impl BidiRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(mut self, path: impl Into<String>, handler: impl BidiFn) -> Self {
        self.handlers.insert(path.into(), Arc::new(handler));
        self
    }
}

/// Like [`handle_connection`], but also serves bidirectional procedures.
///
/// For a call whose path is registered in `bidi`, the server creates an item
/// channel; subsequent `WsRequest::item(id, …)` frames feed that channel.
/// The handler owns the channel and decides when to finish (it sends its own
/// `Chunk`/`End` frames through the shared response sink it captures).
pub async fn handle_connection_bidi<Ctx, W>(
    router: Arc<RpcRouter<Ctx>>,
    ctx: Ctx,
    ws: W,
    bidi: BidiRegistry,
) -> Result<(), String>
where
    Ctx: Send + Sync + Clone + 'static,
    W: WsIo + 'static,
{
    // The bidi path shares the normal driver with item routing layered on top.
    handle_connection_impl(router, ctx, ws, Some(bidi), None).await
}

/// Serve a connection with a shared session store, enabling cross-connection
/// resume: the client can disconnect and later send `Resume` with the session
/// id from `Hello` plus cursors to replay missed chunks.
pub async fn handle_connection_with_sessions<Ctx, W>(
    router: Arc<RpcRouter<Ctx>>,
    ctx: Ctx,
    ws: W,
    store: Arc<dyn SessionStore>,
) -> Result<(), String>
where
    Ctx: Send + Sync + Clone + 'static,
    W: WsIo + 'static,
{
    handle_connection_impl(router, ctx, ws, None, Some(store)).await
}

/// Internal driver with optional bidi support.
async fn handle_connection_impl<Ctx, W>(
    router: Arc<RpcRouter<Ctx>>,
    ctx: Ctx,
    mut ws: W,
    bidi: Option<BidiRegistry>,
    sessions: Option<Arc<dyn SessionStore>>,
) -> Result<(), String>
where
    Ctx: Send + Sync + Clone + 'static,
    W: WsIo + 'static,
{
    let session = sessions
        .as_ref()
        .map(|s| s.new_session())
        .unwrap_or_else(|| {
            let mut seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos() as u64;
            seed ^= (&router as *const _ as usize) as u64;
            seed
        });
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let mut cancels: HashMap<u64, oneshot::Sender<()>> = HashMap::new();
    let mut acks: HashMap<u64, mpsc::Sender<()>> = HashMap::new();
    let mut bidi_items: HashMap<u64, mpsc::Sender<Vec<u8>>> = HashMap::new();
    // Per-session resume buffer: call id -> (sequence, frames).
    let mut buffer: HashMap<u64, Vec<(u64, Vec<u8>)>> = HashMap::new();
    let mut client_eof = false;

    loop {
        tokio::select! {
            frame = ws.recv() => {
                let bytes = match frame {
                    Some(Ok(bytes)) => bytes,
                    Some(Err(_)) | None => break,
                };
                if bytes.len() > MAX_FRAME_BYTES as usize {
                    let err = fnrpc::error::RpcErr::new("FRAME_TOO_LARGE", "frame exceeds MAX_FRAME_BYTES");
                    if let Ok(b) = WsResponse::err(0, err).to_bytes() { let _ = tx.send(b); }
                    continue;
                }
                let req = match WsRequest::from_bytes(&bytes) {
                    Ok(req) => req,
                    Err(err) => {
                        if let Ok(bytes) = WsResponse::err(0, err).to_bytes() { let _ = tx.send(bytes); }
                        continue;
                    }
                };
                if let Some((resume_session, calls)) = req.resume {
                    for (id, cursor) in calls {
                        let frames = match &sessions {
                            Some(store) => store.after(resume_session, id, cursor),
                            None if resume_session == session => buffer.get(&id)
                                .map(|f| f.iter().filter(|(s, _)| *s > cursor).map(|(_, b)| b.clone()).collect())
                                .unwrap_or_default(),
                            None => Vec::new(),
                        };
                        for bytes in frames { let _ = tx.send(bytes); }
                    }
                    continue;
                }
                if req.eof {
                    if req.id == 0 {
                        // Connection-level half-close: no more calls will be
                        // opened, but existing ones continue to completion.
                        client_eof = true;
                    } else {
                        // Per-call half-close: dropping the sender makes the
                        // bidi handler's item stream end normally. The handler
                        // still sends its own End frame.
                        bidi_items.remove(&req.id);
                    }
                    continue;
                }
                if let Some(data) = req.item {
                    if let Some(sender) = bidi_items.get(&req.id) { let _ = sender.try_send(data.into_bytes()); }
                    continue;
                }
                if let Some(offers) = req.hello {
                    let codec = offers.iter().find(|o| o.as_str() == "fnrpc.json.v1")
                        .cloned().unwrap_or_else(|| "fnrpc.json.v1".to_string());
                    if let Ok(bytes) = WsResponse::hello(codec, MAX_FRAME_BYTES, DEFAULT_WINDOW, session).to_bytes() {
                        let _ = tx.send(bytes);
                    }
                    continue;
                }
                if let Some(nonce) = req.ping {
                    if let Ok(bytes) = WsResponse::pong(nonce).to_bytes() { let _ = tx.send(bytes); }
                    continue;
                }
                if let Some(acked_id) = req.ack {
                    if let Some(sender) = acks.get(&acked_id) { let _ = sender.try_send(()); }
                    continue;
                }
                if req.cancel || req.interrupt.is_some() {
                    cancels.remove(&req.id);
                    acks.remove(&req.id);
                    bidi_items.remove(&req.id);
                    continue;
                }

                if client_eof {
                    let err = fnrpc::error::RpcErr::new("CLIENT_EOF", "client half-closed the connection");
                    if let Ok(b) = WsResponse::err(req.id, err).to_bytes() { let _ = tx.send(b); }
                    continue;
                }

                // Bidi path: start the registered handler with an item channel.
                if let Some(handler) = bidi.as_ref().and_then(|r| r.handlers.get(&req.path)) {
                    let (item_tx, item_rx) = mpsc::channel::<Vec<u8>>(32);
                    bidi_items.insert(req.id, item_tx);
                    let handler = Arc::clone(handler);
                    let tx = tx.clone();
                    let id = req.id;
                    tokio::spawn(async move {
                        handler.exec(id, item_rx, tx).await;
                    });
                    continue;
                }

                let router = Arc::clone(&router);
                let ctx = ctx.clone();
                let tx = tx.clone();
                let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
                cancels.insert(req.id, cancel_tx);
                let ack_rx = if req.ack_mode {
                    let (ack_tx, ack_rx) = mpsc::channel::<()>(1);
                    acks.insert(req.id, ack_tx);
                    Some(ack_rx)
                } else { None };
                tokio::spawn(async move {
                    serve_request(router, ctx, req, tx, cancel_rx, ack_rx).await;
                });
            }
            Some(bytes) = rx.recv() => {
                // Record chunk frames for resume replay.
                if let Ok(resp) = WsResponse::from_bytes(&bytes) {
                    if let WsResponseKind::Chunk { seq, .. } = resp.kind {
                        if seq > 0 {
                            if let Some(store) = &sessions {
                                store.record(session, resp.id, seq, bytes.clone());
                            } else {
                                let entry = buffer.entry(resp.id).or_default();
                                entry.push((seq, bytes.clone()));
                                if entry.len() > 1024 { entry.remove(0); }
                            }
                        }
                    }
                }
                if ws.send(bytes).await.is_err() { break; }
            }
        }
    }
    cancels.clear();
    let _ = ws.close().await;
    Ok(())
}

// ── Cross-connection session store ────────────────────────────────────────

/// Durable-enough state for cross-connection resume.
///
/// The server hands out a session id in `Hello`; the client can reconnect and
/// send `Resume{session, [(call_id, cursor)]}` to replay chunks after a
/// cursor. Implementations can keep state in memory or back it with a store.
pub trait SessionStore: Send + Sync + 'static {
    /// Create a new session and return its id.
    fn new_session(&self) -> u64;
    /// Append a chunk frame `(seq, bytes)` for a call in a session.
    fn record(&self, session: u64, call_id: u64, seq: u64, bytes: Vec<u8>);
    /// Return chunk frames for `call_id` with `seq > cursor`.
    fn after(&self, session: u64, call_id: u64, cursor: u64) -> Vec<Vec<u8>>;
    /// Forget a session (e.g. after all its calls are done).
    fn drop_session(&self, session: u64);
}

/// In-memory session store. Shared between connections via `Arc`, with a
/// bounded ring buffer per call (oldest chunks dropped when full).
pub struct InMemorySessionStore {
    inner: std::sync::Mutex<Inner>,
}

struct Inner {
    next: u64,
    sessions: HashMap<u64, HashMap<u64, Vec<(u64, Vec<u8>)>>>,
}

impl Default for InMemorySessionStore {
    fn default() -> Self {
        Self {
            inner: std::sync::Mutex::new(Inner {
                next: 1,
                sessions: HashMap::new(),
            }),
        }
    }
}

impl InMemorySessionStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Maximum chunks retained per call.
    pub const MAX_PER_CALL: usize = 1024;
}

impl SessionStore for InMemorySessionStore {
    fn new_session(&self) -> u64 {
        let mut inner = self.inner.lock().unwrap();
        let id = inner.next;
        inner.next = inner.next.wrapping_add(1);
        inner.sessions.insert(id, HashMap::new());
        id
    }

    fn record(&self, session: u64, call_id: u64, seq: u64, bytes: Vec<u8>) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(calls) = inner.sessions.get_mut(&session) {
            let entry = calls.entry(call_id).or_default();
            entry.push((seq, bytes));
            if entry.len() > Self::MAX_PER_CALL {
                entry.remove(0);
            }
        }
    }

    fn after(&self, session: u64, call_id: u64, cursor: u64) -> Vec<Vec<u8>> {
        let inner = self.inner.lock().unwrap();
        inner
            .sessions
            .get(&session)
            .and_then(|calls| calls.get(&call_id))
            .map(|frames| {
                frames
                    .iter()
                    .filter(|(s, _)| *s > cursor)
                    .map(|(_, b)| b.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn drop_session(&self, session: u64) {
        self.inner.lock().unwrap().sessions.remove(&session);
    }
}
