//! gRPC codec plugin example driven by a real `.proto` contract.
//!
//! Run: cargo run -p with-grpc
//!
//! `proto/helloworld.proto` is compiled by prost-build in build.rs; fnrpc maps
//! the gRPC method to the procedure key `helloworld.Greeter/SayHello`.

use prost::Message;

pub mod helloworld {
    include!(concat!(env!("OUT_DIR"), "/helloworld.rs"));
}
use helloworld::{HelloReply, HelloRequest};

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

// gRPC uses a standard method path, so specify it by name; method defaults to GET.
#[fnrpc::rpc_query(path = "helloworld.Greeter/SayHello")]
async fn say_hello(input: HelloRequest) -> HelloReply {
    HelloReply {
        message: format!("Hello, {}!", input.name),
    }
}

fn main() {
    // gRPC needs prost::Message on Input/Output, so register explicitly.
    let mut builder = fnrpc::router::RpcRouterBuilder::<()>::new()
        .codec(fnrpc_codec_grpc::GrpcCodecPlugin);
    fnrpc_codec_grpc::GrpcRouterExt::route_grpc(&mut builder, __fnrpc_say_hello_struct);
    let router = builder.build();

    // Frame a request the way a gRPC client would.
    let req = HelloRequest { name: "world".into() };
    let mut buf = Vec::new();
    buf.push(0); // not compressed
    buf.extend_from_slice(&(req.encoded_len() as u32).to_be_bytes());
    req.encode(&mut buf).unwrap();

    // In-process dispatch (serve with fnrpc_web::App::run_http2 in production).
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async move {
        let out = router
            .dispatch(&(), "helloworld.Greeter/SayHello", &buf, false)
            .await
            .unwrap();
        let bytes = out.data.as_ref();
        let len = u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize;
        let resp = HelloReply::decode(&bytes[5..5 + len]).unwrap();
        println!("gRPC response: {}", resp.message);
    });
}
