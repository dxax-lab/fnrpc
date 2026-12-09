//! Same-name server functions, Dioxus-style:
//! - Default build = client: import the function, call it, gets an RPC stub.
//! - `--features fnrpc-server` = server: the function body runs locally.
//!
//! Run client: cargo run
//! Run server: cargo run --features fnrpc-server

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

// One declaration. Client imports it and calls it; server runs the body.
#[fnrpc::rpc(method = "get")]
pub async fn greet(name: String) -> String {
    format!("Hello, {name}!")
}

// ── Client mode (default): install a mock transport ───────────────────
#[cfg(not(feature = "fnrpc-server"))]
struct MockTransport;

#[cfg(not(feature = "fnrpc-server"))]
impl fnrpc::client::RawTransport for MockTransport {
    fn call_with_body(&self, key: &str, body: Vec<u8>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, String>> + Send + '_>> {
        assert_eq!(key, "greet");
        let value: String = serde_json::from_slice(&body).unwrap();
        Box::pin(async move { Ok(format!("\"REMOTE:{value}\"").into_bytes()) })
    }
    fn call_with_query(&self, key: &str, body: Vec<u8>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, String>> + Send + '_>> {
        self.call_with_body(key, body)
    }
}

#[tokio::main]
async fn main() {
    // Client mode: same function, body is the RPC stub via installed transport.
    #[cfg(not(feature = "fnrpc-server"))]
    fnrpc::client::set_raw_transport(MockTransport).ok();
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
