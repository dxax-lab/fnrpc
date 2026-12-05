//! PoC: a same-named RPC function that switches behavior by Cargo feature.
//!
//! ```ignore
//! #[fnrpc_same_name::rpc("greet")]
//! pub async fn greet(name: String) -> String { format!("Hello, {name}!") }
//! ```
//!
//! - Default build (server): `greet(...)` runs the original body locally.
//! - `--features client`: `greet(...)` calls `__fnrpc_client_call(key, input)`.
//!
//! Dioxus-style: the function itself is the interface — no type token is
//! generated (a unit struct named `greet` would collide with `fn greet` in
//! the value namespace; Dioxus deprecated its generated struct for exactly
//! this reason).
//!
//! The client side is deliberately plugin-agnostic: the macro only binds the
//! arguments into a single `input` value and hands it to `__fnrpc_client_call`.
//! Codec (bare / envelope) and transport (HTTP / WS / Tauri) are separate
//! plugins chosen explicitly by the client crate providing that function.

use proc_macro::TokenStream;
use quote::quote;
use syn::{FnArg, ItemFn, LitStr, parse::Parse, parse::ParseStream, parse_macro_input};

struct RpcAttr {
    key: String,
}
impl Parse for RpcAttr {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        Ok(Self {
            key: input.parse::<LitStr>()?.value(),
        })
    }
}

#[proc_macro_attribute]
pub fn rpc(attr: TokenStream, item: TokenStream) -> TokenStream {
    let attr = parse_macro_input!(attr as RpcAttr);
    let input_fn = parse_macro_input!(item as ItemFn);
    let name = &input_fn.sig.ident;
    let vis = &input_fn.vis;
    let block = &input_fn.block;
    let is_async = input_fn.sig.asyncness.is_some();
    let generics = &input_fn.sig.generics;
    let output = &input_fn.sig.output;
    let inputs = &input_fn.sig.inputs;

    // Bind all arguments into one `input` value (single param passes through,
    // multiple params become a tuple) for the client call.
    let arg_names: Vec<_> = inputs
        .iter()
        .filter_map(|arg| match arg {
            FnArg::Typed(p) => Some(&p.pat),
            FnArg::Receiver(_) => None,
        })
        .collect();
    let bind = if arg_names.len() == 1 {
        let n = arg_names[0];
        quote! { let input = #n; }
    } else if arg_names.is_empty() {
        quote! { let input = (); }
    } else {
        quote! { let input = (#(#arg_names,)*); }
    };

    let key = &attr.key;
    let async_kw = if is_async {
        quote! { async }
    } else {
        quote! {}
    };

    // Client body: delegate to the client crate's explicit codec+transport
    // entry point. The macro knows nothing about either plugin.
    let client_block = quote! {{
        #bind
        __fnrpc_client_call(#key, input).await
    }};

    let expanded = quote! {
        // One same-named function; the body switches by feature (Dioxus style).
        #vis #async_kw fn #name #generics (#inputs) #output {
            #[cfg(not(feature = "client"))]
            { #block }

            #[cfg(feature = "client")]
            { #client_block }
        }
    };
    expanded.into()
}
