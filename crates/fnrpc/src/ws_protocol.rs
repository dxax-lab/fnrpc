//! Transport-agnostic WebSocket frame protocol for fnrpc.
//!
//! A single WS connection multiplexes many concurrent calls by request id.
//! The frame shapes mirror `andrewgazelka/rpc`'s `Ok` / `Err` / `StreamChunk`
//! / `StreamEnd` result enum and jsonrpsee's subscription ids:
//!
//! - client → server: `{"id": 7, "path": "users.get", "input": ...}`
//! - server → client: `{"id": 7, "ok": <wire bytes as JSON>}`
//! - server → client: `{"id": 7, "err": <RpcErr>}`
//! - server → client: `{"id": 7, "chunk": <wire bytes as JSON>}` (subscribe)
//! - server → client: `{"id": 7, "end": true}` (subscribe finished)
//!
//! The `input` / `ok` / `chunk` payloads are whatever the router's codec
//! produces — the WS layer never interprets them. It only adds framing.
//! This keeps serialization (JSON, protobuf, CBOR) independent of transport
//! (HTTP, SSE, WS), matching the plugin architecture.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::RpcErr;

/// A request frame sent by a WS client.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WsRequest {
    /// Opaque id chosen by the client; echoed in every response frame.
    pub id: u64,
    /// Procedure path (e.g. `"users.get"`).
    pub path: String,
    /// Codec-produced input bytes, transported as a JSON string.
    ///
    /// Encoding bytes as a string (rather than a JSON array of numbers)
    /// keeps the frame small and works with binary codecs transparently.
    pub input: String,
    /// If true, cancel a running subscription with this id instead of
    /// starting a new call. The server drops the stream and stops pushing
    /// chunks; no response frame is sent for the cancel itself.
    #[serde(default)]
    pub cancel: bool,
    /// Interrupt a call with a reason (supersedes `cancel`).
    #[serde(default)]
    pub interrupt: Option<String>,
    /// Acknowledge the previous chunk of call `id` (client backpressure).
    #[serde(default)]
    pub ack: Option<u64>,
    /// Application heartbeat; the server replies with a pong frame.
    #[serde(default)]
    pub ping: Option<u64>,
    /// Opt into ack-based backpressure for this subscription call.
    #[serde(default)]
    pub ack_mode: bool,
    /// Protocol negotiation: client offers subprotocol names (e.g.
    /// `fnrpc.json.v1`). The server replies with `WsResponse::Hello`.
    #[serde(default)]
    pub hello: Option<Vec<String>>,
    /// Bidirectional stream item: payload for an open call.
    #[serde(default)]
    pub item: Option<String>,
    /// Resume request: (session_id, [(call_id, cursor)]).
    #[serde(default)]
    pub resume: Option<(u64, Vec<(u64, u64)>)>,
    /// Half-close: the client will send no more items for this call.
    /// `id = 0` means the client will open no more calls on this connection.
    #[serde(default)]
    pub eof: bool,
}

impl WsRequest {
    /// Ack frame for a stream chunk of `id`.
    pub fn ack(id: u64) -> Self {
        Self {
            id,
            ack: Some(id),
            ..Self::default()
        }
    }
    /// Interrupt frame with a reason.
    pub fn interrupt(id: u64, reason: impl Into<String>) -> Self {
        Self {
            id,
            interrupt: Some(reason.into()),
            ..Self::default()
        }
    }
    /// Heartbeat ping; server replies with `WsResponse::pong(nonce)`.
    pub fn ping(nonce: u64) -> Self {
        Self {
            ping: Some(nonce),
            ..Self::default()
        }
    }

    /// Protocol negotiation frame.
    pub fn hello(offer: impl Into<String>) -> Self {
        Self {
            hello: Some(vec![offer.into()]),
            ..Self::default()
        }
    }
    /// Half-close a call's input stream (or the whole connection with id 0).
    pub fn eof(id: u64) -> Self {
        Self {
            id,
            eof: true,
            ..Self::default()
        }
    }

    /// Resume calls from a previous session at their cursors.
    pub fn resume(session: u64, calls: Vec<(u64, u64)>) -> Self {
        Self {
            resume: Some((session, calls)),
            ..Self::default()
        }
    }

    /// Send a bidirectional stream item to an open call.
    pub fn item(id: u64, data: impl Into<String>) -> Self {
        Self {
            id,
            item: Some(data.into()),
            ..Self::default()
        }
    }

    /// Whether this is a control frame.
    pub fn is_control(&self) -> bool {
        self.cancel
            || self.interrupt.is_some()
            || self.ack.is_some()
            || self.ping.is_some()
            || self.hello.is_some()
            || self.item.is_some()
    }
}

/// A serde-friendly mirror of [`RpcErr`] for the wire.
///
/// `RpcErr` itself is serialize-only (the server never needs to parse it),
/// so WS needs its own deserializable error shape.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WsError {
    pub name: String,
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub data: Value,
}

impl From<&RpcErr> for WsError {
    fn from(err: &RpcErr) -> Self {
        Self {
            name: err.name.to_string(),
            code: err.code.clone(),
            message: err.message.clone(),
            data: err.data.clone(),
        }
    }
}

/// A response frame sent by the WS server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WsResponse {
    /// The request id this frame belongs to.
    pub id: u64,
    /// What happened, and the payload if any.
    #[serde(flatten)]
    pub kind: WsResponseKind,
}

/// Variants of a WS response frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WsResponseKind {
    /// A single-value result (query / mutate).
    Ok { data: String },
    /// An application or protocol error.
    Err { error: WsError },
    /// One item from a streaming result (subscribe).
    /// `seq` is a 1-based position for resume.
    Chunk {
        data: String,
        #[serde(default)]
        seq: u64,
    },
    /// The stream ended normally.
    End,
    /// Heartbeat answer.
    Pong { nonce: u64 },
    /// Server's protocol negotiation answer.
    Hello {
        codec: String,
        max_frame: u32,
        window: u32,
        session: u64,
    },
}

impl WsResponse {
    /// Build a single-value response.
    pub fn ok(id: u64, data: Vec<u8>) -> Self {
        Self {
            id,
            kind: WsResponseKind::Ok {
                data: String::from_utf8_lossy(&data).into_owned(),
            },
        }
    }

    /// Build an error response.
    pub fn err(id: u64, error: RpcErr) -> Self {
        Self {
            id,
            kind: WsResponseKind::Err {
                error: WsError::from(&error),
            },
        }
    }

    /// Build a stream chunk.
    pub fn chunk(id: u64, data: Vec<u8>) -> Self {
        Self::chunk_seq(id, data, 0)
    }

    /// Build a stream chunk with an explicit resume sequence number.
    pub fn chunk_seq(id: u64, data: Vec<u8>, seq: u64) -> Self {
        Self {
            id,
            kind: WsResponseKind::Chunk {
                data: String::from_utf8_lossy(&data).into_owned(),
                seq,
            },
        }
    }

    /// Build a heartbeat pong.
    pub fn pong(nonce: u64) -> Self {
        Self {
            id: 0,
            kind: WsResponseKind::Pong { nonce },
        }
    }

    /// Build the negotiation answer.
    pub fn hello(codec: impl Into<String>, max_frame: u32, window: u32, session: u64) -> Self {
        Self {
            id: 0,
            kind: WsResponseKind::Hello {
                codec: codec.into(),
                max_frame,
                window,
                session,
            },
        }
    }

    /// Build a stream-end marker.
    pub fn end(id: u64) -> Self {
        Self {
            id,
            kind: WsResponseKind::End,
        }
    }

    /// Serialize this frame to JSON bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>, RpcErr> {
        serde_json::to_vec(self).map_err(|e| RpcErr::internal(format!("ws encode: {e}")))
    }

    /// Parse a frame from JSON bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, RpcErr> {
        serde_json::from_slice(bytes).map_err(|e| RpcErr::bad_request(format!("ws decode: {e}")))
    }
}

impl WsRequest {
    /// Parse a request frame from JSON bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, RpcErr> {
        serde_json::from_slice(bytes).map_err(|e| RpcErr::bad_request(format!("ws decode: {e}")))
    }
}

/// Decode a transport-level input string into raw bytes.
///
/// The WS wire uses a JSON string for binary payloads. This reverses the
/// `String::from_utf8_lossy` used when building responses; for UTF-8 codecs
/// (JSON, protobuf-text) this is a no-op, and binary codecs are expected to
/// use a base64-like encoding of their own inside `data`.
pub fn decode_input(input: &str) -> Vec<u8> {
    input.as_bytes().to_vec()
}

/// Free-form metadata attached to a connection, reserved for future use
/// (e.g. auth context injected by the transport).
pub type WsMeta = Value;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip() {
        let req = WsRequest {
            id: 42,
            path: "echo".into(),
            input: r#""hello""#.into(),
            cancel: false,
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&req).unwrap();
        let parsed = WsRequest::from_bytes(&bytes).unwrap();
        assert_eq!(parsed.id, 42);
        assert_eq!(parsed.path, "echo");
        assert_eq!(parsed.input, r#""hello""#);
    }

    #[test]
    fn response_ok_roundtrip() {
        let res = WsResponse::ok(1, br#"{"json":"hi","meta":[]}"#.to_vec());
        let bytes = res.to_bytes().unwrap();
        let parsed = WsResponse::from_bytes(&bytes).unwrap();
        assert_eq!(parsed.id, 1);
        match parsed.kind {
            WsResponseKind::Ok { data } => {
                assert_eq!(data, r#"{"json":"hi","meta":[]}"#);
            }
            _ => panic!("expected ok"),
        }
    }

    #[test]
    fn response_variants_are_distinguishable() {
        let err = WsResponse::err(2, RpcErr::internal("oops"));
        let parsed = WsResponse::from_bytes(&err.to_bytes().unwrap()).unwrap();
        assert!(matches!(parsed.kind, WsResponseKind::Err { .. }));

        let chunk = WsResponse::chunk(3, b"part".to_vec());
        let parsed = WsResponse::from_bytes(&chunk.to_bytes().unwrap()).unwrap();
        assert!(matches!(parsed.kind, WsResponseKind::Chunk { .. }));

        let end = WsResponse::end(3);
        let parsed = WsResponse::from_bytes(&end.to_bytes().unwrap()).unwrap();
        assert!(matches!(parsed.kind, WsResponseKind::End));
    }
}
