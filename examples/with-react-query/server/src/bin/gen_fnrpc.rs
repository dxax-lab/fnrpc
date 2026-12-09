fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use std::path::Path;

fn main() {
    let router = axum_react_query_server::rpc_func::build_fn_rpc_router();

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output_path = manifest_dir.join("../src/integrations/fnrpc/bindings.ts");

    fnrpc_contract::write_ts_client(&router, &output_path)
        .expect("failed to write fnrpc client");

    println!("Generated {}", output_path.display());
}
