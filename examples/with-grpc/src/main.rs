//! gRPC codec plugin example: protobuf messages with 5-byte gRPC framing.
//!
//! Run: cargo run -p with-grpc
//! The handler is registered with `route_grpc` (extra `prost::Message` bound),
//! and dispatched over the HTTP/1 or HTTP/2 server. grpc-status trailers are
//! produced by the transport adapter (future work).

use prost::Message;
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Message, Serialize, Deserialize, specta::Type)]
struct HelloRequest {
    #[prost(string, tag = "1")]
    name: String,
}

fnrpc::define_ctx!();

#[fnrpc::rpc_query("post", "helloworld.Greeter/SayHello")]
async fn say_hello(input: HelloRequest) -> HelloRequest {
    HelloRequest {
        name: format!("Hello, {}!", input.name),
    }
}

fn main() {
    // gRPC needs prost::Message on Input/Output, so register explicitly.
    let mut builder =
        fnrpc::router::RpcRouterBuilder::<()>::new().codec(fnrpc_codec_grpc::GrpcCodecPlugin);
    fnrpc_codec_grpc::GrpcRouterExt::route_grpc(&mut builder, __fnrpc_token_say_hello);
    let router = builder.build();

    // Frame a request the way a gRPC client would.
    let req = HelloRequest {
        name: "world".into(),
    };
    let mut buf = Vec::new();
    buf.push(0); // not compressed
    buf.extend_from_slice(&(req.encoded_len() as u32).to_be_bytes());
    req.encode(&mut buf).unwrap();

    // In-process dispatch example (serve with fnrpc_web::App::run_http2 in production).
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async move {
        let out = router
            .dispatch(&(), "helloworld.Greeter/SayHello", &buf, false)
            .await
            .unwrap();
        let bytes = out.data.as_ref();
        let len = u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize;
        let resp = HelloRequest::decode(&bytes[5..5 + len]).unwrap();
        println!("gRPC response: {}", resp.name);
    });
}
