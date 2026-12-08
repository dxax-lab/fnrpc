//! `#[mcp_tool]` — mark a function as an MCP tool (in addition to whatever
//! else it is, e.g. an `#[rpc_query]`). Emits a registration into fnrpc-mcp's
//! own inventory registry; the function itself is emitted unchanged.
//!
//! ```ignore
//! #[fnrpc::rpc_query]
//! #[fnrpc_mcp::tool(description = "Echo text")]
//! async fn echo(ctx: &AppState, input: EchoInput) -> Result<String, EchoErr> { ... }
//! ```
//!
//! `description` is optional; tool roles are explicit, not inferred from
//! the presence of documentation.

use proc_macro::TokenStream;
use quote::quote;
use syn::{FnArg, ItemFn, LitStr, Type, parse_macro_input};

struct ToolAttr {
    name: Option<String>,
    description: Option<String>,
}

impl syn::parse::Parse for ToolAttr {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let mut name = None;
        let mut description = None;
        while !input.is_empty() {
            let key: syn::Ident = input.parse()?;
            input.parse::<syn::Token![=]>()?;
            let lit: LitStr = input.parse()?;
            match key.to_string().as_str() {
                "name" => name = Some(lit.value()),
                "description" => description = Some(lit.value()),
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown tool option: {other}"),
                    ));
                }
            }
            if input.peek(syn::Token![,]) {
                input.parse::<syn::Token![,]>()?;
            }
        }
        Ok(Self { name, description })
    }
}

pub fn mcp_tool_impl(attr: TokenStream, item: TokenStream) -> TokenStream {
    let attr = parse_macro_input!(attr as ToolAttr);
    let input_fn = parse_macro_input!(item as ItemFn);
    let fn_name = &input_fn.sig.ident;
    let key = attr.name.unwrap_or_else(|| fn_name.to_string());
    let description = match attr.description {
        Some(d) => {
            let lit = syn::LitStr::new(&d, fn_name.span());
            quote! { Some(#lit) }
        }
        None => quote! { None },
    };

    // Determine Ctx and input types from the handler signature.
    let mut input_ty: Option<Type> = None;
    let mut has_mcp_ctx = false;
    let ctx_ty: Option<Type> = input_fn.sig.inputs.iter().find_map(|arg| match arg {
        FnArg::Typed(p) => {
            if let Type::Reference(r) = p.ty.as_ref() {
                Some((*r.elem).clone())
            } else {
                None
            }
        }
        _ => None,
    });
    let ctx_ty = ctx_ty.unwrap_or_else(|| syn::parse_quote!(()));
    let input_ty = input_ty.unwrap_or_else(|| syn::parse_quote!(()));

    let reg_ident = syn::Ident::new(&format!("__fnrpc_mcp_tool_{}", fn_name), fn_name.span());
    let reg_fn_ident =
        syn::Ident::new(&format!("__fnrpc_mcp_register_{}", fn_name), fn_name.span());
    let call_expr = if has_mcp_ctx {
        quote! { |ctx, mctx, input| Box::pin(#fn_name(ctx, mctx, input)) as fnrpc_mcp::tool::BoxFuture<'_, _> }
    } else {
        quote! { |ctx, _mctx, input| Box::pin(#fn_name(ctx, input)) as fnrpc_mcp::tool::BoxFuture<'_, _> }
    };

    let expanded = quote! {
        #input_fn

        fn #reg_fn_ident(server: &mut dyn ::std::any::Any) {
            let server = server
                .downcast_mut::<fnrpc_mcp::Server<#ctx_ty>>()
                .expect("fnrpc_mcp: tool registration Ctx mismatch");
            let schema = ::serde_json::to_value(::schemars::schema_for!(#input_ty))
                .unwrap_or(::serde_json::Value::Null);
            server.register_tool(
                #key,
                #description.unwrap_or(""),
                schema,
                #call_expr,
            );
        }

        #[allow(non_upper_case_globals)]
        const #reg_ident: fnrpc_mcp::ToolRegistration = fnrpc_mcp::ToolRegistration::new(
            #key,
            #description,
            || ::std::any::TypeId::of::<#ctx_ty>(),
            #reg_fn_ident,
        );
        fnrpc_mcp::inventory_submit! { #reg_ident }
    };
    expanded.into()
}
