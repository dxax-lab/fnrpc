//! Contract-side procedure metadata: runtime-neutral core metadata enriched
//! with TypeScript type references and a JSON Schema.

use fnrpc::router::ProcedureMeta;
pub use fnrpc::handler::TsTypeInfo;
use serde_json::Value;

/// A procedure enriched for contract generation.
#[derive(Debug, Clone)]
pub struct ContractProcedure {
    pub meta: ProcedureMeta,
    pub input: TsTypeInfo,
    pub output: TsTypeInfo,
    pub error_ts_ref: Option<String>,
    pub input_schema: Value,
}
