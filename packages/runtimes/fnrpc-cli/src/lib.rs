//! Expose fnrpc procedures as CLI subcommands.
//!
//! Each `#[rpc]` procedure becomes a subcommand. Its input fields become
//! `--field value` flags (JSON values, so nested structs and tuples work).

fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use std::future::Future;
use std::sync::Arc;

use fnrpc::router::RpcRouter;

/// Resolve the input schema from a specta-jsonschema document. The input
/// struct lands in `$defs`; the root may be a `$ref` or just a `$defs` map.
fn input_schema(schema: &serde_json::Value) -> &serde_json::Value {
    if let Some(r) = schema.get("$ref").and_then(|r| r.as_str()) {
        if let Some(name) = r.strip_prefix("#/$defs/") {
            if let Some(v) = schema.get("$defs").and_then(|d| d.get(name)) {
                return v;
            }
        }
    }
    if let Some(defs) = schema.get("$defs").and_then(|v| v.as_object()) {
        if defs.len() == 1 {
            return defs.values().next().unwrap();
        }
    }
    schema
}

/// Build the clap command from the router's procedures.
pub fn command<Ctx: Send + Sync + 'static>(router: &RpcRouter<Ctx>) -> clap::Command {
    let mut cmd = clap::Command::new("fnrpc").subcommand_required(true);
    for p in router.procedures() {
        let mut sub = clap::Command::new(p.key);
        if let Some(desc) = fnrpc::registry::registrations()
            .find(|r| r.key == p.key)
            .and_then(|r| r.description)
        {
            sub = sub.about(desc);
        }
        // Input fields become args from the schema.
        let schema = fnrpc_contract::schema_for_type(p.key);
        let isch = input_schema(&schema);
        let fields: Vec<String> = isch
            .get("properties")
            .and_then(|v| v.as_object())
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        if fields.is_empty() {
            // Scalar, tuple, array, or unit input: one positional JSON arg.
            if !matches!(isch.get("type").and_then(|t| t.as_str()), Some("null")) {
                sub = sub.arg(
                    clap::Arg::new("input")
                        .value_name("JSON")
                        .help("input value (JSON; strings need quotes)")
                        .required(true),
                );
            }
        } else {
            for name in fields {
                // clap requires 'static str; leaking one small string per field
                // at CLI startup is fine (process exits after one command).
                let name: &'static str = Box::leak(name.into_boxed_str());
                sub = sub.arg(
                    clap::Arg::new(name)
                        .long(name)
                        .value_name("JSON")
                        .help(format!("input field `{name}` (JSON value)")),
                );
            }
        }
        cmd = cmd.subcommand(sub);
    }
    cmd
}

/// Parse argv, dispatch the selected procedure, print the JSON result.
pub async fn run<Ctx, F, Fut>(router: RpcRouter<Ctx>, make_ctx: F)
where
    Ctx: Send + Sync + Clone + 'static,
    F: Fn() -> Fut,
    Fut: Future<Output = Ctx>,
{
    let matches = command(&router).get_matches();
    let Some((key, sub)) = matches.subcommand() else {
        return;
    };
    let ctx = make_ctx().await;
    // Collect --field value pairs into a JSON object.
    let schema = fnrpc_contract::schema_for_type(key);
    let isch = input_schema(&schema);
    let has_fields = isch.get("properties").and_then(|v| v.as_object()).is_some();
    let input = if has_fields {
        let mut input = serde_json::Map::new();
        if let Some(props) = isch.get("properties").and_then(|v| v.as_object()) {
            for field in props.keys() {
                if let Some(v) = sub.get_one::<String>(field) {
                    let parsed = serde_json::from_str(v)
                        .unwrap_or_else(|_| serde_json::Value::String(v.clone()));
                    input.insert(field.clone(), parsed);
                }
            }
        }
        serde_json::Value::Object(input)
    } else {
        // Scalar/tuple/array input: parse the single positional JSON arg.
        sub.get_one::<String>("input")
            .and_then(|v| serde_json::from_str(v).ok())
            .unwrap_or(serde_json::Value::Null)
    };
    let bytes = serde_json::to_vec(&input).unwrap_or_default();
    let mut ext = fnrpc::Extensions::new();
    let result = router.dispatch_call(&ctx, key, &bytes, false, &mut ext);
    match result {
        Ok(fnrpc::handler::CallResult::Once(fut)) => match fut.await {
            Ok(out) => println!("{}", String::from_utf8_lossy(&out.data)),
            Err(e) => eprintln!("error: {}", e.message),
        },
        Ok(_) => eprintln!("error: stream procedures are not supported as CLI commands"),
        Err(e) => eprintln!("error: {}", e.message),
    }
}
