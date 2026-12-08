//! MCP server (stdio + Streamable HTTP) built on fnrpc.
//!
//! MCP has its own JSON-RPC 2.0 wire protocol and transports (stdio, HTTP);
//! it does not use fnrpc's WS frames. This crate depends on `fnrpc` core only
//! for typed errors (`RpcError`) and state extraction (`BorrowState`), keeping
//! the core ignorant of MCP protocol details.

pub mod context;
pub mod dispatch;
pub mod protocol;
pub mod registry;
pub mod session;
pub mod tool;
pub mod wire;

#[cfg(feature = "http")]
pub mod transport;

pub use dispatch::McpServer;
pub use fnrpc_macros::mcp_tool as tool;
pub use inventory::submit as inventory_submit;
pub use registry::ToolRegistration;
pub use server::Server;

pub mod server;
