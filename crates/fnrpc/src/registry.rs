//! Compile-time distributed registration of RPC procedures.
//!
//! `#[rpc_query]` / `#[rpc_mutate]` / `#[rpc_subscribe]` submit a
//! [`RpcRegistration`] into this registry via `inventory`. A router built
//! with [`RpcRouterBuilder::build_from_registry`] collects them all — no
//! central list of `route_fn(...)` calls needed.
//!
//! Ctx handling: the proc macro reads the handler's `ctx: &MyCtx` parameter
//! and generates a register function that downcasts the builder to
//! `RpcRouterBuilder<MyCtx>`. At build time, registrations are matched by
//! `TypeId` against the router's Ctx. The downcast happens **once at router
//! build**, never per request — request dispatch stays compile-time typed
//! (xitca-style) with no runtime state lookup.

use std::any::{Any, TypeId};

use crate::codec::RegistrationSink;
use crate::router::{RpcRouter, RpcRouterBuilder};

/// A procedure discovered at link time.
pub struct RpcRegistration {
    pub key: &'static str,
    pub kind: &'static str,
    pub method: &'static str,
    pub input_rust: &'static str,
    pub output_rust: &'static str,
    /// The Ctx type this handler was declared with (`()` for no-ctx handlers).
    pub ctx_type: fn() -> TypeId,
    /// Register into the default-codec builder (fast path, downcasts to Ctx).
    pub register: fn(&mut dyn Any),
    /// Register through an erased adapter into any codec's builder.
    /// No-op for subscribe procedures until erased subscribe adapters land.
    pub register_erased: fn(&mut dyn RegistrationSink),
    /// Optional documentation, useful for OpenAPI / MCP tools.
    pub description: Option<&'static str>,
    /// Whether this procedure is exposed as an MCP tool.
    pub is_tool: bool,
}

inventory::collect!(RpcRegistration);

impl RpcRegistration {
    /// Construct a registration. Must be const for `inventory::submit!`.
    pub const fn new(
        key: &'static str,
        kind: &'static str,
        method: &'static str,
        input_rust: &'static str,
        output_rust: &'static str,
        ctx_type: fn() -> TypeId,
        register: fn(&mut dyn Any),
        register_erased: fn(&mut dyn RegistrationSink),
        description: Option<&'static str>,
        is_tool: bool,
    ) -> Self {
        Self {
            key,
            kind,
            method,
            input_rust,
            output_rust,
            ctx_type,
            register,
            register_erased,
            description,
            is_tool,
        }
    }

    /// Whether this registration is compatible with a router of Ctx type `wanted`.
    pub fn supports(&self, wanted: TypeId) -> bool {
        (self.ctx_type)() == wanted
    }
}

/// Iterate every registered procedure (unordered).
pub fn registrations() -> impl Iterator<Item = &'static RpcRegistration> {
    inventory::iter::<RpcRegistration>.into_iter()
}

/// Build a router of any Ctx from compatible auto-registered procedures.
///
/// - Procedures register only when their declared Ctx matches the router.
/// - Explicitly registered procedures win on duplicate keys.
pub fn build_from_registry<Ctx, C>(mut builder: RpcRouterBuilder<Ctx, C>) -> RpcRouter<Ctx>
where
    Ctx: Send + Sync + 'static,
    C: crate::codec::CodecPlugin<Ctx> + crate::codec::FrameCodec + 'static,
{
    let existing: Vec<_> = builder.procedures.iter().map(|p| p.key).collect();
    let wanted = TypeId::of::<Ctx>();
    // Default JSON codec keeps the zero-Value fast path (generic bind<H>).
    // Any other codec uses the erased adapter path through a RegistrationSink.
    let use_fast = TypeId::of::<C>() == TypeId::of::<crate::codec::JsonCodecPlugin>();
    for reg in registrations() {
        if !reg.supports(wanted) || existing.contains(&reg.key) {
            continue;
        }
        if use_fast {
            (reg.register)(&mut builder);
        } else {
            (reg.register_erased)(&mut builder);
        }
    }
    builder.build()
}

/// Build a unit-context router (convenience wrapper).
pub fn build_unit_router<C: crate::codec::CodecPlugin<()> + crate::codec::FrameCodec>(
    builder: RpcRouterBuilder<(), C>,
) -> RpcRouter<()> {
    build_from_registry(builder)
}
