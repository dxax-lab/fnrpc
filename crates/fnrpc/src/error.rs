//! Error type for fnrpc.
//!
//! [`RpcErr`] is the canonical error returned by all RPC handlers.
//! It serialises to JSON and is mirrored as [`RpcError`] on the TS side.

use std::fmt;

use serde::Serialize;
use serde_json::Value;
#[cfg(feature = "contract-gen")]
use specta::Type;

/// Wire status code: framework-standard statuses are zero-allocation
/// variants; user-defined statuses use a static string (the common case for
/// `#[rpc_error(code = "...")]`) or an owned string for runtime-built codes.
///
/// Serializes as a plain string on the wire, so existing clients keep working.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RpcStatusCode {
    BadRequest,
    NotFound,
    Internal,
    Unimplemented,
    /// User-defined status: borrowed for `&'static str` (zero allocation),
    /// owned for runtime-built codes.
    Custom(std::borrow::Cow<'static, str>),
}

impl RpcStatusCode {
    /// Borrow the code as a string slice.
    pub fn as_str(&self) -> &str {
        match self {
            Self::BadRequest => "BAD_REQUEST",
            Self::NotFound => "NOT_FOUND",
            Self::Internal => "INTERNAL_SERVER_ERROR",
            Self::Unimplemented => "UNIMPLEMENTED",
            Self::Custom(cow) => cow.as_ref(),
        }
    }
}

impl std::fmt::Display for RpcStatusCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for RpcStatusCode {
    type Err = std::convert::Infallible;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "BAD_REQUEST" => Self::BadRequest,
            "NOT_FOUND" => Self::NotFound,
            "INTERNAL_SERVER_ERROR" => Self::Internal,
            "UNIMPLEMENTED" => Self::Unimplemented,
            _ => Self::Custom(std::borrow::Cow::Owned(s.to_string())),
        })
    }
}

impl From<&'static str> for RpcStatusCode {
    fn from(s: &'static str) -> Self {
        match s {
            "BAD_REQUEST" => Self::BadRequest,
            "NOT_FOUND" => Self::NotFound,
            "INTERNAL_SERVER_ERROR" => Self::Internal,
            "UNIMPLEMENTED" => Self::Unimplemented,
            _ => Self::Custom(std::borrow::Cow::Borrowed(s)),
        }
    }
}

impl From<String> for RpcStatusCode {
    fn from(s: String) -> Self {
        match s.as_str() {
            "BAD_REQUEST" => Self::BadRequest,
            "NOT_FOUND" => Self::NotFound,
            "INTERNAL_SERVER_ERROR" => Self::Internal,
            "UNIMPLEMENTED" => Self::Unimplemented,
            _ => Self::Custom(std::borrow::Cow::Owned(s)),
        }
    }
}

impl serde::Serialize for RpcStatusCode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for RpcStatusCode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = std::borrow::Cow::<'de, str>::deserialize(deserializer)?;
        Ok(s.parse().unwrap())
    }
}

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
    #[cfg_attr(feature = "contract-gen", specta(type = String))]
    pub code: RpcStatusCode,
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
    /// Build an envelope from any typed error with a single argument.
    ///
    /// `RpcErr::of(MyError::TitleRolledBack)` is equivalent to
    /// `MyError::TitleRolledBack.into_rpc_err()`.
    pub fn of<E: RpcError>(error: E) -> Self {
        error.into_rpc_err()
    }

    /// Create an error with any code and message.
    pub fn new(code: impl Into<RpcStatusCode>, message: impl Into<String>) -> Self {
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
    fn code(&self) -> RpcStatusCode {
        RpcStatusCode::Custom(std::borrow::Cow::Borrowed(std::any::type_name::<Self>()))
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
    fn code(&self) -> RpcStatusCode {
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
    fn code(&self) -> RpcStatusCode {
        RpcStatusCode::Internal
    }
    fn data(&self) -> Value {
        Value::Null
    }
}

impl RpcError for &str {
    fn code(&self) -> RpcStatusCode {
        RpcStatusCode::Internal
    }
    fn data(&self) -> Value {
        Value::Null
    }
}
