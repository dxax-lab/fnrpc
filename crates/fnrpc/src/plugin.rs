//! Build-time plugin system for fnrpc.
//!
//! A plugin is **not** middleware. Middleware runs on every RPC call and sees
//! raw bytes; a plugin runs **once** while building the router and transforms
//! the router's configuration. This mirrors oRPC's `HandlerPlugin.init(options)`
//! model — the plugin's `init` receives the current options and returns the
//! transformed ones (here: mutates them in place).
//!
//! There are two extension points:
//!
//! - [`CodecPlugin`](crate::codec::CodecPlugin) — owns serialization /
//!   deserialization of typed procedures. It is a *generic* plugin: its
//!   `bind` method is monomorphized per handler at `route_fn` time, so a custom
//!   protocol (protobuf, gRPC, CBOR, …) costs nothing at request time. Selected
//!   with [`RpcRouterBuilder::codec`](crate::router::RpcRouterBuilder::codec).
//! - [`ContractGenPlugin`](crate::contract_gen::ContractGenPlugin) — generates a client in a
//!   target language. Object-safe, so several can be registered at once
//!   (TypeScript, Rust, Python, …). Selected with
//!   [`RpcRouterBuilder::plugin`](crate::router::RpcRouterBuilder::plugin) and
//!   invoked via [`RpcRouter::generate_client`](crate::router::RpcRouter::generate_client).

use std::sync::Arc;

#[cfg(feature = "contract-gen")]
use crate::contract_gen::ContractGenPlugin;

/// A plugin that can be ordered relative to other plugins by name.
///
/// `before` / `after` contain plugin names. Unknown names are ignored.
/// Built-in plugin names start with `~` and are reserved.
pub trait OrderablePlugin {
    /// Name other plugins refer to in `before` / `after`.
    fn name(&self) -> &str;
    /// Plugins that must be initialized after this one.
    fn before(&self) -> &[&str] {
        &[]
    }
    /// Plugins that must be initialized before this one.
    fn after(&self) -> &[&str] {
        &[]
    }
}

/// Sort plugins by their `before` / `after` declarations (topological sort).
///
/// Returns plugin indices in initialization order. Panics on a cycle, matching
/// oRPC's `sortPlugins` behaviour.
pub fn sort_plugins<T: OrderablePlugin>(plugins: &[T]) -> Vec<usize> {
    let count = plugins.len();
    let mut index = std::collections::HashMap::new();
    for (i, p) in plugins.iter().enumerate() {
        index.entry(p.name()).or_insert_with(Vec::new).push(i);
    }

    // dependencies[i] = indices that must be placed before i
    let mut deps: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (i, p) in plugins.iter().enumerate() {
        for before in p.before() {
            if let Some(indices) = index.get(before) {
                for &j in indices {
                    if !deps[j].contains(&i) {
                        deps[j].push(i);
                    }
                }
            }
        }
        for after in p.after() {
            if let Some(indices) = index.get(after) {
                for &j in indices {
                    if !deps[i].contains(&j) {
                        deps[i].push(j);
                    }
                }
            }
        }
    }

    let mut placed = vec![false; count];
    let mut order = Vec::with_capacity(count);
    while order.len() < count {
        let next = (0..count).find(|&i| !placed[i] && deps[i].iter().all(|&d| placed[d]));
        match next {
            Some(i) => {
                placed[i] = true;
                order.push(i);
            }
            None => panic!("fnrpc: circular plugin dependency detected"),
        }
    }
    order
}

/// Mutable configuration handed to [`RpcPlugin::init`].
///
/// Plugins run at build time, before any handler is registered. Anything a
/// plugin adds here affects every handler registered afterwards.
pub struct PluginContext<Ctx: Send + Sync + 'static> {
    /// Client code generators. Empty means "no contract generators" — the default TS
    /// generator is only used when no plugins are registered at all.
    #[cfg(feature = "contract-gen")]
    pub contract_gen: Vec<Arc<dyn ContractGenPlugin>>,
    /// Middleware layers contributed by plugins, applied LIFO like
    /// [`layer`](crate::router::RpcRouterBuilder::layer).
    pub(crate) middleware: Vec<
        Arc<
            dyn Fn(
                    Box<dyn crate::router::ErasedHandler<Ctx>>,
                ) -> Box<dyn crate::router::ErasedHandler<Ctx>>
                + Send
                + Sync,
        >,
    >,
    _ctx: std::marker::PhantomData<Ctx>,
}

impl<Ctx: Send + Sync + 'static> PluginContext<Ctx> {
    /// Register a client code generator.
    #[cfg(feature = "contract-gen")]
    pub fn contract_gen<P: ContractGenPlugin>(&mut self, plugin: P) {
        self.contract_gen.push(Arc::new(plugin));
    }

    /// Register a middleware layer that will wrap every handler.
    pub fn layer<L>(&mut self, layer: L)
    where
        L: crate::middleware::RpcLayer<Ctx, Box<dyn crate::router::ErasedHandler<Ctx>>> + 'static,
        L::Service: crate::middleware::RpcService<
                Ctx,
                Response = crate::output::RpcOutput,
                Error = crate::error::RpcErr,
            > + Send
            + Sync
            + 'static,
    {
        self.middleware.push(Arc::new(move |handler| {
            let wrapped: L::Service = layer.layer(handler);
            Box::new(wrapped) as Box<dyn crate::router::ErasedHandler<Ctx>>
        }));
    }
}

impl<Ctx: Send + Sync + 'static> Default for PluginContext<Ctx> {
    fn default() -> Self {
        Self {
            #[cfg(feature = "contract-gen")]
            contract_gen: Vec::new(),
            middleware: Vec::new(),
            _ctx: std::marker::PhantomData,
        }
    }
}

/// A build-time plugin.
///
/// `init` is called once, in plugin order, before handlers are registered.
pub trait RpcPlugin<Ctx: Send + Sync + 'static>: OrderablePlugin + Send + Sync {
    fn init(&self, ctx: &mut PluginContext<Ctx>);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct P(
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
    );
    impl OrderablePlugin for P {
        fn name(&self) -> &str {
            self.0
        }
        fn before(&self) -> &[&str] {
            self.1
        }
        fn after(&self) -> &[&str] {
            self.2
        }
    }

    #[test]
    fn sorts_by_after() {
        let plugins = [P("a", &[], &["b"]), P("b", &[], &[])];
        let order = sort_plugins(&plugins);
        assert_eq!(order, vec![1, 0]);
    }

    #[test]
    fn ignores_unknown_names() {
        let plugins = [P("a", &[], &["missing"])];
        assert_eq!(sort_plugins(&plugins), vec![0]);
    }

    #[test]
    #[should_panic(expected = "circular plugin dependency")]
    fn detects_cycle() {
        let plugins = [P("a", &[], &["b"]), P("b", &[], &["a"])];
        sort_plugins(&plugins);
    }
}
