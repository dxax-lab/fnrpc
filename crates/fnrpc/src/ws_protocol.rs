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

use base64::Engine as _;

use crate::error::RpcErr;

/// Codec-produced bytes carried in a WS envelope field.
///
/// Wire format stays compatible with plain JSON strings: if the bytes are
/// valid UTF-8 they are serialized as a JSON string (the historical format);
/// otherwise they are serialized as `{"b64":"..."}`. This keeps JSON codecs
/// byte-for-byte identical on the wire while making binary codecs (protobuf,
/// postcard, msgpack) lossless — no `from_utf8_lossy` corruption.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WsPayload(Vec<u8>);

impl WsPayload {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

impl From<Vec<u8>> for WsPayload {
    fn from(b: Vec<u8>) -> Self {
        Self(b)
    }
}
impl From<String> for WsPayload {
    fn from(s: String) -> Self {
        Self(s.into_bytes())
    }
}
impl From<&str> for WsPayload {
    fn from(s: &str) -> Self {
        Self(s.as_bytes().to_vec())
    }
}
impl PartialEq<str> for WsPayload {
    fn eq(&self, other: &str) -> bool {
        self.0 == other.as_bytes()
    }
}
impl PartialEq<&str> for WsPayload {
    fn eq(&self, other: &&str) -> bool {
        self.0 == other.as_bytes()
    }
}
impl PartialEq<String> for WsPayload {
    fn eq(&self, other: &String) -> bool {
        self.0 == other.as_bytes()
    }
}

impl serde::Serialize for WsPayload {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match std::str::from_utf8(&self.0) {
            Ok(s) => serializer.serialize_str(s),
            Err(_) => {
                use serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry(
                    "b64",
                    &base64::engine::general_purpose::STANDARD.encode(&self.0),
                )?;
                map.end()
            }
        }
    }
}

impl<'de> serde::Deserialize<'de> for WsPayload {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{MapAccess, Visitor};
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = WsPayload;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a string or a {b64: ...} object")
            }
            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<WsPayload, E> {
                Ok(WsPayload(s.as_bytes().to_vec()))
            }
            fn visit_string<E: serde::de::Error>(self, s: String) -> Result<WsPayload, E> {
                Ok(WsPayload(s.into_bytes()))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<WsPayload, A::Error> {
                let mut b64: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "b64" {
                        b64 = Some(map.next_value()?);
                    } else {
                        let _: serde::de::IgnoredAny = map.next_value()?;
                    }
                }
                let b64 = b64.ok_or_else(|| serde::de::Error::custom("missing b64"))?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&b64)
                    .map_err(serde::de::Error::custom)?;
                Ok(WsPayload(bytes))
            }
        }
        deserializer.deserialize_any(V)
    }
}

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
    pub input: WsPayload,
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
    pub item: Option<WsPayload>,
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
    pub fn item(id: u64, data: impl Into<Vec<u8>>) -> Self {
        Self {
            id,
            item: Some(WsPayload::new(data.into())),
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
    pub code: crate::error::RpcStatusCode,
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
    Ok { data: WsPayload },
    /// An application or protocol error.
    Err { error: WsError },
    /// One item from a streaming result (subscribe).
    /// `seq` is a 1-based position for resume.
    Chunk {
        data: WsPayload,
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
                data: WsPayload::new(data),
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
                data: WsPayload::new(data),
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
pub fn decode_input(input: &WsPayload) -> Vec<u8> {
    input.as_bytes().to_vec()
}

/// Free-form metadata attached to a connection, reserved for future use
/// (e.g. auth context injected by the transport).
pub type WsMeta = Value;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_payload_roundtrip() {
        // Bytes that are not valid UTF-8 must survive the JSON envelope.
        let raw = vec![0xff, 0xfe, 0x00, 0x80, 0x7f];
        let payload = WsPayload::new(raw.clone());
        let json = serde_json::to_string(&payload).unwrap();
        assert!(json.contains("b64"), "binary payload should use b64 object");
        let back: WsPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(back.as_bytes(), raw.as_slice());
    }

    #[test]
    fn utf8_payload_stays_plain_string() {
        let payload = WsPayload::from("hello");
        let json = serde_json::to_string(&payload).unwrap();
        assert_eq!(json, r#""hello""#);
        let back: WsPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(back, "hello");
    }

    #[test]
    fn binary_payload_via_request_and_response() {
        // Simulate a binary codec (e.g. protobuf) whose bytes are not UTF-8.
        let codec_bytes = vec![0x08, 0xff, 0xff, 0xff, 0xff, 0x0f, 0x12, 0x80];
        let req = WsRequest {
            id: 9,
            path: "binary.echo".into(),
            input: WsPayload::new(codec_bytes.clone()),
            ..Default::default()
        };
        let req_json = serde_json::to_string(&req).unwrap();
        let req_back = WsRequest::from_bytes(req_json.as_bytes()).unwrap();
        assert_eq!(decode_input(&req_back.input), codec_bytes);

        let resp = WsResponse::ok(9, codec_bytes.clone());
        let resp_json = serde_json::to_string(&resp).unwrap();
        let resp_back = WsResponse::from_bytes(resp_json.as_bytes()).unwrap();
        match resp_back.kind {
            WsResponseKind::Ok { data } => assert_eq!(data.as_bytes(), codec_bytes.as_slice()),
            _ => panic!(),
        }
    }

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
        assert_eq!(parsed.input.as_bytes(), r#""hello""#.as_bytes());
    }

    #[test]
    fn response_ok_roundtrip() {
        let res = WsResponse::ok(1, br#"{"json":"hi","meta":[]}"#.to_vec());
        let bytes = res.to_bytes().unwrap();
        let parsed = WsResponse::from_bytes(&bytes).unwrap();
        assert_eq!(parsed.id, 1);
        match parsed.kind {
            WsResponseKind::Ok { data } => {
                assert_eq!(data.as_bytes(), r#"{"json":"hi","meta":[]}"#.as_bytes());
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
