//! `#[derive(RpcStatusCode)]` — generate `From<Enum> for RpcStatusCode` so user-defined
//! error-code enums can be passed anywhere an `Into<RpcStatusCode>` is accepted.
//!
//! Example:
//! ```ignore
//! #[derive(RpcStatusCode)]
//! enum MyCode {
//!     TitleRolledBack,                       // -> RpcStatusCode::Custom("TitleRolledBack")
//!     #[rpc_status("NOT_FOUND")] NotFound,     // -> RpcStatusCode::NotFound
//! }
//! ```

use proc_macro::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Fields, LitStr, parse_macro_input};

pub fn derive_rpc_status_code(item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as DeriveInput);
    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    let variants = match &input.data {
        Data::Enum(data) => &data.variants,
        _ => {
            return syn::Error::new_spanned(name, "RpcStatusCode requires an enum")
                .to_compile_error()
                .into();
        }
    };

    let mut arms = Vec::new();
    for variant in variants {
        let vname = &variant.ident;
        if !matches!(variant.fields, Fields::Unit) {
            return syn::Error::new_spanned(vname, "RpcStatusCode variants must be unit variants")
                .to_compile_error()
                .into();
        }
        let mut override_code: Option<LitStr> = None;
        for attr in &variant.attrs {
            if attr.path().is_ident("rpc_status") {
                // Support both #[rpc_status("CODE")] and #[rpc_status(code = "CODE")].
                if let Ok(lit) = attr.parse_args::<LitStr>() {
                    override_code = Some(lit);
                } else {
                    let _ = attr.parse_nested_meta(|meta| {
                        if meta.path.is_ident("code") {
                            override_code = Some(meta.value()?.parse()?);
                        }
                        Ok(())
                    });
                }
            }
        }
        let expr = match override_code {
            Some(lit) => {
                let s = lit.value();
                quote! { fnrpc::error::RpcStatusCode::from(#s) }
            }
            None => {
                let s = vname.to_string();
                quote! { fnrpc::error::RpcStatusCode::Custom(::std::borrow::Cow::Borrowed(#s)) }
            }
        };
        arms.push(quote! { #name::#vname => #expr, });
    }

    quote! {
        impl #impl_generics ::std::convert::From<#name #ty_generics> for fnrpc::error::RpcStatusCode #where_clause {
            fn from(code: #name #ty_generics) -> Self {
                match code { #(#arms)* }
            }
        }
    }
    .into()
}
