//! fnrpc-contract macros and plugin registrations.
use fnrpc_contract::ContractGenPlugin;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Type, Serialize, Deserialize)]
struct Account { id: u64 }

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[fnrpc::rpc("post", "get_account")]
async fn get_account(input: Account) -> Account { input }

#[test]
fn contract_plugin_generates_output() {
    let router = std::sync::Arc::new(
        fnrpc::router::RpcRouterBuilder::<()>::new()
            .route_fn(__fnrpc_get_account_struct)
            .build(),
    );
    let types = fnrpc_contract::reflect::collect_types();
    let procedures = fnrpc_contract::gen_ts_client::enrich(&router);
    let out = fnrpc_codec_json_schema::JsonSchemaContractGenPlugin
        .generate(&fnrpc_contract::ContractGenInput {
            procedures: &procedures,
            types: &types,
            protocol: "json",
        });
    assert!(out.contains("__jsonSchemas"));
}
