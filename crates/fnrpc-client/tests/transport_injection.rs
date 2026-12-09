//! Custom transport injection for same-name client calls.
use std::sync::atomic::{AtomicUsize, Ordering};

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[fnrpc::rpc]
async fn greet(input: String) -> String { input }

struct MockTransport;
static CALLS: AtomicUsize = AtomicUsize::new(0);

impl fnrpc_client::RawTransport for MockTransport {
    fn call_with_body(
        &self,
        key: &str,
        input: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, String>> + Send + '_>> {
        CALLS.fetch_add(1, Ordering::SeqCst);
        assert_eq!(key, "greet");
        assert_eq!(input, br#""world""#);
        Box::pin(async { Ok(br#""Hello, body!""#.to_vec()) })
    }
    fn call_with_query(
        &self,
        key: &str,
        input: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, String>> + Send + '_>> {
        CALLS.fetch_add(1, Ordering::SeqCst);
        assert_eq!(key, "greet");
        assert_eq!(input, br#""world""#);
        Box::pin(async { Ok(br#""Hello, query!""#.to_vec()) })
    }
}

#[tokio::test]
async fn custom_transport_used_by_glue() {
    fnrpc_client::set_raw_transport(MockTransport).ok();
    let result: String = fnrpc_client::__fnrpc_client_call_body::<__fnrpc_greet_struct, _>("world").await;
    assert_eq!(result, "Hello, body!");
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
}
