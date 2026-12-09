use fnrpc_codec_json_schema::JsonSchemaContractGenPlugin;
use fnrpc_contract::{ContractGenInput, ContractGenPlugin};
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Type, Serialize, Deserialize)]
struct Account {
    id: u64,
    score: i64,
}

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[fnrpc::rpc("post", "get_account")]
async fn get_account(input: Account) -> Account {
    input
}

#[test]
fn generates_json_schema_contract() {
    let router = std::sync::Arc::new(
        fnrpc::router::RpcRouterBuilder::<()>::new()
            .route_fn(__fnrpc_get_account_struct)
            .build(),
    );
    let types = fnrpc_contract::reflect::collect_types();
    let procedures = fnrpc_contract::gen_ts_client::enrich(&router);
    let out = JsonSchemaContractGenPlugin.generate(&ContractGenInput {
        procedures: &procedures,
        types: &types,
        protocol: "json",
    });
    assert!(out.contains("__jsonSchemas"));
    assert!(out.contains("https://json-schema.org/draft/2020-12/schema"));
    assert!(out.contains("uint64"));
    assert!(out.contains("int64"));
    assert!(out.contains("get_account"));
}
