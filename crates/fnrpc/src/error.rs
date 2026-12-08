//! Error type for fnrpc.
//!
//! [`RpcErr`] is the canonical error returned by all RPC handlers.
//! It serialises to JSON and is mirrored as [`RpcError`] on the TS side.

use std::fmt;

use serde::Serialize;
use serde_json::Value;
#[cfg(feature = "contract-gen")]
use specta::Type;

/// An RPC error returned by any handler (query, mutate, subscribe).
///
/// Maps to [`RpcError`](https://docs.rs/fnrpc-client/latest/fnrpc_client/class.RpcError.html)
/// in the TypeScript client.
///
/// # TS mirror
///
/// ```typescript
/// class RpcError extends Error {
///   name: "RpcErr";
///   code: string;
///   message: string;
///   data: unknown;
/// }
/// ```
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "contract-gen", derive(Type))]
pub struct RpcErr {
    pub name: &'static str,
    pub code: String,
    pub message: String,
    // `data` is a required `Value` (serialized as `null` when unset) rather than
    // `Option<Value>`: an `Option` field makes `PhasesFormat` split `RpcErr`
    // into `_Serialize`/`_Deserialize` variants, and the resulting union breaks
    // TanStack Query's nominal typing. `RpcErr` is never deserialized server-side,
    // so requiring the field costs nothing.
    #[cfg_attr(feature = "contract-gen", specta(type = specta_typescript::Unknown))]
    pub data: Value,
}

impl RpcErr {
    /// Create an error with any code and message.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            name: "RpcErr",
            code: code.into(),
            message: message.into(),
            data: Value::Null,
        }
    }

    /// Attach arbitrary JSON data to this error.
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = data;
        self
    }

    /// Shorthand for `RpcErr::new("INTERNAL_SERVER_ERROR", message)`.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new("INTERNAL_SERVER_ERROR", message)
    }

    /// Shorthand for `RpcErr::new("BAD_REQUEST", message)`.
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new("BAD_REQUEST", message)
    }

    /// Shorthand for `RpcErr::new("NOT_FOUND", message)`.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("NOT_FOUND", message)
    }
}

impl fmt::Display for RpcErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for RpcErr {}

impl From<String> for RpcErr {
    fn from(s: String) -> Self {
        Self::internal(s)
    }
}

impl From<&str> for RpcErr {
    fn from(s: &str) -> Self {
        Self::internal(s)
    }
}

/// A typed per-procedure error.
///
/// `#[rpc_query]` / `#[rpc_subscribe]` accept `Result<T, E>` where `E`
/// implements this trait, and convert the error into the canonical
/// [`RpcErr`] envelope: `code()` → `code`, `Display` → `message`,
/// `data()` → structured payload. This keeps one error channel across
/// HTTP, WS, and gRPC while preserving the error's type and structure.
///
/// Implement it with `#[derive(RpcError)]` (or by hand). The defaults are
/// enough when the type name is an acceptable code and serializing `self`
/// is an acceptable payload; override `code` with
/// `#[rpc_error(code = "MY_CODE")]` on the derive.
///
/// Blanket impls exist for `RpcErr`, `String`, and `&str`, so existing
/// handlers that return `Result<T, RpcErr>` keep working unchanged.
pub trait RpcError: fmt::Display + Serialize {
    /// Wire error code. Defaults to the Rust type name.
    fn code(&self) -> String {
        std::any::type_name::<Self>().to_string()
    }

    /// Structured error payload. Defaults to serializing the error itself.
    fn data(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Convert into the canonical [`RpcErr`] envelope.
    fn into_rpc_err(self) -> RpcErr
    where
        Self: Sized,
    {
        let code = self.code();
        let message = self.to_string();
        let data = self.data();
        RpcErr::new(code, message).with_data(data)
    }
}

impl RpcError for RpcErr {
    fn code(&self) -> String {
        self.code.clone()
    }
    fn data(&self) -> Value {
        self.data.clone()
    }
    fn into_rpc_err(self) -> RpcErr {
        self
    }
}

impl RpcError for String {
    fn code(&self) -> String {
        "INTERNAL_SERVER_ERROR".to_string()
    }
    fn data(&self) -> Value {
        Value::Null
    }
}

impl RpcError for &str {
    fn code(&self) -> String {
        "INTERNAL_SERVER_ERROR".to_string()
    }
    fn data(&self) -> Value {
        Value::Null
    }
}
