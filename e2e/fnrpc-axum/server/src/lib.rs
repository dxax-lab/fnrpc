//! End-to-end example library: shared router + procedures for the
//! `fnrpc-axum` + `axum` e2e server. Exposed as a library so both the
//! `main` server binary and the `gen_fnrpc` codegen binary share exactly
//! the same router (so generated bindings match the served procedures).
//!
//! The request wire format is plain JSON with bigint fields encoded as
//! strings (no `meta` envelope); the server decodes them back into `u64`/`i128`
//! using its own schema (`fnrpc::serializer::decode_bigint_by_schema`).
//!
//! To keep the example self-verifying without depending on the *response*
//! bigint handling (which is a separate, later piece of work), the handlers
//! return a `String` confirmation that embeds the exact received values,
//! or (for the SSE subscription) emit confirmations as streamed strings.

fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use fnrpc::router::RpcRouterBuilder;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct BigInput {
    pub id: u64,
    pub big: i128,
    pub list: Vec<u64>,
}

/// Echo the input bigint struct back to the client. The server encodes the
/// response as a `{ json, meta }` envelope so the client restores `BigInt`
/// values at full precision (no precision loss, no `String` workaround).
#[fnrpc::rpc_query]
pub async fn big_echo(input: BigInput) -> BigInput {
    input
}

/// Echo a single u64 primitive back as a `String` confirmation (GET query).
#[fnrpc::rpc_query]
pub async fn big_echo_primitive(input: u64) -> String {
    format!("input={input}",)
}
#[fnrpc::rpc_query("post")]
pub async fn big_echo_primitive_post(input: u64) -> String {
    format!("input={input}",)
}

#[fnrpc::rpc_mutate]
pub async fn big_echo_primitive_mutate(input: u64) -> String {
    format!("input={input}",)
}

#[fnrpc::rpc_mutate]
pub async fn big_echo_mutate(input: BigInput) -> BigInput {
    input
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct BigOutput {
    pub id: u64,
    pub big: i128,
    pub list: Vec<u64>,
}

/// Return a bigint struct so the client can assert full precision on the
/// response (BigInt envelope, restored via `meta`).
#[fnrpc::rpc_query]
pub async fn big_out(_input: ()) -> BigOutput {
    BigOutput {
        id: 18446744073709551615u64,
        big: 170141183460469231731687303715884105727i128,
        list: vec![1, 18446744073709551615],
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct TickInput {
    pub start: u64,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct TickOutput {
    pub n: u64,
}

/// Build the tick stream: a head message carrying `start`, then `count`
/// sequence numbers (`TickOutput.n`, a `u64`).
fn tick_stream(input: TickInput) -> impl futures::Stream<Item = TickOutput> {
    let start = input.start;
    let count = input.count;
    let head = TickOutput { n: start };
    futures::stream::once(async move { head }).chain(futures::stream::unfold(
        0u64,
        move |i| async move {
            if i >= count {
                None
            } else {
                Some((TickOutput { n: i }, i + 1))
            }
        },
    ))
}

/// SSE subscription (GET) that emits each tick's sequence number as a `u64`
/// (`TickOutput.n`), proving the response-direction BigInt envelope works
/// over SSE, plus a head message embedding the exact `start` value (proving
/// BigInt precision on the request).
#[fnrpc::rpc_subscribe]
pub fn tick_seq(input: TickInput) -> impl futures::Stream<Item = TickOutput> {
    tick_stream(input)
}

/// Same as `tick_seq` but served over POST (input in the request body instead
/// of the query string). Proves the POST SSE path also carries the
/// response-direction BigInt envelope.
#[fnrpc::rpc_subscribe("post")]
pub fn tick_seq_post(input: TickInput) -> impl futures::Stream<Item = TickOutput> {
    tick_stream(input)
}

// ── Shapes whose *serde* wire form differs from their Rust form ─────
//
// These are the cases the BigInt path reflection used to get wrong: it walked
// specta's Rust view of the type while the JSON is produced by serde, so the
// `meta` paths named keys that do not exist in the payload. Each shape below
// is echoed back so both directions are exercised — the request must decode
// the string-encoded BigInt, and the response must carry a `meta` path the
// client can actually resolve.

/// `rename_all = "camelCase"`: the wire key is `userId`, not `user_id`.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CamelInput {
    pub user_id: u64,
    pub total: i64,
}

#[fnrpc::rpc_mutate]
pub async fn camel_echo(input: CamelInput) -> CamelInput {
    input
}

/// `#[serde(flatten)]`: the inner struct's fields are hoisted onto the outer
/// object, so `inner` never appears as a key on the wire.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct FlatInner {
    pub big: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct FlatInput {
    #[serde(flatten)]
    pub inner: FlatInner,
    pub tag: String,
}

#[fnrpc::rpc_mutate]
pub async fn flat_echo(input: FlatInput) -> FlatInput {
    input
}

/// Generic: the BigInt lives in the type *argument*, which the generic
/// definition itself never mentions.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct Wrapper<T> {
    pub v: T,
    pub label: String,
}

#[fnrpc::rpc_mutate]
pub async fn wrapper_echo(input: Wrapper<u64>) -> Wrapper<u64> {
    input
}

/// Externally tagged enum: serde puts the payload *under the variant name*,
/// so `Small(u64)` is `{"Small": ...}` on the wire.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub enum Payload {
    Small(u64),
    Named { big: i64 },
}

#[fnrpc::rpc_mutate]
pub async fn payload_echo(input: Payload) -> Payload {
    input
}

/// Newtype: serde serialises it transparently, so `UserId(u64)` is a bare
/// number with no wrapper to index into.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UserId(u64);

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct NewtypeInput {
    pub id: UserId,
}

#[fnrpc::rpc_mutate]
pub async fn newtype_echo(input: NewtypeInput) -> NewtypeInput {
    input
}

#[fnrpc::rpc_query]
pub async fn zh_input(input: String) -> String {
    format!("zh_input={input}",)
}

#[fnrpc::rpc_query("post")]
pub async fn zh_input_post(input: String) -> String {
    format!("zh_input={input}",)
}

/// Build the shared router used by both the server (`main`) and the codegen
/// binary (`gen_fnrpc`), so the generated bindings exactly match the served
/// procedures.
pub fn build_fn_rpc_router() -> fnrpc::router::RpcRouter<()> {
    RpcRouterBuilder::<()>::new()
        .codec(fnrpc_codec_envelope::EnvelopeCodecPlugin)
        .route_fn(__fnrpc_big_echo_struct)
        .route_fn(__fnrpc_big_echo_primitive_struct)
        .route_fn(__fnrpc_big_echo_primitive_post_struct)
        .route_fn(__fnrpc_big_echo_primitive_mutate_struct)
        .route_fn(__fnrpc_big_echo_mutate_struct)
        .route_fn(__fnrpc_big_out_struct)
        .route_fn(__fnrpc_camel_echo_struct)
        .route_fn(__fnrpc_flat_echo_struct)
        .route_fn(__fnrpc_wrapper_echo_struct)
        .route_fn(__fnrpc_payload_echo_struct)
        .route_fn(__fnrpc_newtype_echo_struct)
        .subscribe(__fnrpc_tick_seq_struct)
        .subscribe(__fnrpc_tick_seq_post_struct)
        .route_fn(__fnrpc_zh_input_struct)
        .route_fn(__fnrpc_zh_input_post_struct)
        .build()
}
