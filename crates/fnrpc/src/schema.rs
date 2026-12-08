//! JSON Schema generation from specta's strong type definitions.
//!
//! Feature-gated behind `mcp` so non-MCP users pay no dependency cost.
//! The generated schema is computed once at server build time, never on the
//! request hot path.

/// Generate a JSON Schema value for type `T`.
///
/// With `mcp` disabled this is a no-op returning `Value::Null` — zero cost
/// beyond the function pointer stored in `RpcRegistration`.
#[cfg(not(feature = "mcp"))]
pub fn schema_for<T: ?Sized>() -> serde_json::Value {
    serde_json::Value::Null
}

/// Generate a JSON Schema value for type `T` via `specta-jsonschema`.
#[cfg(feature = "mcp")]
pub fn schema_for<T: specta::Type>() -> serde_json::Value {
    let mut types = specta::Types::default();
    T::definition(&mut types);
    match specta_jsonschema::JsonSchema::default().export(&types, specta_serde::Format) {
        Ok(s) => serde_json::from_str(&s).unwrap_or(serde_json::Value::Null),
        Err(_) => serde_json::Value::Null,
    }
}
