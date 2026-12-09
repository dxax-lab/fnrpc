//! Per-connection handle, owned by `fnrpc-ws` and re-exported here.
//!
//! The type lives in `fnrpc-ws` to avoid a cycle (runtime → ws). Runtime is
//! the public home for the API; wire frames for server-initiated requests are
//! deliberately deferred until MCP defines them.

pub use fnrpc_ws::ConnHandle;
