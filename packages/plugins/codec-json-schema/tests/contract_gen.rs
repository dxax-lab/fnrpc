use fnrpc_codec_json_schema::JsonSchemaContractGenPlugin;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Type, Serialize, Deserialize)]
struct Account {
    id: u64,
    score: i64,
}

fnrpc::define_ctx!();

#[fnrpc::rpc_query("post", "get_account")]
async fn get_account(input: Account) -> Account {
    input
}

#[test]
fn generates_json_schema_contract() {
    let router = fnrpc::router::RpcRouterBuilder::<()>::new()
        .route_fn(__fnrpc_token_get_account)
        .contract_gen(JsonSchemaContractGenPlugin)
        .build();

    let out = router.generate_client("json-schema").unwrap();
    assert!(out.contains("__jsonSchemas"));
    assert!(out.contains("https://json-schema.org/draft/2020-12/schema"));
    assert!(out.contains("uint64"));
    assert!(out.contains("int64"));
    assert!(out.contains("get_account"));
}
