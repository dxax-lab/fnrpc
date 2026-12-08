//! Built-in middleware implementations.
//!
//! - [`error_status`] — optional RpcErr → HTTP status mapping
//! - [`hook::HookLayer`] — before/after hooks for simple logic.
//! - [`tracing::TracingLayer`] — structured logging (feature = `"tracing"`).

pub mod error_status;
pub mod hook;
#[cfg(feature = "tracing")]
pub mod tracing;
