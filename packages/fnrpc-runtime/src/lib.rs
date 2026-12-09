//! fnrpc runtime — server wiring and per-connection handles.
//!
//! This crate lives **outside** `fnrpc` core: the core stays ignorant of
//! transport and server wiring, just as Effect RPC consumes `Layer` from the
//! base `effect` crate but does not own DI. Dependency direction is one-way:
//! transports → fnrpc-runtime → core.
//!
//! Dependency assembly is not a separate concept here: core's compile-time
//! typed state extraction (`#[derive(fnrpc::State)]` + `#[borrow]` on context
//! fields, extracted by handlers as `StateRef<T>` / `StateOwn<T>`) already
//! covers it. There is no runtime `Any` map, no `Layer` (that name is taken by
//! middleware in fnrpc), and no second DI abstraction.

pub mod connection;
pub mod server;

pub use connection::ConnHandle;
pub use server::{Server, router};
