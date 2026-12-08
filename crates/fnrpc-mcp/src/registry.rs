//! Inventory registry for functions explicitly marked as MCP tools.

use std::any::{Any, TypeId};

/// A tool discovered at link time by `#[fnrpc_mcp::tool]`.
pub struct ToolRegistration {
    pub key: &'static str,
    pub description: Option<&'static str>,
    pub ctx_type: fn() -> TypeId,
    /// Register the typed tool into a `Server<Ctx>` (downcasts once at build).
    pub register: fn(&mut dyn Any),
}

impl ToolRegistration {
    pub const fn new(
        key: &'static str,
        description: Option<&'static str>,
        ctx_type: fn() -> TypeId,
        register: fn(&mut dyn Any),
    ) -> Self {
        Self {
            key,
            description,
            ctx_type,
            register,
        }
    }
}

inventory::collect!(ToolRegistration);

pub fn registrations() -> impl Iterator<Item = &'static ToolRegistration> {
    inventory::iter::<ToolRegistration>.into_iter()
}
