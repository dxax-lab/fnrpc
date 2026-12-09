//! End-to-end test for the TypeScript *type generation* step.
//!
//! fnrpc proxies Specta: it turns a Rust `RpcRouter` into `bindings.ts`, which
//! contains (a) specta-exported type definitions and (b) fnrpc-specific
//! `Procedures` / `__procedureMeta` metadata. Specta's own docs are thin on the
//! "complex Rust type → TS" mapping, and that mapping lives in *our* layer —
//! so this test locks it down without spawning a server or writing a file.
//!
//! It calls `generate_ts_client` directly (which returns the TS source as a
//! `String`) and asserts on the generated text.
//!
//! Run: `cargo test -p fnrpc --test typegen`

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
fnrpc_contract::register_orphan_type!(Orphan);
use fnrpc_contract::generate_ts_client;
use fnrpc::router::RpcRouterBuilder;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct Inner {
    pub name: String,
}

/// A unit + data enum, to lock down how sum types map to TS.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub enum Status {
    Pending,
    Active,
    Done,
    #[serde(rename = "in_review")]
    InReview,
    WithCount(u32),
}

/// Exercise the type matrix that Specta's docs under-document and that fnrpc
/// maps itself: big integers, vectors of big integers, optional big integers,
/// nested structs, enums, and f64 (which fnrpc maps to `number | null`).
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct Scalars {
    pub u: u64,
    pub i: i128,
    pub s: String,
    pub b: bool,
    pub opt: Option<u64>,
    pub vec: Vec<u64>,
    pub nest: Inner,
    pub status: Status,
    pub f: f64,
}

/// A type no procedure mentions — only reachable via `register_type`.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct Orphan {
    pub label: String,
    pub nested: Inner,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, fnrpc::RpcError)]
pub enum TypedError {
    NotFound { id: u64 },
}

impl std::fmt::Display for TypedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not found")
    }
}

#[fnrpc::rpc(method = "get")]
pub async fn typed_error_proc(input: u64) -> Result<Scalars, TypedError> {
    Err(TypedError::NotFound { id: input })
}

#[fnrpc::rpc(method = "get")]
pub async fn scalars_get(input: Scalars) -> Scalars {
    input
}

#[fnrpc::rpc("post")]
pub async fn scalars_post(input: Scalars) -> Scalars {
    input
}

#[fnrpc::rpc]
pub async fn scalars_mutate(input: Scalars) -> Scalars {
    input
}

#[fnrpc::rpc]
pub fn scalars_stream(input: Scalars) -> impl futures::Stream<Item = Scalars> {
    futures::stream::once(async move { input })
}

/// Assert `generated` contains `needle`, with a readable failure message.
fn assert_contains(generated: &str, needle: &str) {
    assert!(
        generated.contains(needle),
        "generated bindings.ts is missing:\n  {needle}\n\nfull output:\n{generated}"
    );
}

fn build_router() -> fnrpc::router::RpcRouter<()> {
    RpcRouterBuilder::<()>::new()
        .route_fn(__fnrpc_scalars_get_struct)
        .route_fn(__fnrpc_scalars_post_struct)
        .route_fn(__fnrpc_scalars_mutate_struct)
        .subscribe(__fnrpc_scalars_stream_struct)
        .build()
}

#[test]
fn generates_expected_ts_types_and_metadata() {
    let router = build_router();
    let generated = generate_ts_client(&router);

    // ── specta type definitions ──────────────────────────────────────────
    // fnrpc maps big integers to `bigint` (Specta forbids this by default; we
    // override it), and delegates the rest to Specta's inline mapping.
    //
    // Since Specta's `PhasesFormat` now models optional fields as a phase
    // difference, structs with `Option<...>` fields split into `_Serialize` /
    // `_Deserialize` variants (the field is required when serializing, optional
    // when deserializing) and the bare name becomes the union of both.
    assert_contains(&generated, "export type Inner = {");
    assert_contains(
        &generated,
        "export type Scalars = Scalars_Serialize | Scalars_Deserialize;",
    );

    // big integers → bigint (our proxy layer). Specta emits tab-indented fields.
    assert_contains(&generated, "\tu: bigint,");
    assert_contains(&generated, "\ti: bigint,");

    // primitives delegated to specta
    assert_contains(&generated, "\ts: string,");
    assert_contains(&generated, "\tb: boolean,");

    // Option<u64> → bigint | null (our bigint override applies inside Option)
    assert_contains(&generated, "\topt: bigint | null,");

    // Vec<u64> → bigint[] (bigint override applies inside Vec)
    assert_contains(&generated, "\tvec: bigint[],");

    // nested struct → referenced by its named type
    assert_contains(&generated, "\tnest: Inner,");

    // enum → referenced by its named type (sum-type mapping exercised below)
    assert_contains(&generated, "\tstatus: Status,");

    // f64 → `number | null` (fnrpc-specific override; Specta would forbid it
    // or map differently, so we lock our choice down explicitly)
    assert_contains(&generated, "\tf: number | null,");

    // ── enum sum type ─────────────────────────────────────────────────────
    // A Rust enum becomes a TS union of its variants. serde renames ARE applied
    // (via `specta_serde::PhasesFormat`), so the `#[serde(rename = "in_review")]`
    // variant surfaces as `"in_review"`, not the Rust identifier `"InReview"`.
    assert_contains(&generated, "export type Status =");
    assert_contains(&generated, "\"Pending\"");
    assert_contains(&generated, "\"Active\"");
    assert_contains(&generated, "\"in_review\"");
    // data-carrying variant `WithCount(u32)` maps to an object `{ WithCount: number }`
    assert_contains(&generated, "{ WithCount: number }");

    // ── fnrpc-specific Procedures interface ──────────────────────────────
    assert_contains(&generated, "export type Procedures = {");

    // GET query carries method "GET" (within an inline object literal)
    assert_contains(
        &generated,
        "scalars_get: { kind: \"rpc\"; method: \"GET\"; input: Scalars; output: Scalars; error: RpcErr };",
    );

    // POST query carries method "POST" — this is the part Specta cannot
    // express and fnrpc must generate from the macro attribute.
    assert_contains(
        &generated,
        "scalars_post: { kind: \"rpc\"; method: \"POST\"; input: Scalars; output: Scalars; error: RpcErr };",
    );

    // mutate carries kind "mutate"
    assert_contains(
        &generated,
        "scalars_mutate: { kind: \"rpc\"; method: \"POST\"; input: Scalars; output: Scalars; error: RpcErr };",
    );

    // subscribe is present with its input/output types
    assert_contains(
        &generated,
        "scalars_stream: { kind: \"subscribe\"; method: \"GET\"; input: Scalars; output: Scalars; error: RpcErr };",
    );

    // ── runtime metadata ─────────────────────────────────────────────────
    assert_contains(&generated, "export const __procedureMeta = {");
    assert_contains(
        &generated,
        "scalars_post: { kind: \"rpc\", method: \"POST\" },",
    );

    // ── error type ────────────────────────────────────────────────────────
    // `RpcErr` is the canonical error mirrored as `RpcError` on the TS client.
    // It must be exported as a named type (not just referenced via `error:`).
    // `name` comes from `&'static str`, `data` from our `Option<Unknown>` hint.
    assert_contains(&generated, "export type RpcErr = {");
    assert_contains(&generated, "\tname: string,");
    assert_contains(&generated, "\tcode: string,");
    assert_contains(&generated, "\tmessage: string,");
    // `data` is a required `Value` (serialized as `null` when unset) so
    // `RpcErr` stays a single type; `unknown` covers the `null` case.
    assert_contains(&generated, "\tdata: unknown,");
}

/// Shapes that *hold* a BigInt without being named types themselves must render
/// inline as `bigint`-flavoured TypeScript. `specta_typescript` forbids
/// BigInt-style primitives outright (JS precision loss), so without the
/// remapper these all collapsed to `unknown` and silently untyped the
/// procedure's output.
#[fnrpc::rpc(method = "get")]
pub async fn big_list(_input: ()) -> Vec<u64> {
    vec![]
}

#[fnrpc::rpc(method = "get")]
pub async fn big_option(_input: ()) -> Option<u64> {
    None
}

#[fnrpc::rpc(method = "get")]
pub async fn big_map(_input: ()) -> std::collections::HashMap<String, u64> {
    std::collections::HashMap::new()
}

#[fnrpc::rpc(method = "get")]
pub async fn big_tuple(_input: ()) -> (u64, String) {
    (0, String::new())
}

fn build_container_router() -> fnrpc::router::RpcRouter<()> {
    RpcRouterBuilder::<()>::new()
        .route_fn(__fnrpc_big_list_struct)
        .route_fn(__fnrpc_big_option_struct)
        .route_fn(__fnrpc_big_map_struct)
        .route_fn(__fnrpc_big_tuple_struct)
        .build()
}

#[test]
fn bigint_containers_render_inline_not_unknown() {
    let generated = generate_ts_client(&build_container_router());

    assert_contains(&generated, "output: bigint[];");
    assert_contains(&generated, "output: bigint | null;");
    assert_contains(&generated, "output: { [key in string]: bigint };");
    assert_contains(&generated, "output: [bigint, string];");

    // The regression itself: none of them may degrade to `unknown`.
    assert!(
        !generated.contains("output: unknown"),
        "a BigInt-bearing output shape collapsed to `unknown`:\n{generated}"
    );
}

/// `register_type` exports types that no procedure's Input/Output reaches —
/// e.g. types used by `route_raw`/`route_bytes` handlers, which bypass
/// codegen entirely.
#[test]
fn register_type_exports_types_without_a_procedure() {
    let router = RpcRouterBuilder::<()>::new()
        .route_fn(__fnrpc_scalars_get_struct)
        .build();
    let generated = generate_ts_client(&router);

    assert_contains(&generated, "export type Orphan = {");
    assert_contains(&generated, "\tlabel: string,");
    // The type's dependencies are registered recursively too.
    assert_contains(&generated, "export type Inner = {");

    // It must NOT leak into `Procedures` / `__procedureMeta` — it is not callable.
    assert!(
        !generated.contains("Orphan: { kind:"),
        "`register_type` must not create a procedure:\n{generated}"
    );
}

#[test]
fn typed_error_contract_emits_error_type() {
    // Inventory registration uses the macro-generated `register_fn_typed`,
    // which records the typed error for contract-gen.
    let router = fnrpc::registry::build_from_registry(RpcRouterBuilder::<()>::new());
    let generated = generate_ts_client(&router);
    assert_contains(&generated, "export type TypedError =");
    assert_contains(
        &generated,
        "typed_error_proc: { kind: \"rpc\"; method: \"GET\"; input: bigint; output: Scalars; error: TypedError };",
    );
}
