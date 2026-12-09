//! JSON Schema generation from specta's strong type definitions.

fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
/// Generate a JSON Schema value for type `T` via `specta-jsonschema`.
pub fn schema_for<T: specta::Type>() -> serde_json::Value {
    let mut types = specta::Types::default();
    T::definition(&mut types);
    match specta_jsonschema::JsonSchema::default().export(&types, specta_serde::Format) {
        Ok(s) => serde_json::from_str(&s).unwrap_or(serde_json::Value::Null),
        Err(_) => serde_json::Value::Null,
    }
}

/// Generate a JSON Schema for all types in a populated registry.
pub fn schema_all(types: &specta::Types) -> serde_json::Value {
    match specta_jsonschema::JsonSchema::default().export(types, specta_serde::Format) {
        Ok(s) => serde_json::from_str(&s).unwrap_or(serde_json::Value::Null),
        Err(_) => serde_json::Value::Null,
    }
}

/// Generate a JSON Schema for the type registered under a procedure key.
/// Uses the whole registry (includes definitions for all types).
pub fn schema_for_reflected(_types: &specta::Types, _key: &str) -> serde_json::Value {
    // The reflection entries register all reachable types; exporting the full
    // registry yields the complete schema document with $defs.
    schema_all(_types)
}

/// Generate a JSON Schema for the procedure registered under `key`.
/// Returns the full schema document (with `$defs`) produced from the
/// reflection entries emitted by `#[rpc]`.
pub fn schema_for_type(key: &str) -> serde_json::Value {
    let refl = match crate::reflect::find(key) {
        Some(r) => r,
        None => return serde_json::Value::Null,
    };
    let mut types = specta::Types::default();
    (refl.register_input)(&mut types);
    match specta_jsonschema::JsonSchema::default().export(&types, specta_serde::Format) {
        Ok(s) => serde_json::from_str(&s).unwrap_or(serde_json::Value::Null),
        Err(_) => serde_json::Value::Null,
    }
}
