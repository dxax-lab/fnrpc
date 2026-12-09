//! Result-returning procedures: client gets the same `Result<T, E>` as the
//! server function (dioxus-style same-name calls).

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize, specta::Type)]
struct MyError {
    msg: String,
}
impl std::fmt::Display for MyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg)
    }
}
impl fnrpc::error::RpcError for MyError {}

#[fnrpc::rpc]
async fn maybe_fail(flag: bool) -> Result<i32, MyError> {
    if flag {
        Ok(42)
    } else {
        Err(MyError { msg: "nope".into() })
    }
}

struct SuccessTransport;
impl fnrpc::client::RawTransport for SuccessTransport {
    fn call_with_body(
        &self,
        key: &str,
        body: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, String>> + Send + '_>> {
        assert_eq!(key, "maybe_fail");
        // flag=true → success (bare T); flag=false → error envelope with E in data.
        let err = body == br#"false"#;
        Box::pin(async move {
            if err {
                Err(r#"{"code":"CUSTOM","message":"nope","data":{"msg":"nope"}}"#.to_string())
            } else {
                Ok(b"42".to_vec()) // bare T on the wire
            }
        })
    }
    fn call_with_query(
        &self,
        key: &str,
        body: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, String>> + Send + '_>> {
        self.call_with_body(key, body)
    }
}

#[tokio::test]
async fn result_return_decodes_success_as_bare_t() {
    fnrpc::client::set_raw_transport(SuccessTransport).ok();
    let out: Result<i32, MyError> = maybe_fail(true).await;
    assert_eq!(out, Ok(42));
}

#[tokio::test]
async fn result_return_decodes_error_envelope_into_e() {
    fnrpc::client::set_raw_transport(SuccessTransport).ok();
    let out: Result<i32, MyError> = maybe_fail(false).await;
    assert_eq!(out, Err(MyError { msg: "nope".into() }));
}
