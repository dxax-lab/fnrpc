//! Same-name server functions, Dioxus-style:
//! - Default build = client: import the function, call it, gets an RPC stub.
//! - `--features fnrpc-server` = server: the function body runs locally.
//!
//! Run client: cargo run
//! Run server: cargo run --features fnrpc-server

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

// One declaration. Client imports it and calls it; server runs the body.
#[fnrpc::rpc_query]
pub async fn greet(name: String) -> String {
    format!("Hello, {name}!")
}

// ── Client mode (default): install a mock transport ───────────────────
#[cfg(not(feature = "fnrpc-server"))]
mod client_plugins {
    pub async fn call(key: &str, input: impl serde::Serialize) -> String {
        assert_eq!(key, "greet");
        let body = serde_json::to_string(&input).unwrap();
        format!("\"REMOTE:{}\"", body.trim_matches('"'))
    }
}

#[cfg(not(feature = "fnrpc-server"))]
async fn __fnrpc_client_call(key: &str, _method: &str, input: impl serde::Serialize) -> String {
    client_plugins::call(key, input).await
}

#[tokio::main]
async fn main() {
    // Client mode: same function, but body is the RPC stub.
    #[cfg(not(feature = "fnrpc-server"))]
    let result = greet("world".to_string()).await;
    // Server mode: real local execution.
    #[cfg(feature = "fnrpc-server")]
    let result = greet("world".to_string()).await;

    println!("{result}");
    #[cfg(not(feature = "fnrpc-server"))]
    assert_eq!(result, "REMOTE:world");
    #[cfg(feature = "fnrpc-server")]
    assert_eq!(result, "Hello, world!");
}
