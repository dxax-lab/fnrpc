//! Rust WebSocket client for fnrpc procedures.
//!
//! One connection multiplexes calls by id. Reconnect is handled by a
//! [`RetryPolicy`]: when the socket drops, in-flight calls fail with a
//! transport error and the client reconnects before accepting new calls.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use fnrpc::ws_protocol::{WsPayload, WsRequest, WsResponse, WsResponseKind};
use futures::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, connect_async, tungstenite};

type Socket = tokio_tungstenite::WebSocketStream<MaybeTlsStream<TcpStream>>;

/// How to retry a broken WebSocket connection.
#[derive(Debug, Clone)]
pub enum RetryPolicy {
    /// Never reconnect; calls after a drop fail.
    Never,
    /// Reconnect up to `max` times with a fixed delay.
    Fixed { max: usize, delay: Duration },
    /// Reconnect up to `max` times with exponential backoff.
    Exponential {
        max: usize,
        base: Duration,
        cap: Duration,
    },
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self::Fixed {
            max: 3,
            delay: Duration::from_millis(200),
        }
    }
}

impl RetryPolicy {
    pub fn delay(&self, attempt: usize) -> Option<Duration> {
        match self {
            Self::Never => None,
            Self::Fixed { max, delay } if attempt < *max => Some(*delay),
            Self::Fixed { .. } => None,
            Self::Exponential { max, base, cap } if attempt < *max => {
                Some(base.saturating_mul(1u32 << attempt.min(10)).min(*cap))
            }
            Self::Exponential { .. } => None,
        }
    }
}

/// Application-level heartbeat settings.
///
/// Mirrors Effect RPC's `makePinger`: a ping is sent every `interval`; any
/// received frame refreshes liveness. If no frame arrives within `timeout`
/// after a ping was sent, the connection is declared dead and the driver
/// reconnects (in-flight calls fail).
#[derive(Debug, Clone)]
pub struct Heartbeat {
    pub interval: Duration,
    pub timeout: Duration,
    /// Send a `WsRequest::ping` frame each tick. Disable for no heartbeats.
    pub enabled: bool,
}

impl Default for Heartbeat {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(5),
            timeout: Duration::from_secs(5),
            enabled: false,
        }
    }
}

/// A connected fnrpc WebSocket client.
pub struct WsClient {
    url: String,
    policy: RetryPolicy,
    tx: mpsc::UnboundedSender<Outgoing>,
    next_id: Arc<std::sync::atomic::AtomicU64>,
    negotiated: Option<Negotiated>,
    heartbeat: Heartbeat,
}

/// Protocol parameters agreed with the server during the hello exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Negotiated {
    pub codec: String,
    pub max_frame: u32,
    pub window: u32,
    pub session: u64,
}

struct Outgoing {
    frame: WsRequest,
    reply: Option<oneshot::Sender<Result<WsResponse, String>>>,
}

impl WsClient {
    /// Connect to a `wss://` URL using the platform root certificates.
    /// Requires the `tls` feature.
    #[cfg(feature = "tls")]
    pub async fn connect_wss(url: impl Into<String>) -> Result<Self, String> {
        let url = url.into();
        let (socket, _) = connect_async(&url).await.map_err(|e| e.to_string())?;
        let (tx, rx) = mpsc::unbounded_channel::<Outgoing>();
        tokio::spawn(driver(
            url.clone(),
            RetryPolicy::default(),
            Heartbeat::default(),
            socket,
            rx,
        ));
        Ok(Self {
            url,
            policy: RetryPolicy::default(),
            tx,
            next_id: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            negotiated: None,
            heartbeat: Heartbeat::default(),
        })
    }

    /// Connect to `url` and start the driver task.
    pub async fn connect(url: impl Into<String>) -> Result<Self, String> {
        Self::connect_with(url, RetryPolicy::default()).await
    }

    /// Connect with a custom retry policy.
    pub async fn connect_with(url: impl Into<String>, policy: RetryPolicy) -> Result<Self, String> {
        let url = url.into();
        let (socket, _) = connect_async(&url).await.map_err(|e| e.to_string())?;
        let (tx, rx) = mpsc::unbounded_channel::<Outgoing>();
        tokio::spawn(driver(
            url.clone(),
            policy.clone(),
            Heartbeat::default(),
            socket,
            rx,
        ));
        Ok(Self {
            url,
            policy,
            tx,
            next_id: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            negotiated: None,
            heartbeat: Heartbeat::default(),
        })
    }

    /// Connect with full control over retry and heartbeat settings.
    pub async fn connect_with_all(
        url: impl Into<String>,
        policy: RetryPolicy,
        heartbeat: Heartbeat,
    ) -> Result<Self, String> {
        let url = url.into();
        let (socket, _) = connect_async(&url).await.map_err(|e| e.to_string())?;
        let (tx, rx) = mpsc::unbounded_channel::<Outgoing>();
        tokio::spawn(driver(
            url.clone(),
            policy.clone(),
            heartbeat.clone(),
            socket,
            rx,
        ));
        Ok(Self {
            url,
            policy,
            tx,
            next_id: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            negotiated: None,
            heartbeat,
        })
    }

    /// Heartbeat settings in use.
    pub fn heartbeat(&self) -> &Heartbeat {
        &self.heartbeat
    }

    fn id(&self) -> u64 {
        self.next_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    /// Call a procedure and await its single response.
    pub async fn call(&self, path: impl Into<String>, input: &str) -> Result<WsResponse, String> {
        self.call_frame(WsRequest {
            id: self.id(),
            path: path.into(),
            input: WsPayload::new(input.as_bytes().to_vec()),
            ..Default::default()
        })
        .await
    }

    async fn call_frame(&self, frame: WsRequest) -> Result<WsResponse, String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Outgoing {
                frame,
                reply: Some(reply_tx),
            })
            .map_err(|_| "ws client driver stopped".to_string())?;
        reply_rx.await.map_err(|_| "ws call dropped".to_string())?
    }

    /// Send a heartbeat ping and await the pong.
    pub async fn ping(&self, nonce: u64) -> Result<(), String> {
        let resp = self.call_frame(WsRequest::ping(nonce)).await?;
        match resp.kind {
            WsResponseKind::Pong { nonce: n } if n == nonce => Ok(()),
            _ => Err("unexpected pong".into()),
        }
    }

    /// Open a bidirectional call. Items can be pushed with
    /// [`WsCall::send`](WsCall::send); the server streams responses back.
    pub async fn bidi(&self, path: impl Into<String>) -> Result<WsCall, String> {
        let id = self.id();
        Ok(WsCall {
            id,
            path: path.into(),
            tx: self.tx.clone(),
        })
    }

    /// Negotiate protocol parameters with the server. Cached after the first call.
    pub async fn negotiate(&mut self, offer: impl Into<String>) -> Result<Negotiated, String> {
        if let Some(n) = &self.negotiated {
            return Ok(n.clone());
        }
        let resp = self.call_frame(WsRequest::hello(offer)).await?;
        match resp.kind {
            WsResponseKind::Hello {
                codec,
                max_frame,
                window,
                session,
            } => {
                let n = Negotiated {
                    codec,
                    max_frame,
                    window,
                    session,
                };
                self.negotiated = Some(n.clone());
                Ok(n)
            }
            _ => Err("server did not answer hello".into()),
        }
    }

    /// Half-close the connection: no new calls will be opened, but existing
    /// calls continue.
    pub fn eof(&self) -> Result<(), String> {
        self.tx
            .send(Outgoing {
                frame: WsRequest::eof(0),
                reply: None,
            })
            .map_err(|_| "ws client driver stopped".to_string())
    }

    /// Ask the server to replay chunks of `calls` after the given cursors.
    pub fn resume(&self, calls: Vec<(u64, u64)>) -> Result<(), String> {
        let Some(n) = &self.negotiated else {
            return Err("hello not negotiated".into());
        };
        self.tx
            .send(Outgoing {
                frame: WsRequest::resume(n.session, calls),
                reply: None,
            })
            .map_err(|_| "ws client driver stopped".to_string())
    }

    /// The negotiated protocol parameters, if hello was performed.
    pub fn negotiated(&self) -> Option<&Negotiated> {
        self.negotiated.as_ref()
    }

    /// The retry policy in use.
    pub fn policy(&self) -> &RetryPolicy {
        &self.policy
    }
    /// The server URL.
    pub fn url(&self) -> &str {
        &self.url
    }
}

fn fail_one(
    waiting: &mut HashMap<u64, oneshot::Sender<Result<WsResponse, String>>>,
    id: u64,
    err: String,
) {
    if let Some(reply) = waiting.remove(&id) {
        let _ = reply.send(Err(err));
    }
}

/// Drive one socket: send outgoing frames, route responses to waiting calls.
async fn driver(
    url: String,
    policy: RetryPolicy,
    heartbeat: Heartbeat,
    mut socket: Socket,
    mut rx: mpsc::UnboundedReceiver<Outgoing>,
) {
    let mut waiting: HashMap<u64, oneshot::Sender<Result<WsResponse, String>>> = HashMap::new();
    let mut attempt = 0usize;

    // Effect-RPC-style heartbeat: any decoded frame refreshes liveness; a
    // ping is sent each tick and a missing frame within `timeout` kills the
    // socket (which triggers reconnect via the policy below).
    let mut last_seen = tokio::time::Instant::now();
    let mut awaiting_pong = false;
    let mut ticker = tokio::time::interval(heartbeat.interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            outgoing = rx.recv() => {
                let Some(outgoing) = outgoing else { break; };
                if let Some(reply) = outgoing.reply {
                    waiting.insert(outgoing.frame.id, reply);
                }
                let bytes = match serde_json::to_vec(&outgoing.frame) {
                    Ok(b) => b,
                    Err(e) => { fail_one(&mut waiting, outgoing.frame.id, e.to_string()); continue; }
                };
                if socket.send(Message::Binary(bytes.into())).await.is_err() { break; }
            }
            _ = ticker.tick(), if heartbeat.enabled => {
                // A late tick must send a ping before declaring the socket silent.
                if awaiting_pong && last_seen.elapsed() > heartbeat.timeout {
                    break;
                }
                awaiting_pong = true;
                let bytes = match serde_json::to_vec(&WsRequest::ping(0)) {
                    Ok(b) => b,
                    Err(_) => continue,
                };
                if socket.send(Message::Binary(bytes.into())).await.is_err() { break; }
            }
            msg = socket.next() => {
                let Some(msg) = msg else { break; };
                let bytes = match msg {
                    Ok(Message::Binary(b)) => b.to_vec(),
                    Ok(Message::Text(t)) => t.as_bytes().to_vec(),
                    Ok(_) => continue,
                    Err(_) => break,
                };
                // Any decoded frame counts as liveness (not just pong).
                last_seen = tokio::time::Instant::now();
                awaiting_pong = false;
                if let Ok(resp) = WsResponse::from_bytes(&bytes) {
                    if let Some(reply) = waiting.remove(&resp.id) {
                        let _ = reply.send(Ok(resp));
                    }
                }
            }
        }
    }

    // Socket dropped: fail all in-flight calls, then try to reconnect.
    for (_, reply) in waiting.drain() {
        let _ = reply.send(Err("socket closed".into()));
    }

    while let Some(delay) = policy.delay(attempt) {
        attempt += 1;
        tokio::time::sleep(delay).await;
        if let Ok((new_socket, _)) = connect_async(&url).await {
            attempt = 0;
            return Box::pin(driver(url, policy, heartbeat, new_socket, rx)).await;
        }
    }
}

/// An open bidirectional call. Dropping it does not close the call; send an
/// explicit interrupt via the client if needed.
pub struct WsCall {
    id: u64,
    path: String,
    tx: mpsc::UnboundedSender<Outgoing>,
}

impl WsCall {
    /// The call id.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Start the call on the server.
    pub fn start(&self) -> Result<(), String> {
        self.tx
            .send(Outgoing {
                frame: WsRequest {
                    id: self.id,
                    path: self.path.clone(),
                    ..Default::default()
                },
                reply: None,
            })
            .map_err(|_| "ws client driver stopped".to_string())
    }

    /// Half-close this call's input stream. The server still processes the
    /// items already sent and finishes the call normally.
    pub fn eof(&self) -> Result<(), String> {
        self.tx
            .send(Outgoing {
                frame: WsRequest::eof(self.id),
                reply: None,
            })
            .map_err(|_| "ws client driver stopped".to_string())
    }

    /// Push one item to the server.
    pub fn send(&self, data: impl Into<String>) -> Result<(), String> {
        self.tx
            .send(Outgoing {
                frame: WsRequest::item(self.id, data.into().into_bytes()),
                reply: None,
            })
            .map_err(|_| "ws client driver stopped".to_string())
    }
}
