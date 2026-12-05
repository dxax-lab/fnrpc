//! End-to-end: typed Rust client call against a real fnrpc HTTP server.
//!
//! Run the `with-inventory-ctx` example first:
//!   cargo run -p with-inventory-ctx
//! then: cargo test -p fnrpc-rust-client --test http_e2e -- --ignored

use fnrpc::error::RpcErr;
use fnrpc::handler::RpcFn;
use fnrpc_rust_client::call;
use fnrpc_rust_client::http::HttpTransport;
use std::future::Future;
use std::pin::Pin;

// Client-side token for the server's `greet` procedure. Only KEY/METHOD and
// Input/Output matter on the client — exec is never called.
struct __fnrpc_token_greet;
impl RpcFn<()> for __fnrpc_token_greet {
    type Input = String;
    type Output = String;
    const KEY: &'static str = "greet";
    const METHOD: &'static str = "GET";
    fn exec(
        _ctx: &(),
        _input: Self::Input,
    ) -> Pin<Box<dyn Future<Output = Result<Self::Output, RpcErr>> + Send + '_>> {
        unreachable!("client-side token never executes")
    }
}

#[tokio::test]
#[ignore = "requires with-inventory-ctx server on 127.0.0.1:3000"]
async fn typed_call_over_real_http() {
    let result = call::<__fnrpc_token_greet, HttpTransport>("world".to_string())
        .await
        .unwrap();
    assert_eq!(result, "Hello, world!");
}
