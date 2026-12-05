//! Rust client for fnrpc.
//!
//! Two ways to call procedures from Rust:
//!
//! 1. **Same-name functions** — a `#[rpc_query]` declaration imports directly
//!    on the client when the `fnrpc-client` feature is enabled (see the
//!    `fnrpc-macros` docs). The macro's client branch calls
//!    [`__fnrpc_client_call`], which uses [`http::HttpTransport`].
//! 2. **Typed `call::<H, T>()`** — call by handler token type with an explicit
//!    [`Transport`], no bindings generated.
//!
//! [`unpack_meta`] reverses the envelope codec's `{ json, meta }` wire format.

pub mod http;

use std::future::Future;

use fnrpc::handler::RpcFn;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Entry point for the macro-generated `fnrpc-client` branch of a
/// `#[rpc_query]` function. Uses [`http::HttpTransport`] by default;
/// replace this function via a client-side shim for a custom transport.
pub async fn __fnrpc_client_call<T: DeserializeOwned>(key: &str, input: impl Serialize) -> T {
    let bytes = serde_json::to_vec(&input).expect("fnrpc: serialize input");
    let transport = http::HttpTransport::default();
    let raw = <http::HttpTransport as RawTransport>::call_raw(&transport, key, bytes).await;
    serde_json::from_slice(&raw).expect("fnrpc: deserialize output")
}

/// Byte-oriented transport used by same-name client calls.
pub trait RawTransport {
    fn call_raw(&self, key: &str, input: Vec<u8>) -> impl Future<Output = Vec<u8>> + Send;
}

impl RawTransport for http::HttpTransport {
    async fn call_raw(&self, key: &str, input: Vec<u8>) -> Vec<u8> {
        self.send(key, "GET", input).await.unwrap_or_default()
    }
}

/// BIGINT type ID — must match `BIGINT` constant in the TS serializer.
const BIGINT_TYPE_ID: u64 = 0;

/// If `input` is a `{ json, meta }` envelope from the client-side serializer,
/// unwrap it by applying all meta transformations and return the plain `json`.
///
/// If `input` is a plain value (no envelope), return it unchanged.
///
/// Takes ownership of `input` to avoid an unconditional clone on the common path.
pub fn unpack_meta(input: Value) -> Value {
    let Value::Object(obj) = input else {
        // Plain value (not an envelope) — no clone needed since we own it
        return input;
    };

    let json = match obj.get("json") {
        Some(json) => json,
        None => {
            // Object without "json" field — return as-is
            return Value::Object(obj);
        }
    };

    let meta = match obj.get("meta") {
        Some(Value::Array(meta)) => meta,
        _ => {
            // Has "json" but no valid "meta" — return the json value
            return json.clone();
        }
    };

    let mut result = json.clone();

    for item in meta {
        let parts = match item {
            Value::Array(parts) if !parts.is_empty() => parts,
            _ => continue,
        };

        let type_id = match parts[0].as_u64() {
            Some(id) => id,
            None => continue,
        };

        if parts.len() < 2 {
            // Root-level fix (no path segments, e.g. top-level BigInt)
            apply_root_fix(&mut result, type_id);
        } else {
            let segments: Vec<&Value> = parts[1..].iter().collect();
            apply_meta_fix(&mut result, &segments, type_id);
        }
    }

    result
}

fn apply_root_fix(root: &mut Value, type_id: u64) {
    match type_id {
        BIGINT_TYPE_ID => {
            let s = match root.as_str() {
                Some(s) => s,
                None => return,
            };
            if let Ok(n) = s.parse::<u64>() {
                *root = Value::Number(n.into());
            } else if let Ok(n) = s.parse::<i64>() {
                *root = Value::Number(n.into());
            } else if let Ok(n) = s.parse::<f64>() {
                if let Some(num) = serde_json::Number::from_f64(n) {
                    *root = Value::Number(num);
                }
            }
        }
        _ => {}
    }
}

fn apply_meta_fix(root: &mut Value, segments: &[&Value], type_id: u64) {
    let mut current = root;

    // traverse to parent of the target value
    for i in 0..segments.len().saturating_sub(1) {
        let seg = segments[i];
        current = match (current, seg) {
            (Value::Object(map), Value::String(key)) => match map.get_mut(key.as_str()) {
                Some(v) => v,
                None => return,
            },
            (Value::Array(arr), Value::Number(idx)) => {
                let i = idx.as_u64().unwrap_or(u64::MAX) as usize;
                match arr.get_mut(i) {
                    Some(v) => v,
                    None => return,
                }
            }
            _ => return,
        };
    }

    let last_seg = match segments.last() {
        Some(s) => s,
        None => return,
    };

    let target = match (current, last_seg) {
        (Value::Object(map), Value::String(key)) => map.get_mut(key.as_str()),
        (Value::Array(arr), Value::Number(idx)) => {
            let i = idx.as_u64().unwrap_or(u64::MAX) as usize;
            arr.get_mut(i)
        }
        _ => None,
    };

    let target = match target {
        Some(t) => t,
        None => return,
    };

    match type_id {
        BIGINT_TYPE_ID => {
            // Convert BIGINT string back to JSON number preserving integer nature.
            let s = match target.as_str() {
                Some(s) => s,
                None => return,
            };
            if let Ok(n) = s.parse::<u64>() {
                *target = Value::Number(n.into());
            } else if let Ok(n) = s.parse::<i64>() {
                *target = Value::Number(n.into());
            } else if let Ok(n) = s.parse::<f64>() {
                if let Some(num) = serde_json::Number::from_f64(n) {
                    *target = Value::Number(num);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_plain_passthrough() {
        let input = json!({ "name": "hello" });
        let expected = input.clone();
        assert_eq!(unpack_meta(input), expected);
    }

    #[test]
    fn test_null_input() {
        assert_eq!(unpack_meta(Value::Null), Value::Null);
    }

    #[test]
    fn test_number_input() {
        let input = json!(42);
        let expected = input.clone();
        assert_eq!(unpack_meta(input), expected);
    }

    #[test]
    fn test_unpack_bigint() {
        // Simulate: serialize({ value: BigInt(500) }) → { json: { value: "500" }, meta: [[0, "value"]] }
        let input = json!({
            "json": { "value": "500" },
            "meta": [[0, "value"]]
        });
        let result = unpack_meta(input);
        assert_eq!(result, json!({ "value": 500 }));
    }

    #[test]
    fn test_unpack_bigint_nested() {
        let input = json!({
            "json": { "a": { "b": "42" } },
            "meta": [[0, "a", "b"]]
        });
        let result = unpack_meta(input);
        assert_eq!(result, json!({ "a": { "b": 42 } }));
    }

    #[test]
    fn test_unpack_bigint_root() {
        // Simulate: serialize(BigInt(500)) → { json: "500", meta: [[0]] }
        let input = json!({
            "json": "500",
            "meta": [[0]]
        });
        let result = unpack_meta(input);
        assert_eq!(result, json!(500));
    }

    #[test]
    fn test_no_envelope() {
        let input = json!({ "value": "500" });
        let expected = input.clone();
        assert_eq!(unpack_meta(input), expected);
    }

    #[test]
    fn test_no_meta() {
        let input = json!({ "json": { "value": "500" } });
        // No meta → return json as-is
        let result = unpack_meta(input);
        assert_eq!(result, json!({ "value": "500" }));
    }
}

/// A transport sends an encoded input to a procedure and returns encoded output.
///
/// The `RpcFn` token's `KEY` and `METHOD` are passed so the transport can build
/// the request (URL path, GET query vs POST body, etc.).
pub trait Transport {
    fn call<H>(
        &self,
        key: &str,
        method: &str,
        input: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, String>> + Send
    where
        H: RpcFn<()>;
}

/// Call a procedure by its handler token type.
///
/// `H` is the struct generated by `#[rpc_query]` (same name as the function).
/// Input and output are inferred from `H::Input` / `H::Output` — no bindings.
pub async fn call<H, T>(input: H::Input) -> Result<H::Output, String>
where
    H: RpcFn<()>,
    H::Input: Serialize,
    H::Output: DeserializeOwned,
    T: Transport + Default,
{
    let bytes = serde_json::to_vec(&input).map_err(|e| e.to_string())?;
    let out = T::call::<H>(&T::default(), H::KEY, H::METHOD, bytes).await?;
    serde_json::from_slice(&out).map_err(|e| e.to_string())
}

/// Alternative: call with a runtime transport value (for comparison).
pub trait DynTransport: Send + Sync {
    fn call(
        &self,
        key: &str,
        method: &str,
        input: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, String>> + Send;
}
