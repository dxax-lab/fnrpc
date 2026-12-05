use proc_macro::TokenStream;
use quote::quote;
use syn::{
    FnArg, GenericArgument, ItemFn, LitStr, PathArguments, ReturnType, Type, TypeReference,
    parse::Parse, parse::ParseStream, parse_macro_input,
};

struct RpcFnAttr {
    method: Option<String>,
    path: Option<String>,
}

impl Parse for RpcFnAttr {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut method = None;
        let mut path = None;

        if !input.is_empty() {
            method = Some(input.parse::<LitStr>()?.value());
            if input.peek(syn::Token![,]) {
                let _: syn::Token![,] = input.parse()?;
                path = Some(input.parse::<LitStr>()?.value());
            }
        }

        Ok(RpcFnAttr { method, path })
    }
}

/// Check if `E` in `Result<T, E>` is `RpcErr`.
fn is_rpc_err_type(arg: &syn::GenericArgument) -> bool {
    if let syn::GenericArgument::Type(syn::Type::Path(type_path)) = arg {
        if let Some(seg) = type_path.path.segments.last() {
            return seg.ident == "RpcErr";
        }
    }
    false
}

pub(crate) fn rpc_fn_impl(kind: &str, attr: TokenStream, item: TokenStream) -> TokenStream {
    let input_fn = parse_macro_input!(item as ItemFn);
    let fn_name = &input_fn.sig.ident;
    let fn_vis = &input_fn.vis;
    let impl_fn_name = syn::Ident::new(&format!("{}_impl", fn_name), fn_name.span());
    let mut impl_fn = input_fn.clone();
    impl_fn.sig.ident = impl_fn_name.clone();

    // Parse attribute
    let rpc_attr: RpcFnAttr = parse_macro_input!(attr as RpcFnAttr);
    let method_str = rpc_attr.method.unwrap_or_else(|| match kind {
        "mutate" => "post".to_string(),
        _ => "get".to_string(),
    });
    let path_str = rpc_attr.path.unwrap_or_else(|| fn_name.to_string());

    // --- Analyse parameters: infer Ctx from first param type ---
    let params: Vec<&FnArg> = impl_fn.sig.inputs.iter().collect();

    let (has_ctx, ctx_ty) = if let Some(FnArg::Typed(pat)) = params.first() {
        if let Type::Reference(TypeReference { elem, .. }) = pat.ty.as_ref() {
            (true, quote! { #elem })
        } else {
            (false, quote! { () })
        }
    } else {
        (false, quote! { () })
    };

    // Collect non-context parameters
    let input_params: Vec<&FnArg> = if has_ctx {
        params.iter().copied().skip(1).collect()
    } else {
        params.iter().copied().collect()
    };

    // --- Extract output type (auto-wrap non-Result in Ok) ---
    let (output_ty, is_result_return, is_rpc_err) = match &input_fn.sig.output {
        ReturnType::Type(_, ty) => {
            if let Type::Path(type_path) = ty.as_ref() {
                let last_seg = type_path.path.segments.last().unwrap();
                if last_seg.ident == "Result" {
                    if let PathArguments::AngleBracketed(args) = &last_seg.arguments {
                        match args.args.first().unwrap() {
                            GenericArgument::Type(t) => {
                                let is_rpc_err =
                                    args.args.len() > 1 && is_rpc_err_type(&args.args[1]);
                                (quote! { #t }, true, is_rpc_err)
                            }
                            _ => panic!("expected type in Result<T, E>"),
                        }
                    } else {
                        panic!("expected Result<T, E>");
                    }
                } else {
                    (quote! { #ty }, false, false)
                }
            } else {
                (quote! { #ty }, false, false)
            }
        }
        ReturnType::Default => panic!("function must have a return type"),
    };

    let is_async = input_fn.sig.asyncness.is_some();

    // --- Build the call expression to the renamed impl function ---
    let call = if input_params.is_empty() {
        if has_ctx {
            quote! { #impl_fn_name(ctx) }
        } else {
            quote! { #impl_fn_name() }
        }
    } else if input_params.len() == 1 {
        if has_ctx {
            quote! { #impl_fn_name(ctx, input) }
        } else {
            quote! { #impl_fn_name(input) }
        }
    } else {
        let destructure: Vec<_> = (0..input_params.len())
            .map(|i| {
                let idx = syn::Index::from(i);
                quote! { input.#idx }
            })
            .collect();
        if has_ctx {
            quote! { #impl_fn_name(ctx, #(#destructure),*) }
        } else {
            quote! { #impl_fn_name(#(#destructure),*) }
        }
    };

    // For async functions, the call returns a future that needs to be awaited
    let call_expr = if is_async {
        quote! { #call.await }
    } else {
        call
    };

    let exec_body = if is_result_return {
        if is_rpc_err {
            quote! { #call_expr }
        } else {
            quote! {
                match #call_expr {
                    Ok(val) => Ok(val),
                    Err(e) => Err(fnrpc::error::RpcErr::internal(e.to_string())),
                }
            }
        }
    } else {
        quote! { Ok(#call_expr) }
    };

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

    let struct_name = fn_name.clone();
    let path_val = path_str.clone();
    // Unique identifiers for the compile-time inventory submission.
    let reg_ident = syn::Ident::new(&format!("__fnrpc_registration_{}", fn_name), fn_name.span());
    let reg_fn_ident = syn::Ident::new(&format!("__fnrpc_register_{}", fn_name), fn_name.span());

    let method_upper = method_str.to_uppercase();
    // Registration code is generated in both branches. The register fn
    // downcasts to the handler's concrete Ctx type (known from the signature
    // at macro-expansion time), so no runtime state lookup is needed.
    let registration = quote! {
        fn #reg_fn_ident(builder: &mut dyn ::std::any::Any) {
            let builder = builder
                .downcast_mut::<fnrpc::router::RpcRouterBuilder<#ctx_ty>>()
                .expect("fnrpc: inventory registration Ctx mismatch");
            builder.register_fn_in_place(#struct_name);
        }

        #[allow(non_upper_case_globals)]
        const #reg_ident: fnrpc::registry::RpcRegistration =
            fnrpc::registry::RpcRegistration::new(
                #path_val,
                #kind,
                #method_upper,
                ::std::stringify!(#input_ty),
                ::std::stringify!(#output_ty),
                ::std::any::TypeId::of::<#ctx_ty>,
                #reg_fn_ident,
                false,
            );

        fnrpc::inventory_submit! { #reg_ident }
    };

    let expanded = if has_ctx {
        quote! {
            #impl_fn

            #[allow(non_camel_case_types, dead_code)]
            #fn_vis struct #struct_name;

            impl fnrpc::handler::RpcFn<#ctx_ty> for #struct_name {
                type Input = #input_ty;
                type Output = #output_ty;
                const KEY: &'static str = #path_val;
                const KIND: &'static str = #kind;
                const METHOD: &'static str = #method_upper;

                fn exec(
                    ctx: &#ctx_ty,
                    input: Self::Input,
                ) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<Self::Output, fnrpc::error::RpcErr>> + Send + '_>> {
                    Box::pin(async move { #exec_body })
                }
            }

            #registration
        }
    } else {
        quote! {
            #impl_fn

            #[allow(non_camel_case_types, dead_code)]
            #fn_vis struct #struct_name;

            impl<T: Send + Sync + 'static> fnrpc::handler::RpcFn<T> for #struct_name {
                type Input = #input_ty;
                type Output = #output_ty;
                const KEY: &'static str = #path_val;
                const KIND: &'static str = #kind;
                const METHOD: &'static str = #method_upper;

                fn exec(
                    _ctx: &T,
                    input: Self::Input,
                ) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<Self::Output, fnrpc::error::RpcErr>> + Send + '_>> {
                    Box::pin(async move { #exec_body })
                }
            }

            // No-ctx handler: registered into unit-context routers.
            // For custom-Ctx routers these can still be added explicitly
            // with `route_fn` (their blanket impl works for any Ctx).
            fn #reg_fn_ident(builder: &mut dyn ::std::any::Any) {
                let builder = builder
                    .downcast_mut::<fnrpc::router::RpcRouterBuilder<()>>()
                    .expect("fnrpc: no-ctx inventory registration into unit router");
                builder.register_fn_in_place(#struct_name);
            }

            #[allow(non_upper_case_globals)]
            const #reg_ident: fnrpc::registry::RpcRegistration =
                fnrpc::registry::RpcRegistration::new(
                    #path_val,
                    #kind,
                    #method_upper,
                    ::std::stringify!(#input_ty),
                    ::std::stringify!(#output_ty),
                    ::std::any::TypeId::of::<()>,
                    #reg_fn_ident,
                    true,
                );

            fnrpc::inventory_submit! { #reg_ident }
        }
    };

    expanded.into()
}
