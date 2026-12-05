//! Parameter classification for RPC handler macros.
//!
//! fnrpc handlers may take "special" parameters that are extracted from the
//! application context instead of the wire input:
//!
//! - `&Ctx` — the raw context reference
//! - `StateRef<'_, T>` — a borrowed piece of `Ctx` via `BorrowState<T>`
//! - `StateOwn<T>` — a cloned piece of `Ctx` via `BorrowState<T>`
//!
//! All **other** parameters form the RPC input (tuple-ized if more than one).
//! This mirrors xitca-web's extractor model: extractors are recognized by
//! their type, everything else is payload.

use quote::quote;
use syn::{FnArg, GenericArgument, PathArguments, Type, TypeReference};

/// How a parameter is supplied to the handler.
pub enum ParamKind {
    /// `&Ctx` — pass the raw context reference.
    Ctx,
    /// `StateRef<'_, T>` — `state::state_ref::<Ctx, T>(ctx)`.
    StateRef(Box<Type>),
    /// `StateOwn<T>` — `state::state_owned::<Ctx, T>(ctx)`.
    StateOwn(Box<Type>),
    /// Ordinary payload parameter.
    Input,
}

fn last_path_ident(ty: &Type) -> Option<&syn::Ident> {
    if let Type::Path(p) = ty {
        p.path.segments.last().map(|s| &s.ident)
    } else {
        None
    }
}

fn first_type_arg(ty: &Type) -> Option<Type> {
    if let Type::Path(p) = ty {
        let seg = p.path.segments.last()?;
        if let PathArguments::AngleBracketed(args) = &seg.arguments {
            // Skip lifetimes (e.g. StateRef<'a, T>).
            for arg in &args.args {
                if let GenericArgument::Type(t) = arg {
                    return Some(t.clone());
                }
            }
        }
    }
    None
}

/// Classify a single parameter. Only reference-type parameters can be
/// context extractors; everything else is payload.
pub fn classify(arg: &FnArg) -> ParamKind {
    let pat = match arg {
        FnArg::Typed(p) => p,
        FnArg::Receiver(_) => return ParamKind::Input,
    };
    let ty = &*pat.ty;

    // `&Ctx` or `&'a Ctx`
    if let Type::Reference(TypeReference { elem, .. }) = ty {
        // StateRef<'_, T> / StateOwn<T> are not references, so a bare &T is Ctx.
        return if last_path_ident(elem).is_some() {
            ParamKind::Ctx
        } else {
            ParamKind::Ctx
        };
    }

    match last_path_ident(ty).map(|i| i.to_string()).as_deref() {
        Some("StateRef") => {
            if let Some(t) = first_type_arg(ty) {
                ParamKind::StateRef(Box::new(t))
            } else {
                ParamKind::Input
            }
        }
        Some("StateOwn") => {
            if let Some(t) = first_type_arg(ty) {
                ParamKind::StateOwn(Box::new(t))
            } else {
                ParamKind::Input
            }
        }
        _ => ParamKind::Input,
    }
}

/// Build the binding statements that materialize extractor parameters from
/// `ctx`. Input parameters are not bound here — they come from the wire.
pub fn extractor_bindings<'a>(
    params: impl Iterator<Item = (&'a FnArg, ParamKind)>,
) -> Vec<proc_macro2::TokenStream> {
    params
        .filter_map(|(arg, kind)| {
            let pat = match arg {
                FnArg::Typed(p) => p,
                FnArg::Receiver(_) => return None,
            };
            let name = &pat.pat;
            match kind {
                ParamKind::Ctx => Some(quote! { let #name = ctx; }),
                ParamKind::StateRef(t) => Some(quote! {
                    let #name = ::fnrpc::state::state_ref::<_, #t>(ctx);
                }),
                ParamKind::StateOwn(t) => Some(quote! {
                    let #name = ::fnrpc::state::state_owned::<_, #t>(ctx);
                }),
                ParamKind::Input => None,
            }
        })
        .collect()
}
