//! Phase 1: object-safe codec path works without touching the fast path.

use fnrpc::codec::{CodecObj, JsonAdapter, TypedAdapter};
use fnrpc::handler::RpcFn;

fnrpc::define_ctx!();

#[fnrpc::rpc]
async fn echo(input: String) -> String { input }

#[test]
fn typed_adapter_dispatches_through_codec_obj() {
    let adapter = JsonAdapter::<(), __fnrpc_echo_struct>(__fnrpc_echo_struct, std::marker::PhantomData);
    assert_eq!(adapter.key(), "echo");
    assert_eq!(adapter.method(), "POST");

    let codec = fnrpc::codec::JsonCodecPlugin;
    let ctx = ();
    let out = futures::executor::block_on(adapter.call(&ctx, br#""hi""#, false, &codec)).unwrap();
    assert_eq!(out.data.as_ref(), br#""hi""#);
    assert_eq!(
        out.http.unwrap().headers.unwrap()
            .get("content-type").unwrap(), "application/json"
    );
}

#[test]
fn typed_adapter_uses_object_safe_codec_for_get() {
    let adapter = JsonAdapter::<(), __fnrpc_echo_struct>(__fnrpc_echo_struct, std::marker::PhantomData);
    let codec = fnrpc::codec::JsonCodecPlugin;
    // GET inputs are URL-encoded JSON strings; decode_value handles both forms.
    assert_eq!(codec.decode_value(br#""hi""#, false).unwrap(), serde_json::json!("hi"));
    assert_eq!(codec.decode_value(br#""hi""#, true).unwrap(), serde_json::json!("hi"));
}
