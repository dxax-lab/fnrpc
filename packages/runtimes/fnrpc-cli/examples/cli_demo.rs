//! Demo CLI: each #[rpc] becomes a subcommand.

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[fnrpc::rpc(description = "Add two numbers")]
async fn add(a: i32, b: i32) -> i32 { a + b }

#[fnrpc::rpc(description = "Greet someone")]
async fn greet(name: String) -> String { format!("Hello, {name}!") }

#[tokio::main(flavor = "current_thread")]
async fn main() {
    fnrpc_cli::run(fnrpc::router!(), || async {}).await;
}
