use proc_macro::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Error};

/// Derive `BorrowState<T>` for fields marked `#[borrow]`.
///
/// Follows xitca-web's `#[derive(State)]` pattern: a single application
/// context struct declares which fields handlers may extract by type.
pub(crate) fn state(input: DeriveInput) -> Result<TokenStream, Error> {
    let ty_ident = &input.ident;
    let Data::Struct(ty) = &input.data else {
        return Err(Error::new_spanned(ty_ident, "expect a struct"));
    };

    let impls = ty
        .fields
        .iter()
        .filter(|field| {
            field
                .attrs
                .iter()
                .any(|attr| attr.path().is_ident("borrow"))
        })
        .map(|field| {
            let field_ident = field.ident.as_ref().unwrap();
            let field_ty = &field.ty;
            quote! {
                impl ::fnrpc::state::BorrowState<#field_ty> for #ty_ident {
                    #[inline]
                    fn borrow_state(&self) -> &#field_ty {
                        &self.#field_ident
                    }
                }
            }
        });

    Ok(quote! { #(#impls)* }.into())
}
