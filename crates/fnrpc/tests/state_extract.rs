//! xitca-style compile-time context state extraction.
use fnrpc::state::{BorrowState, StateOwn, StateRef, state_owned, state_ref};
use std::sync::Arc;

#[derive(fnrpc::State, Clone)]
struct AppState {
    #[borrow]
    count: u32,
    #[borrow]
    label: String,
}

#[test]
fn derive_state_borrows_each_field_by_type() {
    let state = AppState {
        count: 42,
        label: "hi".into(),
    };
    let StateRef(n) = state_ref::<_, u32>(&state);
    let StateRef(s) = state_ref::<_, String>(&state);
    assert_eq!(*n, 42);
    assert_eq!(s, "hi");
}

#[test]
fn derive_state_owns_cloned_field() {
    let state = AppState {
        count: 7,
        label: "x".into(),
    };
    let StateOwn(n) = state_owned::<_, u32>(&state);
    assert_eq!(n, 7);
}

#[test]
fn blanket_arc_borrow() {
    let arc = Arc::new(5u32);
    let StateRef(n) = state_ref::<_, u32>(&arc);
    assert_eq!(*n, 5);
}

// One global Ctx per crate root, declared before any handler.
fnrpc::define_ctx!(StateCtx);
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);

#[derive(Clone)]
struct StateCtx {
    value: u32,
    db: Arc<String>,
}

impl BorrowState<u32> for StateCtx {
    fn borrow_state(&self) -> &u32 {
        &self.value
    }
}
impl BorrowState<Arc<String>> for StateCtx {
    fn borrow_state(&self) -> &Arc<String> {
        &self.db
    }
}

// A borrowed extractor held across a real await point.
#[fnrpc::rpc_query("get", "borrow_across_await")]
async fn borrow_across_await(StateRef(n): StateRef<'_, u32>) -> u32 {
    tokio::task::yield_now().await;
    *n + 1
}

#[tokio::test]
async fn state_ref_is_held_across_await_in_handler() {
    let router = fnrpc::router!();
    let ctx = StateCtx {
        value: 41,
        db: Arc::new("x".into()),
    };
    let out = router
        .dispatch(&ctx, "borrow_across_await", b"null", false)
        .await
        .unwrap();
    assert_eq!(out.data.as_ref(), b"42");
}

// ── Ctx from a non-first parameter ──────────────────────────────────
// A separate crate-level alias for the "other" Ctx is not possible here
// (one global alias per crate), so define a second Ctx type and declare it
// via router!(...) while the handler's &SecondCtx param drives its own
// registration TypeId.
#[derive(Clone)]
struct SecondCtx {
    tag: &'static str,
}

#[fnrpc::rpc_query("get", "ctx_second_pos")]
async fn ctx_second_pos(input: String, ctx: &SecondCtx) -> String {
    format!("{}{}", ctx.tag, input)
}

#[tokio::test]
async fn ctx_from_non_first_parameter_registers_to_its_own_router() {
    let primary = fnrpc::router!();
    let secondary = fnrpc::router!(SecondCtx);

    let primary_keys: Vec<_> = primary.procedures().iter().map(|p| p.key).collect();
    let secondary_keys: Vec<_> = secondary.procedures().iter().map(|p| p.key).collect();

    assert!(
        !primary_keys.contains(&"ctx_second_pos"),
        "primary router must not contain a SecondCtx handler: {primary_keys:?}"
    );
    assert!(
        secondary_keys.contains(&"ctx_second_pos"),
        "SecondCtx router must contain the handler: {secondary_keys:?}"
    );

    let ctx = SecondCtx { tag: "S" };
    let out = secondary
        .dispatch(&ctx, "ctx_second_pos", br#""hi""#, false)
        .await
        .unwrap();
    assert_eq!(out.data.as_ref(), br#""Shi""#);
}

#[fnrpc::rpc_subscribe]
fn sub_ctx_second(input: u32, _ctx: &SecondCtx) -> impl futures::Stream<Item = u32> + 'static {
    futures::stream::iter(1..=input)
}

#[tokio::test]
async fn subscribe_ctx_from_non_first_parameter_registers_correctly() {
    let primary = fnrpc::router!();
    let secondary = fnrpc::router!(SecondCtx);
    let primary_keys: Vec<_> = primary.procedures().iter().map(|p| p.key).collect();
    let secondary_keys: Vec<_> = secondary.procedures().iter().map(|p| p.key).collect();

    assert!(
        !primary_keys.contains(&"sub_ctx_second"),
        "primary router must not contain a SecondCtx subscription: {primary_keys:?}"
    );
    assert!(
        secondary_keys.contains(&"sub_ctx_second"),
        "SecondCtx router must contain the subscription: {secondary_keys:?}"
    );
}

// ── Attribute-declared extractors (ctx not in handler signature) ─────
// A Ctx that can lend out an Arc<String>.
#[derive(Clone)]
struct AttrCtx {
    db: Arc<String>,
}
impl BorrowState<Arc<String>> for AttrCtx {
    fn borrow_state(&self) -> &Arc<String> {
        &self.db
    }
}

// `extract(db: Arc<String>)` injects a borrow of that type into the handler.
#[fnrpc::rpc_query(extract(db: Arc<String>))]
async fn attr_extract(db: &Arc<String>) -> String {
    tokio::task::yield_now().await;
    format!("attr:{db}")
}

#[tokio::test]
async fn attribute_extractors_are_injected_without_ctx_param() {
    // The handler's Ctx comes from define_ctx!(StateCtx), so register it
    // against that Ctx by adding a BorrowState<Arc<String>> impl for StateCtx.
    let router = fnrpc::router!();
    let keys: Vec<_> = router.procedures().iter().map(|p| p.key).collect();
    assert!(keys.contains(&"attr_extract"), "keys: {keys:?}");

    let ctx = StateCtx {
        value: 0,
        db: Arc::new("postgres".to_string()),
    };
    let out = router
        .dispatch(&ctx, "attr_extract", b"null", false)
        .await
        .unwrap();
    assert_eq!(out.data.as_ref(), br#""attr:postgres""#);
}

#[fnrpc::rpc_query(extract(db: clone Arc<String>))]
async fn attr_clone(db: Arc<String>) -> String {
    format!("clone:{db}")
}

#[tokio::test]
async fn attribute_clone_extractor_injects_owned_value() {
    let router = fnrpc::router!();
    let ctx = StateCtx {
        value: 0,
        db: Arc::new("owned".to_string()),
    };
    let out = router
        .dispatch(&ctx, "attr_clone", b"null", false)
        .await
        .unwrap();
    assert_eq!(out.data.as_ref(), br#""clone:owned""#);
}
