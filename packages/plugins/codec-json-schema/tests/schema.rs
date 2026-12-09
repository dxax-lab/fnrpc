use fnrpc_codec_json_schema::schema::schema_for;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Type, Serialize, Deserialize)]
struct Account {
    id: u64,
    score: i64,
    name: String,
}

#[test]
fn generates_json_schema_with_bigint_formats() {
    let schema = schema_for::<Account>();
    let json = serde_json::to_string_pretty(&schema).unwrap();
    println!("{json}");

    assert_eq!(schema["type"], "object");
    assert_eq!(schema["properties"]["id"]["type"], "string");
    assert_eq!(schema["properties"]["id"]["format"], "uint64");
    assert_eq!(schema["properties"]["id"]["pattern"], "^[0-9]+$");
    assert_eq!(schema["properties"]["score"]["format"], "int64");
    assert_eq!(schema["properties"]["score"]["pattern"], "^-?[0-9]+$");
    assert_eq!(schema["properties"]["name"]["type"], "string");
}
