use crate::params::{ParamKind, classify, extractor_bindings};
use proc_macro::TokenStream;
use quote::quote;
use syn::{
    FnArg, GenericArgument, ItemFn, LitStr, PathArguments, ReturnType, Type, TypePath,
    TypeReference, parse::Parse, parse::ParseStream, parse_macro_input,
};

struct RpcSubscribeAttr {
    method: Option<String>,
    path: Option<String>,
    namespace: Option<String>,
    name: Option<String>,
}

impl Parse for RpcSubscribeAttr {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut method = None;
        let mut path = None;
        let mut namespace = None;
        let mut name = None;

        while !input.is_empty() {
            if input.peek(syn::Ident) {
                let ident: syn::Ident = input.parse()?;
                input.parse::<syn::Token![=]>()?;
                let val = input.parse::<LitStr>()?.value();
                match ident.to_string().as_str() {
                    "method" => method = Some(val),
                    "path" | "key" => path = Some(val),
                    "namespace" => namespace = Some(val),
                    "name" => name = Some(val),
                    other => return Err(syn::Error::new_spanned(ident,
                        format!("unknown rpc_subscribe argument `{other}`; expected method, path, namespace, name"))),
                }
            } else if input.peek(LitStr) && method.is_none() && path.is_none() {
                method = Some(input.parse::<LitStr>()?.value());
                if input.peek(syn::Token![,]) && input.peek2(LitStr) {
                    let _: syn::Token![,] = input.parse()?;
                    path = Some(input.parse::<LitStr>()?.value());
                }
            } else { break; }
            if input.peek(syn::Token![,]) { let _: syn::Token![,] = input.parse()?; } else { break; }
        }

        Ok(RpcSubscribeAttr { method, path, namespace, name })
    }
}

/// Extract the Output type from a stream return type like `impl Stream<Item = T>` or
/// `impl Stream<Item = Result<T, E>>`.  Returns `(Output_ts, is_result)`, where
/// `is_result` indicates whether the stream item is already `Result<T, E>`.
fn extract_stream_output(return_type: &ReturnType) -> (proc_macro2::TokenStream, bool) {
    let ty = match return_type {
        ReturnType::Type(_, ty) => ty.as_ref(),
        _ => panic!("subscribe function must have a stream return type"),
    };

    // Recursively find `Stream<Item = T>` inside impl Trait, TraitObject, or nested generics
    fn find_stream_item<'a>(ty: &'a Type) -> Option<&'a syn::Type> {
        match ty {
            Type::ImplTrait(impl_trait) => {
                for bound in &impl_trait.bounds {
                    if let syn::TypeParamBound::Trait(trait_bound) = bound {
                        if let Some(item) = item_from_trait_bound(trait_bound) {
                            return Some(item);
                        }
                    }
                }
                None
            }
            // Recurse into generic type arguments (e.g. Pin<Box<dyn ...>>)
            Type::Path(TypePath { path, .. }) => {
                for seg in &path.segments {
                    if let PathArguments::AngleBracketed(angled) = &seg.arguments {
                        for arg in &angled.args {
                            if let GenericArgument::Type(inner_ty) = arg {
                                if let Some(item) = find_stream_item(inner_ty) {
                                    return Some(item);
                                }
                            }
                        }
                    }
                }
                None
            }
            // dyn Stream<Item = T> + Send
            Type::TraitObject(trait_obj) => {
                for bound in &trait_obj.bounds {
                    if let syn::TypeParamBound::Trait(trait_bound) = bound {
                        if let Some(item) = item_from_trait_bound(trait_bound) {
                            return Some(item);
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn item_from_trait_bound<'a>(trait_bound: &'a syn::TraitBound) -> Option<&'a syn::Type> {
        let last_seg = trait_bound.path.segments.last()?;
        if let PathArguments::AngleBracketed(angled) = &last_seg.arguments {
            for arg in &angled.args {
                if let GenericArgument::AssocType(assoc) = arg {
                    if assoc.ident == "Item" {
                        return Some(&assoc.ty);
                    }
                }
            }
        }
        None
    }

    let item_ty = find_stream_item(ty)
        .unwrap_or_else(|| panic!("could not find Stream<Item = T> in return type"));

    // Check if item is Result<Output, E>
    if let Type::Path(TypePath { path, .. }) = item_ty {
        if let Some(last_seg) = path.segments.last() {
            if last_seg.ident == "Result" {
                if let PathArguments::AngleBracketed(args) = &last_seg.arguments {
                    if let Some(GenericArgument::Type(first)) = args.args.first() {
                        return (quote! { #first }, true);
                    }
                }
            }
        }
    }

    // Non-Result item: Output = T
    (quote! { #item_ty }, false)
}

pub(crate) fn rpc_subscribe_impl(attr: TokenStream, item: TokenStream) -> TokenStream {
    let input_fn = parse_macro_input!(item as ItemFn);
    let fn_name = &input_fn.sig.ident;
    let fn_vis = &input_fn.vis;
    let impl_fn_name = syn::Ident::new(&format!("{}_impl", fn_name), fn_name.span());
    let mut impl_fn = input_fn.clone();
    impl_fn.sig.ident = impl_fn_name.clone();

    // Parse attribute
    let sub_attr: RpcSubscribeAttr = parse_macro_input!(attr as RpcSubscribeAttr);
    let method_str = sub_attr.method.as_deref().unwrap_or("get");
    let path_str = sub_attr.path.clone().unwrap_or_else(|| {
        let name = sub_attr.name.clone().unwrap_or_else(|| fn_name.to_string());
        match &sub_attr.namespace {
            Some(ns) if !ns.is_empty() => format!("{ns}/{name}"),
            _ => name,
        }
    });
    let path_val = path_str.as_str();
    let http_method = if method_str == "post" { "POST" } else { "GET" };

    // --- Classify parameters: special extractors vs wire input ---
    let params: Vec<&FnArg> = impl_fn.sig.inputs.iter().collect();
    let classified: Vec<(&FnArg, ParamKind)> =
        params.iter().copied().map(|p| (p, classify(p))).collect();

    let ctx_ty: proc_macro2::TokenStream = classified
        .iter()
        .find_map(|(arg, kind)| match kind {
            ParamKind::Ctx => {
                if let FnArg::Typed(pat) = arg {
                    if let Type::Reference(r) = &*pat.ty {
                        let elem = &r.elem;
                        return Some(quote! { #elem });
                    }
                }
                None
            }
            _ => None,
        })
        .unwrap_or_else(|| quote! { crate::__FnrpcCtx });
    let has_ctx = classified.iter().any(|(_, k)| {
        matches!(
            k,
            ParamKind::Ctx | ParamKind::StateRef(_) | ParamKind::StateOwn(_)
        )
    });

    let input_params: Vec<&FnArg> = classified
        .iter()
        .filter(|(_, k)| matches!(k, ParamKind::Input))
        .map(|(p, _)| *p)
        .collect();
    let extractor_stmts = extractor_bindings(classified.iter().map(|(p, k)| {
        (
            *p,
            match k {
                ParamKind::Ctx => ParamKind::Ctx,
                ParamKind::StateRef(t) => ParamKind::StateRef(t.clone()),
                ParamKind::StateOwn(t) => ParamKind::StateOwn(t.clone()),
                ParamKind::Input => ParamKind::Input,
            },
        )
    }));

    // --- Build call expression (not async — subscribe exec is sync) ---
    let call_args: Vec<proc_macro2::TokenStream> = classified
        .iter()
        .map(|(p, _)| {
            let pat = match p {
                FnArg::Typed(p) => p,
                FnArg::Receiver(_) => unreachable!(),
            };
            let name = &pat.pat;
            quote! { #name }
        })
        .collect();
    let call = quote! { #impl_fn_name(#(#call_args),*) };
    let call = if input_params.len() > 1 {
        let destructure: Vec<_> = (0..input_params.len())
            .map(|i| {
                let name = match input_params[i] {
                    FnArg::Typed(p) => &p.pat,
                    FnArg::Receiver(_) => unreachable!(),
                };
                let idx = syn::Index::from(i);
                quote! { let #name = input.#idx; }
            })
            .collect();
        quote! { { #(#extractor_stmts)* #(#destructure)* #call } }
    } else if input_params.len() == 1 {
        let name = match input_params[0] {
            FnArg::Typed(p) => &p.pat,
            FnArg::Receiver(_) => unreachable!(),
        };
        quote! { { #(#extractor_stmts)* let #name = input; #call } }
    } else {
        quote! { { #(#extractor_stmts)* #call } }
    };

    let inputs = &impl_fn.sig.inputs;
    let output = &impl_fn.sig.output;
    let generics = &impl_fn.sig.generics;

    // --- Extract input type (tuple-ize multiple params) ---
    let input_ty: proc_macro2::TokenStream = if input_params.is_empty() {
        quote! { () }
    } else if input_params.len() == 1 {
        match input_params[0] {
            FnArg::Typed(pat_type) => {
                let ty = &pat_type.ty;
                quote! { #ty }
            }
            _ => panic!("parameter must be typed"),
        }
    } else {
        let types: Vec<_> = input_params
            .iter()
            .copied()
            .map(|arg| match arg {
                FnArg::Typed(pat_type) => &pat_type.ty,
                _ => panic!("parameter must be typed"),
            })
            .collect();
        quote! { (#(#types,)*) }
    };

    // --- Extract output type from stream item ---
    let (output_ty, is_result_item) = extract_stream_output(&input_fn.sig.output);

    // --- Build exec body ---
    let exec_body = if is_result_item {
        quote! {
            Box::pin({
                use ::futures::StreamExt;
                #call.map(|__item| __item.map_err(|__e: _| fnrpc::error::RpcErr::internal(__e.to_string())))
            })
        }
    } else {
        quote! {
            Box::pin({
                use ::futures::StreamExt;
                #call.map(|__item| Ok(__item))
            })
        }
    };

    // Hidden token name (see func.rs for rationale).
    let token_ident = syn::Ident::new(&format!("__fnrpc_token_{}", fn_name), fn_name.span());
    let struct_name = &token_ident;
    // let _path_val = path_str.clone();
    let reg_ident = syn::Ident::new(
        &format!("__fnrpc_registration_sub_{}", fn_name),
        fn_name.span(),
    );
    let reg_fn_ident =
        syn::Ident::new(&format!("__fnrpc_register_sub_{}", fn_name), fn_name.span());

    let registration = quote! {
        fn #reg_fn_ident(builder: &mut dyn ::std::any::Any) {
            let builder = builder
                .downcast_mut::<fnrpc::router::RpcRouterBuilder<#ctx_ty>>()
                .expect("fnrpc: inventory registration Ctx mismatch");
            builder.register_subscribe_in_place(#struct_name);
        }

        #[allow(non_upper_case_globals)]
        const #reg_ident: fnrpc::registry::RpcRegistration =
            fnrpc::registry::RpcRegistration::new(
                stringify!(#fn_name),
                "subscribe",
                #http_method,
                ::std::stringify!(#input_ty),
                ::std::stringify!(#output_ty),
                ::std::any::TypeId::of::<#ctx_ty>,
                #reg_fn_ident,
            );

        fnrpc::inventory_submit! { #reg_ident }
    };

    let all_names: Vec<_> = params
        .iter()
        .map(|p| match p {
            FnArg::Typed(p) => &p.pat,
            FnArg::Receiver(_) => unreachable!(),
        })
        .collect();
    let server_call = quote! { #impl_fn_name(#(#all_names),*) };
    let client_bind = if all_names.len() == 1 {
        let n = all_names[0];
        quote! { let input = #n; }
    } else if all_names.is_empty() {
        quote! { let input = (); }
    } else {
        quote! { let input = (#(#all_names,)*); }
    };
    let wrapper = quote! {
        #[allow(clippy::unused_async)]
        #fn_vis fn #fn_name #generics (#inputs) #output {
            #[cfg(feature = "fnrpc-server")]
            { #server_call }

            #[cfg(not(feature = "fnrpc-server"))]
            { #client_bind __fnrpc_client_call(stringify!(#fn_name), "POST", input) }
        }
    };

    let expanded = if has_ctx {
        quote! {
            #impl_fn

            #[allow(non_camel_case_types, dead_code)]
            #[cfg(feature = "fnrpc-server")]
            #fn_vis struct #struct_name;

            #[cfg(feature = "fnrpc-server")]
            impl fnrpc::handler::RpcSubscribe<#ctx_ty> for #struct_name {
                type Input = #input_ty;
                type Output = #output_ty;
                const KEY: &'static str = #path_val;
                const METHOD: &'static str = #http_method;

                fn exec(
                    ctx: &#ctx_ty,
                    input: Self::Input,
                ) -> std::pin::Pin<Box<dyn ::futures::Stream<Item = Result<Self::Output, fnrpc::error::RpcErr>> + Send + 'static>> {
                    #exec_body
                }
            }

            #wrapper
            #[cfg(feature = "fnrpc-server")]
            #registration
        }
    } else {
        quote! {
            #impl_fn

            #[allow(non_camel_case_types, dead_code)]
            #[cfg(feature = "fnrpc-server")]
            #fn_vis struct #struct_name;

            #[cfg(feature = "fnrpc-server")]
            impl<T: Send + Sync + 'static> fnrpc::handler::RpcSubscribe<T> for #struct_name {
                type Input = #input_ty;
                type Output = #output_ty;
                const KEY: &'static str = #path_val;
                const METHOD: &'static str = #http_method;

                fn exec(
                    _ctx: &T,
                    input: Self::Input,
                ) -> std::pin::Pin<Box<dyn ::futures::Stream<Item = Result<Self::Output, fnrpc::error::RpcErr>> + Send + 'static>> {
                    #exec_body
                }
            }

            #[cfg(feature = "fnrpc-server")]
            fn #reg_fn_ident(builder: &mut dyn ::std::any::Any) {
                let builder = builder
                    .downcast_mut::<fnrpc::router::RpcRouterBuilder<crate::__FnrpcCtx>>()
                    .expect("fnrpc: inventory registration Ctx mismatch");
                builder.register_subscribe_in_place(#struct_name);
            }

            #[cfg(feature = "fnrpc-server")]
            #[allow(non_upper_case_globals)]
            const #reg_ident: fnrpc::registry::RpcRegistration =
                fnrpc::registry::RpcRegistration::new(
                    stringify!(#fn_name),
                    "subscribe",
                    #http_method,
                    ::std::stringify!(#input_ty),
                    ::std::stringify!(#output_ty),
                    ::std::any::TypeId::of::<crate::__FnrpcCtx>,
                    #reg_fn_ident,
                );

            #[cfg(feature = "fnrpc-server")]
            fnrpc::inventory_submit! { #reg_ident }

            #wrapper
        }
    };

    expanded.into()
}
