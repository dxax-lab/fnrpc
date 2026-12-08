//! Inventory registry for functions explicitly marked as MCP tools.

use std::any::TypeId;

/// A tool discovered at link time by `#[fnrpc_mcp::tool]`.
pub struct ToolRegistration {
    pub key: &'static str,
    pub description: Option<&'static str>,
    pub ctx_type: fn() -> TypeId,
}

impl ToolRegistration {
    pub const fn new(
        key: &'static str,
        description: Option<&'static str>,
        ctx_type: fn() -> TypeId,
    ) -> Self {
        Self {
            key,
            description,
            ctx_type,
        }
    }
}

inventory::collect!(ToolRegistration);

pub fn registrations() -> impl Iterator<Item = &'static ToolRegistration> {
    inventory::iter::<ToolRegistration>.into_iter()
}
