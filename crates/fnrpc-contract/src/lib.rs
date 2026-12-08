//! Contract generation for fnrpc: TypeScript bindings, JSON Schema, and
//! the `ContractGenPlugin` system.
//!
//! Kept out of `fnrpc` core so the runtime dependency tree stays free of
//! specta crates. This crate is opt-in — you only need it when generating
//! client contracts.

pub mod contract_gen;
pub mod gen_ts_client;
pub mod procedure;
pub mod reflect;
pub mod schema;

pub use contract_gen::{
    ContractGenInput, ContractGenPlugin, RustContractGenPlugin, TsContractGenPlugin,
};
pub use gen_ts_client::{generate_ts_client, write_ts_client};
pub use procedure::{ContractProcedure, TsTypeInfo};
pub use schema::{schema_for, schema_for_type};

/// Re-export so macro-generated code can reference specta without a direct dep.
pub use specta;
/// Resolve a TS type ref for an already-registered DataType.
pub fn resolve_registered_ref(dt: &specta::datatype::DataType, types: &specta::Types) -> String {
    gen_ts_client::resolve_ts_ref(dt, types)
}


/// Declare an additional type to include in the generated contract.
#[macro_export]
macro_rules! register_orphan_type {
    ($t:ty) => {
        inventory::submit! {
            $crate::reflect::ContractReflection {
                key: concat!("__orphan_", stringify!($t)),
                register_input: |types: &mut $crate::specta::Types| {
                    <$t as $crate::specta::Type>::definition(types);
                },
                register: |types: &mut $crate::specta::Types| {
                    <$t as $crate::specta::Type>::definition(types);
                },
                refs: |_types: &$crate::specta::Types| {
                    (
                        $crate::TsTypeInfo { ts_ref: String::new() },
                        $crate::TsTypeInfo { ts_ref: String::new() },
                        None,
                    )
                },
            }
        }
    };
}
