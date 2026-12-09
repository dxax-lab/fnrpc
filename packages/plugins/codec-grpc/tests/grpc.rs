//! gRPC plugin end-to-end: framed protobuf in, framed protobuf out.
use prost::Message;
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Message, Serialize, Deserialize, specta::Type)]
struct HelloRequest {
    #[prost(string, tag = "1")]
    name: String,
}

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[fnrpc::rpc_query("post", "helloworld.Greeter/SayHello")]
async fn say_hello(input: HelloRequest) -> HelloRequest {
    HelloRequest {
        name: format!("Hello, {}!", input.name),
    }
}

fn frame<T: Message>(msg: &T) -> Vec<u8> {
    let mut buf = Vec::new();
    let len = msg.encoded_len();
    buf.push(0);
    buf.extend_from_slice(&(len as u32).to_be_bytes());
    msg.encode(&mut buf).unwrap();
    buf
}

#[tokio::test]
async fn grpc_plugin_dispatches_framed_protobuf() {
    let mut builder =
        fnrpc::router::RpcRouterBuilder::<()>::new().codec(fnrpc_codec_grpc::GrpcCodecPlugin);
    fnrpc_codec_grpc::GrpcRouterExt::route_grpc(&mut builder, __fnrpc_say_hello_struct);
    let router = builder.build();

    let req = HelloRequest {
        name: "world".into(),
    };
    let input = frame(&req);
    let out = router
        .dispatch(&(), "helloworld.Greeter/SayHello", &input, false)
        .await
        .unwrap();
    let bytes = out.data.as_ref();

    // strip 5-byte frame, decode protobuf
    assert_eq!(bytes[0], 0);
    let len = u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize;
    let resp = HelloRequest::decode(&bytes[5..5 + len]).unwrap();
    assert_eq!(resp.name, "Hello, world!");
}
