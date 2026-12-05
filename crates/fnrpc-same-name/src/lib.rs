//! PoC: a same-named RPC function that switches behavior by Cargo feature.
//!
//! ```ignore
//! #[fnrpc_same_name::rpc("greet")]
//! pub async fn greet(name: String) -> String { format!("Hello, {name}!") }
//! ```
//!
//! - Default build (server): `greet(...)` runs the original body locally.
//! - `--features client`: `greet(...)` calls the remote procedure through
//!   the configured transport (here a placeholder; wire it to fnrpc-client).
//!
//! A separate `__fnrpc_token_greet` unit struct is emitted as a type-level
//! token (the name `greet` is taken by the wrapper function in the value
//! namespace). It carries the procedure key; a typed client can use it.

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

    // Build the argument binding: single input = one name; multiple = tuple.
    let arg_names: Vec<_> = inputs
        .iter()
        .filter_map(|arg| match arg {
            FnArg::Typed(p) => Some(&p.pat),
            FnArg::Receiver(_) => None,
        })
        .collect();
    let (bind, call_arg) = if arg_names.len() == 1 {
        let n = arg_names[0];
        (quote! { let input = #n; }, quote! { input })
    } else if arg_names.is_empty() {
        (quote! { let input = (); }, quote! { input })
    } else {
        (quote! { let input = (#(#arg_names,)*); }, quote! { input })
    };

    let key = &attr.key;
    let token_name = syn::Ident::new(&format!("__fnrpc_token_{}", name), name.span());
    let async_kw = if is_async {
        quote! { async }
    } else {
        quote! {}
    };

    // Client body: encode the input, call the remote procedure, decode output.
    // The transport/schemas are supplied by the caller crate via a generated
    // `__fnrpc_client_call` function (see the test crate for an example).
    let client_block = quote! {{
        #bind
        __fnrpc_client_call::<#token_name, _>(#key, #call_arg).await
    }};

    let expanded = quote! {
        // Type-level token: same name as the function, different namespace.
        #[allow(non_camel_case_types)]
        #vis struct #token_name;

        impl #token_name {
            pub const KEY: &'static str = #key;
        }

        // One same-named wrapper; the body switches by feature (Dioxus style).
        #vis #async_kw fn #name #generics (#inputs) #output {
            #[cfg(not(feature = "client"))]
            { #block }

            #[cfg(feature = "client")]
            { #client_block }
        }
    };
    expanded.into()
}
