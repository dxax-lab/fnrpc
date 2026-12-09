use crate::params::{ParamKind, classify, extractor_bindings};
use proc_macro::TokenStream;
use quote::quote;
use syn::{
    FnArg, GenericArgument, ItemFn, LitStr, PathArguments, ReturnType, Type, parse::Parse,
    parse::ParseStream, parse_macro_input,
};

struct RpcFnAttr {
    method: Option<String>,
    path: Option<String>,
    description: Option<String>,
    is_tool: bool,
    /// `extract(name: Type, ...)` — context extractors declared in the
    /// attribute instead of the handler signature. Injected by the macro
    /// as extra parameters bound from `BorrowState<T>` at compile time.
    /// (name, type, clone?) — clone=true injects an owned T, else a &T borrow.
    extract: Vec<(syn::Ident, Type, bool)>,
}

impl Parse for RpcFnAttr {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut method = None;
        let mut path = None;
        let mut description = None;
        let mut is_tool = false;
        let mut extract = Vec::new();

        // Optional named arguments: `method = "..."`, `path = "..."`.
        // Also accept the legacy positional form: method, then path.
        while !input.is_empty() {
            if input.peek(syn::Ident)
                && input
                    .fork()
                    .parse::<syn::Ident>()
                    .map(|i| i == "tool")
                    .unwrap_or(false)
            {
                let _: syn::Ident = input.parse()?;
                is_tool = true;
            } else if input.peek(syn::Ident)
                && input
                    .fork()
                    .parse::<syn::Ident>()
                    .map(|i| i == "method" || i == "path" || i == "description" || i == "tool")
                    .unwrap_or(false)
            {
                let key: syn::Ident = input.parse()?;
                input.parse::<syn::Token![=]>()?;
                let val = input.parse::<LitStr>()?.value();
                if key == "method" {
                    method = Some(val);
                } else if key == "description" {
                    description = Some(val);
                } else if key == "tool" {
                    is_tool = val == "true";
                } else {
                    path = Some(val);
                }
            } else if input.peek(LitStr) && method.is_none() && path.is_none() {
                // Legacy positional form: first string is method.
                method = Some(input.parse::<LitStr>()?.value());
                if input.peek(syn::Token![,]) && input.peek2(LitStr) {
                    let _: syn::Token![,] = input.parse()?;
                    path = Some(input.parse::<LitStr>()?.value());
                }
            } else {
                break;
            }
            if input.peek(syn::Token![,]) {
                let _: syn::Token![,] = input.parse()?;
            } else {
                break;
            }
        }

        // Optional `extract(name: Type, ...)`.
        if input.peek(syn::Ident) && input.fork().parse::<syn::Ident>()?.to_string() == "extract" {
            let _: syn::Ident = input.parse()?;
            let content;
            syn::parenthesized!(content in input);
            while !content.is_empty() {
                let name: syn::Ident = content.parse()?;
                let _: syn::Token![:] = content.parse()?;
                // Optional `clone` keyword before the type.
                let clone = if content.peek(syn::Ident)
                    && content.fork().parse::<syn::Ident>()?.to_string() == "clone"
                {
                    let _: syn::Ident = content.parse()?;
                    true
                } else {
                    false
                };
                let ty: Type = content.parse()?;
                extract.push((name, ty, clone));
                if content.peek(syn::Token![,]) {
                    let _: syn::Token![,] = content.parse()?;
                }
            }
        }

        Ok(RpcFnAttr {
            method,
            path,
            description,
            is_tool,
            extract,
        })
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

pub(crate) fn rpc_fn_impl(attr: TokenStream, item: TokenStream) -> TokenStream {
    let input_fn = parse_macro_input!(item as ItemFn);
    let fn_name = &input_fn.sig.ident;
    let fn_vis = &input_fn.vis;
    let impl_fn_name = syn::Ident::new(&format!("{}_impl", fn_name), fn_name.span());
    let mut impl_fn = input_fn.clone();
    impl_fn.sig.ident = impl_fn_name.clone();

    // Parse attribute
    let rpc_attr: RpcFnAttr = parse_macro_input!(attr as RpcFnAttr);
    let description_lit = match rpc_attr.description.as_ref() {
        Some(d) => {
            let lit = syn::LitStr::new(d, fn_name.span());
            quote! { Some(#lit) }
        }
        None => quote! { None },
    };
    let is_tool_lit = if rpc_attr.is_tool {
        quote! { true }
    } else {
        quote! { false }
    };
    let method_str = rpc_attr.method.unwrap_or_else(|| "post".to_string());
    let path_str = rpc_attr.path.unwrap_or_else(|| fn_name.to_string());

    // Attribute-declared extractors: names listed in `extract(...)` are
    // bound from ctx (via BorrowState<T>) instead of the wire input. The
    // user's function signature stays unchanged.
    let attr_extract = rpc_attr.extract;
    let attr_extract_names: Vec<&syn::Ident> = attr_extract.iter().map(|(n, _, _)| n).collect();

    // --- Classify parameters: special extractors vs wire input ---
    let params: Vec<&FnArg> = impl_fn.sig.inputs.iter().collect();
    let mut classified: Vec<(&FnArg, ParamKind)> = params
        .iter()
        .copied()
        .map(|p| {
            // A param named in `extract(name: T)` is a context extractor.
            if let FnArg::Typed(pat) = p {
                if let syn::Pat::Ident(pat_ident) = &*pat.pat {
                    if let Some((_, ty, _)) =
                        attr_extract.iter().find(|(n, _, _)| n == &pat_ident.ident)
                    {
                        return (p, ParamKind::StateRef(Box::new(ty.clone())));
                    }
                }
            }
            (p, classify(p))
        })
        .collect();

    // Context type comes from any `&Ctx` extractor (not necessarily the first
    // parameter), or the global alias when the handler omits it.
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

    // Input params are all non-special parameters, in original order.
    let input_params: Vec<&FnArg> = classified
        .iter()
        .filter(|(_, k)| matches!(k, ParamKind::Input))
        .map(|(p, _)| *p)
        .collect();
    // Binding statements for extractor params (&Ctx, StateRef, StateOwn).
    // Normal extractor params (pattern may be `StateRef(x)` etc.).
    let mut extractor_stmts = extractor_bindings(classified.iter().filter_map(|(p, k)| {
        // Attribute extractors get their own binding below so we can
        // destructure into the user's plain identifier pattern.
        if let FnArg::Typed(pat) = p {
            if let syn::Pat::Ident(pat_ident) = &*pat.pat {
                if attr_extract_names.contains(&&pat_ident.ident) {
                    return None;
                }
            }
        }
        Some((
            *p,
            match k {
                ParamKind::Ctx => ParamKind::Ctx,
                ParamKind::StateRef(t) => ParamKind::StateRef(t.clone()),
                ParamKind::StateOwn(t) => ParamKind::StateOwn(t.clone()),
                ParamKind::Input => ParamKind::Input,
            },
        ))
    }));
    // Attribute-declared extractors: destructure StateRef into the user's
    // plain identifier so the handler sees the borrowed value directly.
    for (name, ty, clone) in &attr_extract {
        if *clone {
            extractor_stmts.push(quote! {
                let ::fnrpc::state::StateOwn(#name) =
                    ::fnrpc::state::state_owned::<_, #ty>(ctx);
            });
        } else {
            extractor_stmts.push(quote! {
                let ::fnrpc::state::StateRef(#name) =
                    ::fnrpc::state::state_ref::<_, #ty>(ctx);
            });
        }
    }

    // --- Extract output type (auto-wrap non-Result in Ok) ---
    let (output_ty, is_result_return, is_rpc_err, _err_ty_opt) = match &input_fn.sig.output {
        ReturnType::Type(_, ty) => {
            if let Type::Path(type_path) = ty.as_ref() {
                let last_seg = type_path.path.segments.last().unwrap();
                if last_seg.ident == "Result" {
                    if let PathArguments::AngleBracketed(args) = &last_seg.arguments {
                        match args.args.first().unwrap() {
                            GenericArgument::Type(t) => {
                                let is_rpc_err =
                                    args.args.len() > 1 && is_rpc_err_type(&args.args[1]);
                                let err_ty = args.args.get(1);
                                (quote! { #t }, true, is_rpc_err, err_ty.cloned())
                            }
                            _ => panic!("expected type in Result<T, E>"),
                        }
                    } else {
                        panic!("expected Result<T, E>");
                    }
                } else {
                    (quote! { #ty }, false, false, None)
                }
            } else {
                (quote! { #ty }, false, false, None)
            }
        }
        ReturnType::Default => panic!("function must have a return type"),
    };

    let is_async = input_fn.sig.asyncness.is_some();
    let async_kw = if is_async {
        quote! { async }
    } else {
        quote! {}
    };
    let generics = &input_fn.sig.generics;
    let inputs = &input_fn.sig.inputs;
    let output = &input_fn.sig.output;

    // Client-side wrapper excludes ctx/extractor params: they are server-only.
    // The wire input is built from `input_params` alone.
    let client_inputs: syn::punctuated::Punctuated<syn::FnArg, syn::Token![,]> = input_params
        .iter()
        .map(|p| (*p).clone())
        .collect();

    // --- Build the call expression to the renamed impl function ---
    // Rebuild the call: pass original params in order. Extractor params are
    // bound first; input params are read from the tuple `input`.
    // All params are referenced by their original names in the call;
    // extractor names are bound by extractor_stmts, input names are bound
    // by the destructure statements below.
    let mut call_args: Vec<proc_macro2::TokenStream> = classified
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
    // Bind extractors before the call; destructure a multi-param input once.
    let call = if input_params.len() > 1 {
        let destructure: Vec<_> = input_params
            .iter()
            .map(|p| {
                let name = match p {
                    FnArg::Typed(p) => &p.pat,
                    FnArg::Receiver(_) => unreachable!(),
                };
                quote! { let #name = input.#name; }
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
            quote! {{
                fn __convert<E: fnrpc::error::RpcError>(e: E) -> fnrpc::error::RpcErr {
                    e.into_rpc_err()
                }
                match #call_expr {
                    Ok(val) => Ok(val),
                    Err(e) => Err(__convert(e)),
                }
            }}
        }
    } else {
        quote! { Ok(#call_expr) }
    };

    // Generated input struct name for multi-parameter handlers.
    let input_struct_name = syn::Ident::new(&format!("__fnrpc_{}_input", fn_name), fn_name.span());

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
        // Multi-parameter handlers get a generated named struct so parameter
        // names survive into the wire format, JSON Schema, and CLI flags.
        quote! { #input_struct_name }
    };

    // Hidden token name: a unit struct named `greet` would collide with
    // the generated `fn greet` wrapper (value namespace). Keep it private
    // and internal; the router/inventory use this name.
    let token_ident = syn::Ident::new(&format!("__fnrpc_{}_struct", fn_name), fn_name.span());
    let struct_name = &token_ident;
    let path_val = path_str.clone();
    // Unique identifiers for the compile-time inventory submission.
    let reg_ident = syn::Ident::new(&format!("__fnrpc_registration_{}", fn_name), fn_name.span());
    let reg_fn_ident = syn::Ident::new(&format!("__fnrpc_register_{}", fn_name), fn_name.span());

    let method_upper = method_str.to_uppercase();
    // Select the client entry at expansion time: the declaration fixes both
    // wire placement and whether the function returns Result<T, E>.
    // For Result-returning procedures we use the dedicated entry that rebuilds
    // `Result<T, E>` from the wire (bare T / RpcErr envelope), so the caller gets
    // the same return type as the server-side function.
    let client_entry: syn::Expr = if is_result_return {
        let err_ty = _err_ty_opt.clone().unwrap_or_else(|| syn::parse_quote! { fnrpc::error::RpcErr });
        if method_upper == "GET" {
            syn::parse_quote! { fnrpc::client::__fnrpc_client_call_result_query::<_, #err_ty>(#path_val, input) }
        } else {
            syn::parse_quote! { fnrpc::client::__fnrpc_client_call_result_body::<_, #err_ty>(#path_val, input) }
        }
    } else if method_upper == "GET" {
        syn::parse_quote! { fnrpc::client::__fnrpc_client_call_query(#path_val, input) }
    } else {
        syn::parse_quote! { fnrpc::client::__fnrpc_client_call_body(#path_val, input) }
    };
    // Registration code is generated in both branches. The register fn
    // downcasts to the handler's concrete Ctx type (known from the signature
    // at macro-expansion time), so no runtime state lookup is needed.
    // Custom typed error: register with E so contract-gen emits `error: E`.
    // RpcErr / plain returns keep the framework error channel.
    let reg_call = if !is_rpc_err && is_result_return {
        let e = _err_ty_opt
            .as_ref()
            .expect("Result must have an error type");
        quote! { builder.register_fn_typed::<_, #e>(#struct_name); }
    } else {
        quote! { builder.register_fn_in_place(#struct_name); }
    };

    let registration = quote! {
        #[cfg(feature = "fnrpc-server")]
        fn #reg_fn_ident(builder: &mut dyn ::std::any::Any) {
            let builder = builder
                .downcast_mut::<fnrpc::router::RpcRouterBuilder<#ctx_ty, crate::__FnrpcCodec>>()
                .expect("fnrpc: inventory registration Ctx mismatch");
            #reg_call
        }

        #[cfg(feature = "fnrpc-server")]
        #[allow(non_upper_case_globals)]
        const #reg_ident: fnrpc::registry::RpcRegistration =
            fnrpc::registry::RpcRegistration::new(
                #path_val,
                "rpc",
                #method_upper,
                ::std::stringify!(#input_ty),
                ::std::stringify!(#output_ty),
                ::std::any::TypeId::of::<#ctx_ty>,
                #reg_fn_ident,
                #description_lit,
                #is_tool_lit,
            );

        #[cfg(feature = "fnrpc-server")]
        fnrpc::inventory_submit! { #reg_ident }
    };

    // Same-named wrapper: server calls the original body; client delegates
    // to the client crate's explicit codec+transport entry point.
    let all_names: Vec<_> = params
        .iter()
        .map(|p| match p {
            FnArg::Typed(p) => &p.pat,
            FnArg::Receiver(_) => unreachable!(),
        })
        .collect();
    let server_call = quote! { #impl_fn_name(#(#all_names),*) };
    let server_body = if is_async {
        quote! { #server_call.await }
    } else {
        server_call
    };
    let input_names: Vec<_> = input_params
        .iter()
        .map(|p| match p {
            FnArg::Typed(pat) => &pat.pat,
            FnArg::Receiver(_) => unreachable!(),
        })
        .collect();
    let client_bind = if input_names.len() == 1 {
        let n = input_names[0];
        quote! { let input = #n; }
    } else if input_names.is_empty() {
        quote! { let input = (); }
    } else {
        quote! { let input = #input_struct_name { #(#input_names,)* }; }
    };
    // Two cfg-exclusive wrappers so each build gets the right signature:
    // server takes the full params (incl. ctx) and calls the original body;
    // client takes only wire-input params and delegates to the transport.
    let wrapper = quote! {
        #[cfg(feature = "fnrpc-server")]
        #fn_vis #async_kw fn #fn_name #generics (#inputs) #output {
            #server_body
        }

        #[cfg(not(feature = "fnrpc-server"))]
        #fn_vis #async_kw fn #fn_name #generics (#client_inputs) #output {
            #client_bind #client_entry.await
        }
    };

    let error_reflect = if let Some(e) = _err_ty_opt.as_ref() {
        if !is_rpc_err {
            quote! {
                <#e as fnrpc_contract::specta::Type>::definition(types);
            }
        } else {
            quote! {}
        }
    } else {
        quote! {}
    };
    let error_ref_stmt = if let Some(e) = _err_ty_opt.as_ref() {
        if !is_rpc_err {
            quote! {
                let error_dt = <#e as Type>::definition(&mut scratch);
                let error_ref = Some(fnrpc_contract::resolve_registered_ref(&error_dt, types));
            }
        } else {
            quote! { let error_ref: Option<String> = None; }
        }
    } else {
        quote! { let error_ref: Option<String> = None; }
    };
    // Contract reflection: emitted only when the user crate opts into
    // `fnrpc-contract`. Keeps specta out of all other builds.
    let contract_reflection = quote! {
        #[cfg(feature = "fnrpc-contract")]
        inventory::submit! {
            fnrpc_contract::reflect::ContractReflection {
                key: #path_val,
                register_input: |types: &mut fnrpc_contract::specta::Types| {
                    <#input_ty as fnrpc_contract::specta::Type>::definition(types);
                },
                register: |types: &mut fnrpc_contract::specta::Types| {
                    use fnrpc_contract::specta::Type;
                    <#input_ty as Type>::definition(types);
                    <#output_ty as Type>::definition(types);
                    #error_reflect
                },
                refs: |types: &fnrpc_contract::specta::Types| {
                    use fnrpc_contract::specta::Type;
                    let mut scratch = fnrpc_contract::specta::Types::default();
                    let input_dt = <#input_ty as Type>::definition(&mut scratch);
                    let output_dt = <#output_ty as Type>::definition(&mut scratch);
                    #error_ref_stmt
                    (
                        fnrpc_contract::TsTypeInfo {
                            ts_ref: fnrpc_contract::resolve_registered_ref(&input_dt, types),
                        },
                        fnrpc_contract::TsTypeInfo {
                            ts_ref: fnrpc_contract::resolve_registered_ref(&output_dt, types),
                        },
                        error_ref,
                    )
                },
            }
        }
    };

    // Generated input struct for multi-parameter handlers. Parameter names
    // are preserved as field names so they reach the wire format, TS contract,
    // and CLI flags. Single/zero-parameter handlers keep their original input.
    let generated_input_struct = if input_params.len() > 1 {
        let fields: Vec<_> = input_params
            .iter()
            .map(|p| match p {
                FnArg::Typed(pat) => {
                    let name = &pat.pat;
                    let ty = &pat.ty;
                    quote! { pub #name: #ty }
                }
                FnArg::Receiver(_) => unreachable!(),
            })
            .collect();
        quote! {
            #[cfg_attr(
                any(feature = "fnrpc-contract", feature = "bigint-schema"),
                derive(specta::Type)
            )]
            #[derive(serde::Serialize, serde::Deserialize)]
            #[allow(non_camel_case_types, dead_code, missing_docs)]
            #fn_vis struct #input_struct_name {
                #(#fields,)*
            }
        }
    } else {
        quote! {}
    };

    let expanded = if has_ctx {
        quote! {
            #impl_fn
            #generated_input_struct

            #[allow(non_camel_case_types, dead_code)]
            #fn_vis struct #struct_name;

            impl fnrpc::handler::RpcFn<#ctx_ty> for #struct_name {
                type Input = #input_ty;
                type Output = #output_ty;
                const KEY: &'static str = #path_val;
                const METHOD: &'static str = #method_upper;

                fn decode_input(bytes: &[u8], is_get: bool) -> Result<Self::Input, fnrpc::error::RpcErr> {
                    <crate::__FnrpcCodec as fnrpc::codec::CodecOps<Self::Input, Self::Output>>::decode_input(bytes, is_get)
                }
                fn encode_output(value: &Self::Output) -> Result<Vec<u8>, fnrpc::error::RpcErr> {
                    <crate::__FnrpcCodec as fnrpc::codec::CodecOps<Self::Input, Self::Output>>::encode_output(value)
                }

                fn call(
                    ctx: &#ctx_ty,
                    input: Self::Input,
                ) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<Self::Output, fnrpc::error::RpcErr>> + Send + '_>> {
                    Box::pin(async move { #exec_body })
                }
            }

            #wrapper
            #registration
            #contract_reflection
        }
    } else {
        quote! {
            #impl_fn
            #generated_input_struct

            #[allow(non_camel_case_types, dead_code)]
            #fn_vis struct #struct_name;

            impl<T: Send + Sync + 'static> fnrpc::handler::RpcFn<T> for #struct_name {
                type Input = #input_ty;
                type Output = #output_ty;
                const KEY: &'static str = #path_val;
                const METHOD: &'static str = #method_upper;

                fn decode_input(bytes: &[u8], is_get: bool) -> Result<Self::Input, fnrpc::error::RpcErr> {
                    <crate::__FnrpcCodec as fnrpc::codec::CodecOps<Self::Input, Self::Output>>::decode_input(bytes, is_get)
                }
                fn encode_output(value: &Self::Output) -> Result<Vec<u8>, fnrpc::error::RpcErr> {
                    <crate::__FnrpcCodec as fnrpc::codec::CodecOps<Self::Input, Self::Output>>::encode_output(value)
                }

                fn call(
                    ctx: &T,
                    input: Self::Input,
                ) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<Self::Output, fnrpc::error::RpcErr>> + Send + '_>> {
                    Box::pin(async move { #exec_body })
                }
            }

                // No-ctx handler: Ctx is the application-wide type declared
            // with `fnrpc::define_ctx!`. The register fn knows it here.
            #[cfg(feature = "fnrpc-server")]
            fn #reg_fn_ident(builder: &mut dyn ::std::any::Any) {
                let builder = builder
                    .downcast_mut::<fnrpc::router::RpcRouterBuilder<crate::__FnrpcCtx, crate::__FnrpcCodec>>()
                    .expect("fnrpc: inventory registration Ctx mismatch");
                #reg_call
            }

            #[cfg(feature = "fnrpc-server")]
            #[allow(non_upper_case_globals)]
            const #reg_ident: fnrpc::registry::RpcRegistration =
                fnrpc::registry::RpcRegistration::new(
                    #path_val,
                    "rpc",
                    #method_upper,
                    ::std::stringify!(#input_ty),
                    ::std::stringify!(#output_ty),
                    ::std::any::TypeId::of::<crate::__FnrpcCtx>,
                    #reg_fn_ident,
                        #description_lit,
                    #is_tool_lit,
                );

            #[cfg(feature = "fnrpc-server")]
            #[cfg(feature = "fnrpc-server")]
        fnrpc::inventory_submit! { #reg_ident }

            #wrapper
            #contract_reflection
        }
    };

    expanded.into()
}
