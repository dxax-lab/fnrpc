//! Contract generator plugin that emits JSON Schema definitions for TS clients.

use fnrpc_contract::{ContractGenInput, ContractGenPlugin};
use serde_json::{Map, Value, json};

use crate::schema::convert;

#[derive(Debug, Clone, Copy, Default)]
/// Generates a TypeScript module of JSON Schema definitions so a JSON-Schema
/// driven client can decode values (e.g. string -> BigInt via `format`).
pub struct JsonSchemaContractGenPlugin;

impl ContractGenPlugin for JsonSchemaContractGenPlugin {
    fn name(&self) -> &'static str {
        "json-schema"
    }

    fn output_path(&self) -> &'static str {
        "json-schema.ts"
    }

    fn generate(&self, input: &ContractGenInput<'_>) -> String {
        let mut defs = Map::new();
        for ndt in input.types.into_sorted_iter() {
            if let Some(ty) = &ndt.ty {
                defs.insert(ndt.name.to_string(), convert(ty, input.types));
            }
        }

        // Procedure input/output schema names come from the TS type refs.
        let mut procedures = Map::new();
        for p in input.procedures {
            procedures.insert(
                p.meta.key.to_string(),
                json!({ "input": p.input.ts_ref, "output": p.output.ts_ref }),
            );
        }

        let doc = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": "fnrpc JSON Schema contract",
            "definitions": Value::Object(defs),
            "procedures": Value::Object(procedures),
        });
        let pretty = serde_json::to_string_pretty(&doc).unwrap_or_default();
        format!(
            "// Auto-generated JSON Schema contract. DO NOT EDIT.\nexport const __jsonSchemas = {pretty} as const;\n"
        )
    }
}
