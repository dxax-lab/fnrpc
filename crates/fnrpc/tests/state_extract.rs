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
