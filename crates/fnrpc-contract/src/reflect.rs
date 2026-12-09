//! Compile-time reflection registry.
//!
//! The `#[rpc]` macro emits one `ContractReflection` per procedure when the
//! user crate enables the `fnrpc-contract` feature. fnrpc-contract then walks
//! `router.procedures()` and matches by key to build enriched contract data.

fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use fnrpc::handler::TsTypeInfo;
use specta::Types;

use crate::gen_ts_client::register_type;

/// A reflection entry emitted by `#[rpc]` for contract generation.
pub struct ContractReflection {
    /// Procedure key (matches `ProcedureMeta.key`).
    pub key: &'static str,
    /// Register the Input type only (for JSON Schema generation).
    pub register_input: fn(&mut Types),
    /// Register Input/Output/Error types into the shared registry.
    pub register: fn(&mut Types),
    /// Resolve TS type refs from the populated shared registry.
    pub refs: fn(&Types) -> (TsTypeInfo, TsTypeInfo, Option<String>),
}

inventory::collect!(ContractReflection);

/// Build the shared specta registry from all reflections.
pub fn collect_types() -> Types {
    let mut types = Types::default();
    register_type::<MirrorRpcErr>(&mut types);
    for r in inventory::iter::<ContractReflection> {
        (r.register)(&mut types);
    }
    types
}

/// Find the reflection for a procedure key.
pub fn find(key: &str) -> Option<&'static ContractReflection> {
    inventory::iter::<ContractReflection>.into_iter().find(|r| r.key == key)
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
#[derive(serde::Serialize, specta::Type)]
#[serde(rename = "RpcErr")]
struct MirrorRpcErr {
    name: &'static str,
    #[specta(type = String)]
    code: MirrorRpcStatusCode,
    message: String,
    #[specta(type = specta_typescript::Unknown)]
    data: serde_json::Value,
}

#[derive(serde::Serialize, specta::Type)]
enum MirrorRpcStatusCode {
    #[serde(rename = "BAD_REQUEST")]
    BadRequest,
    #[serde(rename = "UNAUTHORIZED")]
    Unauthorized,
    #[serde(rename = "FORBIDDEN")]
    Forbidden,
    #[serde(rename = "NOT_FOUND")]
    NotFound,
    #[serde(rename = "INTERNAL_SERVER_ERROR")]
    InternalServerError,
    #[serde(rename = "UNIMPLEMENTED")]
    Unimplemented,
    #[serde(rename = "CUSTOM")]
    Custom(String),
}

