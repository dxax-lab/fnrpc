//! End-to-end: procedure → CLI subcommand with named input fields.

use fnrpc_client::__fnrpc_client_call;
use fnrpc_cli::command;
fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[derive(Clone, Default)]
struct Ctx;

#[fnrpc::rpc(description = "Add two numbers")]
async fn add(a: i32, b: i32) -> i32 { a + b }

#[fnrpc::rpc]
async fn greet(name: String) -> String { format!("Hello, {name}!") }

#[test]
fn procedures_become_subcommands_with_named_flags() {
    let router = fnrpc::router!();
    let cmd = command(&router);
    let add = cmd.find_subcommand("add").expect("add subcommand");
    let refl = fnrpc_contract::reflect::find("add").is_some();
    let schema = fnrpc_contract::schema_for_type("add");
    println!("REFL={refl} SCHEMA={schema}");
    let args: Vec<_> = add.get_arguments().map(|a| a.get_id().to_string()).collect();
    assert!(args.contains(&"a".to_string()), "{args:?}");
    assert!(args.contains(&"b".to_string()), "{args:?}");
    assert_eq!(add.get_about().unwrap().to_string(), "Add two numbers");

    let greet = cmd.find_subcommand("greet").expect("greet subcommand");
    // single-param String has no named fields — one positional JSON arg
    let args: Vec<_> = greet.get_arguments().map(|a| a.get_id().to_string()).collect();
    assert_eq!(args, vec!["input".to_string()], "{args:?}");
}

#[test]
fn cli_demo_e2e_named_and_scalar_inputs() {
    use std::process::Command;

    let bin = env!("CARGO_BIN_EXE_cli_demo");
    let add = Command::new(bin).args(["add", "--a", "3", "--b", "4"]).output().unwrap();
    assert!(add.status.success());
    assert_eq!(String::from_utf8_lossy(&add.stdout).trim(), "7");

    let greet = Command::new(bin).args(["greet", "\"World\""]).output().unwrap();
    assert!(greet.status.success());
    assert!(String::from_utf8_lossy(&greet.stdout).contains("Hello, World!"));
}
