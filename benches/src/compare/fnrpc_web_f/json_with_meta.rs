fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
#[fnrpc::rpc(method = "get")]
async fn text_with_meta() -> &'static str {
    "ok"
}
