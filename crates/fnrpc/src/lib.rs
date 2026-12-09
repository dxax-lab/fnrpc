pub mod codec;
#[cfg(feature = "bigint-schema")]
pub mod direct;
#[cfg(feature = "bigint-schema")]
pub use codec::schema as serializer;
pub mod error;
pub mod handler;
/// Client-side same-name call machinery (transport + entries).
pub mod client;
pub mod middleware;
pub mod middlewares;
pub mod output;
pub mod plugin;
pub mod registry;
pub mod router;
pub mod state;

/// Framework-agnostic handler output (payload + optional HTTP status/headers).
///
/// Returned by [`route_raw`](crate::router::RpcRouterBuilder::route_raw) handlers.
pub use output::{HttpInfo, RpcOutput};

/// Request extensions, re-exported so transports can call
/// [`dispatch_call`](router::RpcRouter::dispatch_call) without depending on
/// the `http` crate directly.
pub use http::Extensions;

/// Derive `BorrowState<T>` for fields marked `#[borrow]`.
pub use fnrpc_macros::{RpcError, RpcStatusCode, State, define_ctx, router, set_codec};

/// Re-export of `inventory::submit!` so generated code does not require users
/// to depend on `inventory` directly.
pub use inventory::submit as inventory_submit;

/// Convenience re-exports for common middleware traits.
pub mod prelude {
    pub use crate::middleware::{NextExt, RpcService, ServiceExt};
    pub use crate::middlewares::hook::HookLayer;
}

pub use fnrpc_macros::{rpc, rpc_bytes, rpc_mutate, rpc_query, rpc_raw, rpc_subscribe};
