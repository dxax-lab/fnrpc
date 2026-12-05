use fnrpc::direct::RpcFnDirect;

fnrpc::define_ctx!();

// One declaration. Same name on client and server; behavior switches by feature.
#[fnrpc::rpc_query("get", "greet")]
pub async fn greet(name: String) -> String {
    format!("Hello, {name}!")
}

// ── Client-side plugins (feature "client") ──────────────────────────
// Codec and transport are TWO separate things, both explicitly chosen here.
#[cfg(feature = "fnrpc-client")]
mod client_plugins {
    /// Wire codec: bare JSON or envelope — explicit, never auto-detected.
    pub trait Codec {
        fn encode<T: serde::Serialize>(value: &T) -> String;
        fn decode<T: serde::de::DeserializeOwned>(s: &str) -> T;
    }
    pub struct BareJson;
    impl Codec for BareJson {
        fn encode<T: serde::Serialize>(value: &T) -> String {
            serde_json::to_string(value).unwrap()
        }
        fn decode<T: serde::de::DeserializeOwned>(s: &str) -> T {
            serde_json::from_str(s).unwrap()
        }
    }

    /// Transport: where/how bytes travel — independent of codec.
    pub trait Transport {
        fn send(key: &str, body: String) -> String;
    }
    pub struct MockHttp;
    impl Transport for MockHttp {
        fn send(key: &str, body: String) -> String {
            assert_eq!(key, "greet");
            // A real transport would hit the network; this just echoes.
            format!("\"REMOTE:{}\"", body.trim_matches('"'))
        }
    }

    pub type ActiveCodec = BareJson;
    pub type ActiveTransport = MockHttp;

    /// Entry point the macro's client branch calls. Explicit codec + transport.
    pub async fn call(key: &str, input: impl serde::Serialize) -> String {
        use serde::de::DeserializeOwned;
        let body = <ActiveCodec as Codec>::encode(&input);
        let response = <ActiveTransport as Transport>::send(key, body);
        <ActiveCodec as Codec>::decode::<String>(&response)
    }
}

#[cfg(feature = "fnrpc-client")]
async fn __fnrpc_client_call(key: &str, _method: &str, input: impl serde::Serialize) -> String {
    client_plugins::call(key, input).await
}

#[tokio::main]
async fn main() {
    #[cfg(feature = "fnrpc-client")]
    let result = greet("world".to_string()).await;
    #[cfg(not(feature = "fnrpc-client"))]
    let result = __fnrpc_token_greet
        .call(&(), serde_json::json!("world"))
        .await
        .unwrap();

    println!("{result}");
    #[cfg(feature = "fnrpc-client")]
    assert_eq!(result, "REMOTE:world");
    #[cfg(not(feature = "fnrpc-client"))]
    assert_eq!(result["json"], serde_json::json!("Hello, world!"));
}
