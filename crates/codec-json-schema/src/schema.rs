//! Convert specta `DataType` into JSON Schema (draft 2020-12).
//!
//! BigInt-style Rust integers become string schemas with `format` and
//! `pattern`, so a JSON-Schema-driven client knows how to decode them.

use serde_json::{Map, Value, json};
use specta::{
    Type, Types,
    datatype::{DataType, Fields, Primitive, Reference},
};

/// Convert a Rust type into a JSON Schema object.
pub fn schema_for<T: Type + 'static>() -> Value {
    let mut types = Types::default();
    let dt = T::definition(&mut types);
    convert(&dt, &types)
}

/// Convert a `DataType` into a JSON Schema value.
pub fn convert(dt: &DataType, types: &Types) -> Value {
    match dt {
        DataType::Primitive(p) => primitive(p),
        DataType::List(l) => {
            let mut obj = Map::new();
            obj.insert("type".into(), json!("array"));
            obj.insert("items".into(), convert(&l.ty, types));
            Value::Object(obj)
        }
        DataType::Map(m) => {
            let mut obj = Map::new();
            obj.insert("type".into(), json!("object"));
            obj.insert("additionalProperties".into(), convert(m.value_ty(), types));
            Value::Object(obj)
        }
        DataType::Struct(s) => match &s.fields {
            Fields::Named(named) => {
                let mut props = Map::new();
                let mut required = Vec::new();
                for (name, field) in &named.fields {
                    if let Some(ty) = &field.ty {
                        props.insert(name.to_string(), convert(ty, types));
                        if !field.optional {
                            required.push(json!(name.to_string()));
                        }
                    }
                }
                let mut obj = Map::new();
                obj.insert("type".into(), json!("object"));
                obj.insert("properties".into(), Value::Object(props));
                obj.insert("required".into(), Value::Array(required));
                Value::Object(obj)
            }
            Fields::Unnamed(unnamed) if unnamed.fields.len() == 1 => {
                // Newtype: transparent, single field.
                unnamed.fields[0]
                    .ty
                    .as_ref()
                    .map(|t| convert(t, types))
                    .unwrap_or(json!({}))
            }
            Fields::Unnamed(unnamed) => {
                let items: Vec<Value> = unnamed
                    .fields
                    .iter()
                    .filter_map(|f| f.ty.as_ref().map(|t| convert(t, types)))
                    .collect();
                json!({ "type": "array", "items": items })
            }
            Fields::Unit => json!({ "type": "null" }),
        },
        DataType::Nullable(inner) => {
            json!({ "anyOf": [convert(inner, types), { "type": "null" }] })
        }
        DataType::Tuple(t) => {
            let items: Vec<Value> = t.elements.iter().map(|e| convert(e, types)).collect();
            json!({ "type": "array", "items": items, "minItems": items.len(), "maxItems": items.len() })
        }
        DataType::Reference(Reference::Named(named)) => {
            use specta::datatype::NamedReferenceType;
            match &named.inner {
                NamedReferenceType::Inline { dt, .. } => convert(dt, types),
                NamedReferenceType::Recursive(_) => json!({}),
                NamedReferenceType::Reference { .. } => {
                    if let Some(ndt) = types.get(named) {
                        if let Some(ty) = &ndt.ty {
                            return convert(ty, types);
                        }
                    }
                    json!({})
                }
            }
        }
        DataType::Reference(Reference::Opaque(_)) => json!({}),
        DataType::Enum(e) => {
            // Simple unit enums: enum of variant names. Data enums: anyOf.
            let variants: Vec<Value> = e
                .variants
                .iter()
                .map(|(name, v)| match &v.fields {
                    Fields::Unit => json!(name.to_string()),
                    _ => json!({ "type": "object" }),
                })
                .collect();
            json!({ "enum": variants })
        }
        DataType::Intersection(_) | DataType::Generic(_) => json!({}),
    }
}

fn primitive(p: &Primitive) -> Value {
    match p {
        Primitive::u64 | Primitive::usize | Primitive::u128 => {
            json!({ "type": "string", "format": "uint64", "pattern": "^[0-9]+$" })
        }
        Primitive::i64 | Primitive::isize | Primitive::i128 => {
            json!({ "type": "string", "format": "int64", "pattern": "^-?[0-9]+$" })
        }
        Primitive::u8 | Primitive::u16 | Primitive::u32 => {
            json!({ "type": "integer", "minimum": 0 })
        }
        Primitive::i8 | Primitive::i16 | Primitive::i32 => json!({ "type": "integer" }),
        Primitive::f32 | Primitive::f64 | Primitive::f16 | Primitive::f128 => {
            json!({ "type": "number" })
        }
        Primitive::bool => json!({ "type": "boolean" }),
        Primitive::char | Primitive::str => json!({ "type": "string" }),
    }
}
