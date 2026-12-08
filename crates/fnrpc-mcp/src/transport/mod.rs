//! MCP transports: stdio (NDJSON) and Streamable HTTP (POST + JSON/SSE).

#[cfg(feature = "http")]
pub mod http;
#[cfg(feature = "stdio")]
pub mod stdio;
