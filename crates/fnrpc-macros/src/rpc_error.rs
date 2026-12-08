//! `#[derive(RpcError)]` — implement `fNRPC`'s typed error trait.

use proc_macro::TokenStream;
use quote::quote;
use syn::{DeriveInput, LitStr, parse_macro_input};

pub fn derive_rpc_error(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    let mut code: Option<LitStr> = None;
    for attr in &input.attrs {
        if attr.path().is_ident("rpc_error") {
            let _ = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("code") {
                    code = Some(meta.value()?.parse()?);
                }
                Ok(())
            });
        }
    }
    let code_body = match code {
        Some(lit) => {
            quote! { fn code(&self) -> fnrpc::error::RpcStatusCode { fnrpc::error::RpcStatusCode::Custom(::std::borrow::Cow::Borrowed(#lit)) } }
        }
        None => quote! {}, // use trait default (type name)
    };

    // Re-export path: user code depends on fnrpc, macros expand in that crate.
    quote! {
        impl #impl_generics fnrpc::error::RpcError for #name #ty_generics #where_clause {
            #code_body
        }
    }
    .into()
}
