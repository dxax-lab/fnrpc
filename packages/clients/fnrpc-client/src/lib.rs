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

fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
pub mod http;


use std::future::Future;

use fnrpc::handler::RpcFn;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Byte-oriented transport used by same-name client calls.
///
/// A custom transport (Tauri IPC, WebSocket, in-process mock, …) can be
/// installed with [`set_raw_transport`] before any generated function is
/// called. The default is [`http::HttpTransport`].
pub trait RawTransport: Send + Sync {
    /// Send the input as the request body (the default for mutations).
    fn call_with_body(
        &self,
        key: &str,
        body: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send + '_>>;

    /// Send the input via the query string (for GET-style queries).
    /// Transports without a query concept may implement this identically to
    /// `call_with_body` — the input is still the same bytes.
    fn call_with_query(
        &self,
        key: &str,
        body: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send + '_>>;
}

static RAW_TRANSPORT: std::sync::OnceLock<Box<dyn RawTransport>> = std::sync::OnceLock::new();

/// Install the transport used by the macro-generated same-name client calls.
/// Must be called before the first call; returns `Err` if already set.
pub fn set_raw_transport<T: RawTransport + 'static>(
    transport: T,
) -> Result<(), Box<dyn RawTransport>> {
    RAW_TRANSPORT.set(Box::new(transport))
}

fn raw_transport() -> &'static dyn RawTransport {
    RAW_TRANSPORT
        .get_or_init(|| Box::new(http::HttpTransport::default()))
        .as_ref()
}

/// Client entry for body-style procedures. The `#[rpc]` macro selects this at
/// expansion time from the procedure's declaration — no runtime method check.
/// The key is the procedure's declaration-time constant; the output type comes
/// from the generated wrapper's return type. No `RpcFn`/Ctx knowledge needed.
pub async fn __fnrpc_client_call_body<T: DeserializeOwned>(
    key: &str,
    input: impl Serialize,
) -> T {
    let bytes = serde_json::to_vec(&input).expect("fnrpc: serialize input");
    let raw = raw_transport()
        .call_with_body(key, bytes)
        .await
        .expect("fnrpc: transport error");
    serde_json::from_slice(&raw).expect("fnrpc: deserialize output")
}

/// Client entry for query-style procedures (GET semantics).
pub async fn __fnrpc_client_call_query<T: DeserializeOwned>(
    key: &str,
    input: impl Serialize,
) -> T {
    let bytes = serde_json::to_vec(&input).expect("fnrpc: serialize input");
    let raw = raw_transport()
        .call_with_query(key, bytes)
        .await
        .expect("fnrpc: transport error");
    serde_json::from_slice(&raw).expect("fnrpc: deserialize output")
}

/// Client entry for body-style procedures returning `Result<T, E>`.
///
/// The wire carries bare `T` on success and a serialized `RpcErr` envelope on
/// failure. This reconstructs the original `Result<T, E>` so callers get the
/// exact return type of the server-side function (dioxus-style same-name calls).
pub async fn __fnrpc_client_call_result_body<T, E>(
    key: &str,
    input: impl Serialize,
) -> Result<T, E>
where
    T: DeserializeOwned,
    E: DeserializeOwned,
{
    let bytes = serde_json::to_vec(&input).expect("fnrpc: serialize input");
    match raw_transport().call_with_body(key, bytes).await {
        Ok(raw) => serde_json::from_slice(&raw)
            .map_err(|e| panic!("fnrpc: deserialize output: {e}")),
        Err(wire) => {
            let env: serde_json::Value = serde_json::from_str(&wire)
                .unwrap_or_else(|_| serde_json::json!({ "data": wire }));
            let data = env.get("data").cloned().unwrap_or(serde_json::Value::Null);
            Err(serde_json::from_value::<E>(data)
                .unwrap_or_else(|e| panic!("fnrpc: deserialize error data: {e}")))
        }
    }
}

/// Query-style counterpart of `__fnrpc_client_call_result_body`.
pub async fn __fnrpc_client_call_result_query<T, E>(
    key: &str,
    input: impl Serialize,
) -> Result<T, E>
where
    T: DeserializeOwned,
    E: DeserializeOwned,
{
    let bytes = serde_json::to_vec(&input).expect("fnrpc: serialize input");
    match raw_transport().call_with_query(key, bytes).await {
        Ok(raw) => serde_json::from_slice(&raw)
            .map_err(|e| panic!("fnrpc: deserialize output: {e}")),
        Err(wire) => {
            let env: serde_json::Value = serde_json::from_str(&wire)
                .unwrap_or_else(|_| serde_json::json!({ "data": wire }));
            let data = env.get("data").cloned().unwrap_or(serde_json::Value::Null);
            Err(serde_json::from_value::<E>(data)
                .unwrap_or_else(|e| panic!("fnrpc: deserialize error data: {e}")))
        }
    }
}

impl RawTransport for http::HttpTransport {
    fn call_with_body(
        &self,
        key: &str,
        body: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send + '_>> {
        Box::pin(self.send(key.to_owned(), "POST".into(), body))
    }
    fn call_with_query(
        &self,
        key: &str,
        body: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send + '_>> {
        Box::pin(self.send(key.to_owned(), "GET".into(), body))
    }
}

/// A transport sends an encoded input to a procedure and returns encoded output.
///
/// The `RpcFn` token's `KEY` is passed so the transport can build the request path.
/// Input placement (query vs body) is chosen by the macro at expansion time.
pub trait Transport {
    fn call<H>(
        &self,
        key: &str,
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
    let out = T::call::<H>(&T::default(), H::KEY, bytes).await?;
    serde_json::from_slice(&out).map_err(|e| e.to_string())
}

/// Alternative: call with a runtime transport value (for comparison).
pub trait DynTransport: Send + Sync {
    fn call(
        &self,
        key: &str,
        input: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, String>> + Send;
}
