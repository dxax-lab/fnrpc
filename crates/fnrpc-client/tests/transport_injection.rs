//! Custom transport injection for same-name client calls.
use std::sync::atomic::{AtomicUsize, Ordering};

struct MockTransport;
static CALLS: AtomicUsize = AtomicUsize::new(0);

impl fnrpc_client::RawTransport for MockTransport {
    fn call_raw(
        &self,
        key: &str,
        method: &str,
        input: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, String>> + Send + '_>>
    {
        CALLS.fetch_add(1, Ordering::SeqCst);
        assert_eq!(key, "greet");
        assert_eq!(method, "GET");
        assert_eq!(input, br#""world""#);
        Box::pin(async { Ok(br#""Hello, world!""#.to_vec()) })
    }
}

#[tokio::test]
async fn custom_transport_used_by_glue() {
    fnrpc_client::set_raw_transport(MockTransport).ok();
    let result: String = fnrpc_client::__fnrpc_client_call("greet", "GET", "world").await;
    assert_eq!(result, "Hello, world!");
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
}
