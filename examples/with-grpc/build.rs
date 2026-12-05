//! Generate Rust protobuf message types from the .proto contract.
//!
//! fnrpc's RpcFn bound requires Serialize + DeserializeOwned + specta::Type,
//! so we add those derives to the generated messages via type_attribute.

fn main() {
    prost_build::Config::new()
        .type_attribute(
            ".helloworld",
            "#[derive(serde::Serialize, serde::Deserialize, specta::Type)]",
        )
        .compile_protos(&["proto/helloworld.proto"], &["proto/"])
        .unwrap();
    println!("cargo:rerun-if-changed=proto/helloworld.proto");
}
