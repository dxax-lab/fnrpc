//! Compile-time distributed registration of RPC procedures.
//!
//! `#[rpc_query]` / `#[rpc_mutate]` / `#[rpc_subscribe]` submit a
//! [`RpcRegistration`] into this registry via `inventory`. A router built
//! with [`RpcRouterBuilder::build_from_registry`] collects them all — no
//! central list of `route_fn(...)` calls needed.
//!
//! This mirrors Dioxus `ServerFunction::collect()` and Next.js / TanStack
//! Start server functions: the function declares itself as a server function,
//! and the router discovers it at build time.
//!
//! # PoC scope
//!
//! Auto-registration currently supports `Ctx = ()` only. Handlers with a
//! custom context must still be registered explicitly with `route_fn`.
//! Each registration is idempotent by procedure key — a duplicate key from
//! explicit and automatic registration is ignored (explicit wins).

use std::any::TypeId;

use crate::router::{RpcRouter, RpcRouterBuilder};

/// A procedure discovered at link time.
pub struct RpcRegistration {
    pub key: &'static str,
    pub kind: &'static str,
    pub method: &'static str,
    pub input_rust: &'static str,
    pub output_rust: &'static str,
    /// Register this procedure into a unit-context router.
    pub register: fn(&mut RpcRouterBuilder<()>),
    /// TypeId of the registration's context (`()` for PoC).
    pub ctx_type: fn() -> TypeId,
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
        register: fn(&mut RpcRouterBuilder<()>),
        ctx_type: fn() -> TypeId,
    ) -> Self {
        Self {
            key,
            kind,
            method,
            input_rust,
            output_rust,
            register,
            ctx_type,
        }
    }

    /// True when this registration can be added to a `Ctx = ()` router.
    pub fn matches_unit_ctx(&self) -> bool {
        (self.ctx_type)() == TypeId::of::<()>()
    }
}

/// Iterate every registered procedure (unordered).
pub fn registrations() -> impl Iterator<Item = &'static RpcRegistration> {
    inventory::iter::<RpcRegistration>.into_iter()
}

/// Build a unit-context router from every auto-registered procedure.
///
/// Explicitly registered procedures on the builder are kept; auto-registered
/// ones with a duplicate key are skipped.
pub fn build_unit_router(mut builder: RpcRouterBuilder<()>) -> RpcRouter<()> {
    let existing: Vec<_> = builder.procedures.iter().map(|p| p.key).collect();
    for reg in registrations() {
        if !reg.matches_unit_ctx() {
            continue;
        }
        if existing.contains(&reg.key) {
            continue;
        }
        (reg.register)(&mut builder);
    }
    builder.build()
}

/// Register every auto-discovered **no-ctx** procedure into a builder of any
/// Ctx. No-ctx handlers implement `RpcFn<Ctx>` for all `Ctx`, so this is safe
/// for any router; ctx-bound handlers remain explicit.
///
/// The `register_ctx` closure is supplied by the caller (the proc macro
/// generates a per-handler `register_ctx::<Ctx>` that calls
/// [`RpcRouterBuilder::register_fn_in_place`]). This keeps Ctx compile-time
/// typed — no `Box<dyn Any>` state lookup at request time.
pub fn register_discovered<Ctx: Send + Sync + 'static>(
    builder: &mut RpcRouterBuilder<Ctx>,
    mut register_ctx: impl FnMut(&'static RpcRegistration, &mut RpcRouterBuilder<Ctx>),
) {
    let existing: Vec<_> = builder.procedures.iter().map(|p| p.key).collect();
    for reg in registrations() {
        if !reg.matches_unit_ctx() || existing.contains(&reg.key) {
            continue;
        }
        register_ctx(reg, builder);
    }
}
