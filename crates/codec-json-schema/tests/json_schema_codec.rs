//! JSON Schema codec: BigInt survives round-trip over plain JSON (no envelope).
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
struct Input {
    id: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
struct Output {
    id: u64,
    list: Vec<u64>,
}

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc_codec_json_schema::JsonSchemaCodecPlugin);

#[fnrpc::rpc_query("post", "echo")]
async fn echo(input: Input) -> Output {
    Output {
        id: input.id,
        list: vec![input.id, input.id.wrapping_add(1)],
    }
}

#[tokio::test]
async fn bigint_roundtrips_over_plain_json() {
    let router = fnrpc::router::RpcRouterBuilder::<()>::new()
        .codec(fnrpc_codec_json_schema::JsonSchemaCodecPlugin)
        .route_fn(__fnrpc_echo_struct)
        .build();

    // Wire format is plain JSON: u64 is a string, no { json, meta } envelope.
    let input = br#"{"id":"18446744073709551615"}"#;
    let out = router.dispatch(&(), "echo", input, false).await.unwrap();

    let json: serde_json::Value = serde_json::from_slice(&out.data).unwrap();
    assert!(
        json.get("meta").is_none(),
        "no envelope on the wire: {json}"
    );
    assert_eq!(json["id"], serde_json::json!("18446744073709551615"));
    assert_eq!(json["list"][0], serde_json::json!("18446744073709551615"));
    assert_eq!(json["list"][1], serde_json::json!("0")); // u64 overflow wraps
}
