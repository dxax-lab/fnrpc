//! router! macro accepts codec/codegen/plugin registrations.
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Type, Serialize, Deserialize)]
struct Account {
    id: u64,
}

fnrpc::define_ctx!();

#[fnrpc::rpc_query("post", "get_account")]
async fn get_account(input: Account) -> Account {
    input
}

#[test]
fn router_macro_accepts_plugins() {
    let router = fnrpc::router!(
        (),
        contract_gen = fnrpc_codec_json_schema::JsonSchemaContractGenPlugin,
    );
    assert!(router.generate_client("json-schema").is_some());
}
