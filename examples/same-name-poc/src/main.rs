use fnrpc_same_name::rpc;

// One declaration. Same name on client and server; behavior switches by feature.
#[rpc("greet")]
pub async fn greet(name: String) -> String {
    format!("Hello, {name}!")
}

// Client-mode stub: the macro's generated client branch calls this.
#[cfg(feature = "client")]
async fn __fnrpc_client_call<Token, Out>(key: &str, input: impl std::fmt::Debug) -> Out
where
    Out: From<&'static str>,
{
    assert_eq!(key, "greet");
    let _ = (std::any::type_name::<Token>(), input);
    "REMOTE".into()
}

#[tokio::main]
async fn main() {
    let result = greet("world".to_string()).await;
    println!("{result}");
    assert_eq!(
        result,
        if cfg!(feature = "client") {
            "REMOTE"
        } else {
            "Hello, world!"
        }
    );
}
