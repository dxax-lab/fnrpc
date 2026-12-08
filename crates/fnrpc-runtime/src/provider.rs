//! Dependency assembly via compile-time typed extraction.
//!
//! `Provider<T>` is just core's [`BorrowState`](fnrpc::state::BorrowState)
//! under a DI-friendly name: a context type "provides" every field it declares
//! with `#[borrow]` via `#[derive(fnrpc::State)]`. A handler requests exactly
//! the pieces it needs as `StateRef<T>` / `StateOwn<T>` parameters; a missing
//! provider is a compile error at router registration.
//!
//! Both names live in different namespaces (trait vs derive macro), so the
//! same `Provider` identifier works for the trait and the derive. No wrapper
//! trait, no runtime `Any` map — just a re-export with a clearer name.

pub use fnrpc::state::BorrowState as Provider;
pub use fnrpc_macros::State as Provider;
