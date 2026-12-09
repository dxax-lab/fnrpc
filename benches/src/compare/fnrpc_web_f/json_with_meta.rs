fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
#[fnrpc::rpc_query]
async fn text_with_meta() -> &'static str {
    "ok"
}
