use fnrpc_client::__fnrpc_client_call;
fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[derive(serde::Deserialize, serde::Serialize, specta::Type)]
struct Input { text: String }

#[fnrpc::rpc(description = "Echo")]
async fn echo(_input: Input) -> String { "ok".into() }

#[test]
fn reflection_registered() {
    let _ = __fnrpc_echo_struct;
    assert!(fnrpc_contract::reflect::find("echo").is_some());
}

#[test]
fn generate_ts_bindings() {
    let router = std::sync::Arc::new(
        fnrpc::router::RpcRouterBuilder::<()>::new()
            .route_fn(__fnrpc_echo_struct)
            .build(),
    );
    let ts = fnrpc_contract::generate_ts_client(&router);
    assert!(ts.contains("export type Procedures"), "{ts}");
    assert!(ts.contains("echo:"), "{ts}");
    assert!(ts.contains("input: Input"), "{ts}");
    assert!(ts.contains("error: RpcErr"), "{ts}");
    println!("GENERATED_TS:\n{}", ts);
}
