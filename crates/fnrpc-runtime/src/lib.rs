//! fnrpc runtime — dependency assembly and server wiring.
//!
//! This crate lives **outside** `fnrpc` core: the core stays ignorant of
//! transport and assembly, just as Effect RPC consumes `Layer` from the base
//! `effect` crate but does not own DI. Dependency direction is one-way:
//! transports → fnrpc-runtime → core.
//!
//! The assembly mechanism is deliberately minimal: it reuses core's
//! compile-time `BorrowState` extraction (`#[derive(State)]` with `#[borrow]`)
//! and gives it a "Provider" name. No runtime `Any` map, no `Layer` (that
//! name is taken by middleware in fnrpc), no second DI system.

pub mod connection;
pub mod provider;
pub mod server;

pub use connection::ConnHandle;
pub use provider::Provider;
pub use server::{Server, router};
