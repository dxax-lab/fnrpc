//! TypeScript code generation.
//!
//! Generates a `bindings.ts` file with:
//!
//! - All specta-exported type definitions
//! - A `Procedures` interface for full type-safe client creation
//! - A `__procedureMeta` runtime map with `{ kind, method }` per path
//!
//! Use [`generate_ts_client`] to get the string, or [`write_ts_client`]
//! to write directly to disk.

fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
use std::borrow::Cow;
use std::path::Path;

use specta::Type;
use specta::datatype::{DataType, NamedReferenceType, Primitive, Reference};

use fnrpc::handler::TsTypeInfo;
use fnrpc::router::RpcRouter;
use crate::procedure::ContractProcedure;
use crate::reflect;

/// Register a type into the shared specta Types registry.
/// Called during RpcRouterBuilder::route_fn at build time.
pub fn register_type<T: Type>(types: &mut specta::Types) {
    T::definition(types);
}

/// Render a [`DataType`] as an inline TypeScript type.
///
/// BigInt-style primitives are remapped first. `specta_typescript` rejects them
/// outright (to avoid JS precision loss), so without this every shape *holding*
/// one — `Vec<u64>`, `Option<u64>`, `(u64, String)`, `HashMap<String, u64>` —
/// would fail to render and collapse to `unknown`.
fn inline_ts(types: &specta::Types, data_type: &DataType) -> String {
    let exporter = specta_typescript::Typescript::default();
    let remapper = bigint_remapper();
    let types = remapper.remap_types(types.clone());
    let data_type = remapper.remap_dt(data_type.clone());
    specta_typescript::primitives::inline(&exporter, &types, &data_type)
        .unwrap_or_else(|_| "unknown".to_string())
}

/// Resolve a [`DataType`] to a TypeScript type reference string.
/// Called after all types have been registered.
pub fn resolve_ts_ref(data_type: &DataType, types: &specta::Types) -> String {
    match data_type {
        DataType::Reference(Reference::Named(r)) => {
            if let Some(ndt) = types.get(r) {
                if ndt.ty.is_some() {
                    // A generic use site must carry its type arguments: the
                    // exported type is `Wrapper<T>`, so a bare `Wrapper` is
                    // not valid TypeScript.
                    match &r.inner {
                        NamedReferenceType::Reference { generics, .. } if !generics.is_empty() => {
                            let args = generics
                                .iter()
                                .map(|(_, dt)| resolve_ts_ref(dt, types))
                                .collect::<Vec<_>>()
                                .join(", ");
                            format!("{}<{}>", ndt.name, args)
                        }
                        _ => ndt.name.to_string(),
                    }
                } else {
                    inline_ts(types, data_type)
                }
            } else {
                "unknown".to_string()
            }
        }
        // `specta_typescript::primitives::inline` forbids BigInt-style primitives
        // (they must go through the `Remapper` at export time), so a bare u64/i64/...
        // used directly as a procedure input/output would render as `unknown`.
        // Map it to `bigint` here for the `Procedures` reference string.
        DataType::Primitive(p)
            if matches!(
                p,
                Primitive::u64
                    | Primitive::i64
                    | Primitive::u128
                    | Primitive::i128
                    | Primitive::usize
                    | Primitive::isize
            ) =>
        {
            "bigint".to_string()
        }
        // Everything else is rendered inline. This includes a bare
        // `Struct`/`Enum`, which only a hand-written `impl Type` can produce —
        // `#[derive(Type)]` always yields a `Reference`, even with
        // `#[specta(inline)]`. Such a shape was never registered, so it has no
        // name to emit; taking the first type in the registry (the previous
        // behaviour) silently referenced an unrelated type instead.
        _ => inline_ts(types, data_type),
    }
}

/// Resolve a specta [`Type`] to a TypeScript type reference string,
/// registering it into the shared Types registry.
///
/// This is the convenience version for use in route_fn.
/// It creates a temporary Types for the type, registers it,
/// resolves the ts_ref, then merges into the shared types.
///
/// For contract generation, prefer calling [`register_type`] + [`resolve_ts_ref`]
/// separately with a shared Types to avoid cloning.
pub fn type_ts<T: Type>() -> TsTypeInfo {
    let mut types = specta::Types::default();
    let data_type = T::definition(&mut types);
    let ts_ref = resolve_ts_ref(&data_type, &types);
    TsTypeInfo { ts_ref }
}

/// fnrpc's contract generation `Format`.
///
/// Delegates to [`specta_serde::PhasesFormat`] so serde attributes
/// (`#[serde(rename = ...)]`, tagging, flattening, …) are applied to the
/// exported TypeScript — including enum *variant* renames, which a no-op
/// Format would silently drop. BigInt-style Rust integers (u64/i64/u128/i128/
/// usize/isize) are remapped to TS `bigint` (via [`specta_util::Remapper]) to
/// avoid the precision loss that specta-typescript would otherwise reject.
struct FnrpcFormat;

impl specta::Format for FnrpcFormat {
    fn map_types(
        &self,
        types: &specta::Types,
    ) -> std::result::Result<std::borrow::Cow<'_, specta::Types>, specta::FormatError> {
        let types = specta_serde::PhasesFormat.map_types(types)?;
        Ok(Cow::Owned(
            bigint_remapper().remap_types(types.into_owned()),
        ))
    }

    fn map_type(
        &self,
        types: &specta::Types,
        dt: &specta::datatype::DataType,
    ) -> std::result::Result<std::borrow::Cow<'_, specta::datatype::DataType>, specta::FormatError>
    {
        let dt = specta_serde::PhasesFormat.map_type(types, dt)?;
        Ok(Cow::Owned(bigint_remapper().remap_dt(dt.into_owned())))
    }
}

/// Build a [`specta_util::Remapper`] that rewrites BigInt-style primitives to
/// TS `bigint`, mirroring fnrpc's pre-rc.26 contract generation behaviour.
fn bigint_remapper() -> specta_util::Remapper {
    use specta::datatype::Primitive;
    let bigint =
        <specta_typescript::BigInt as specta::Type>::definition(&mut specta::Types::default());
    specta_util::Remapper::new()
        .rule(Primitive::u64.into(), bigint.clone())
        .rule(Primitive::i64.into(), bigint.clone())
        .rule(Primitive::u128.into(), bigint.clone())
        .rule(Primitive::i128.into(), bigint.clone())
        .rule(Primitive::usize.into(), bigint.clone())
        .rule(Primitive::isize.into(), bigint.clone())
}

/// Generate TypeScript type definitions and a `Procedures` interface.
///
/// The output includes:
///
/// - All specta-exported type definitions for input/output types.
/// - A `Procedures` type mapping each procedure name to its `{ kind, method, input, output, error }`.
/// - A `__procedureMeta` const map used at runtime by the TS client for dispatch.
pub fn generate_ts_client<Ctx: Send + Sync + 'static>(router: &RpcRouter<Ctx>) -> String {
    let types = reflect::collect_types();
    let procedures = enrich(router);
    render(&types, &procedures)
}

/// Build enriched contract procedures by matching core metadata with
/// compile-time reflections emitted by `#[rpc]`.
pub fn enrich<Ctx: Send + Sync + 'static>(router: &RpcRouter<Ctx>) -> Vec<ContractProcedure> {
    router.procedures().iter().map(|meta| {
        let refl = reflect::find(meta.key).unwrap_or_else(|| {
            panic!("fnrpc-contract: no reflection for procedure '{}'. Enable the `fnrpc-contract` feature on the crate declaring this procedure.", meta.key)
        });
        let types = reflect::collect_types();
        let (input, output, error_ts_ref) = (refl.refs)(&types);
        ContractProcedure {
            meta: meta.clone(),
            input,
            output,
            error_ts_ref,
            input_schema: crate::schema::schema_for_reflected(&types, meta.key),
        }
    }).collect()
}

/// Render a TypeScript client from a type registry and procedure metadata.
///
/// This is the implementation behind both the legacy
/// [`generate_ts_client`](Self::generate_ts_client) shortcut and the
/// [`TsContractGenPlugin`](crate::contract_gen::TsContractGenPlugin).
pub fn render(types: &specta::Types, procedures: &[ContractProcedure]) -> String {
    // Export all types from the shared registry at once.
    // NOTE: `export` fails (rather than silently skipping) when a type cannot
    // be represented in TypeScript — e.g. BigInt-style Rust integers (u64/i64/...)
    // are forbidden by specta-typescript to avoid precision loss in JS. We must
    // surface that error instead of swallowing it (the old `.unwrap_or_default()`
    // produced a `bindings.ts` missing type definitions while still emitting a
    // dangling `Procedures` interface).
    let exporter =
        specta_typescript::Typescript::default().header("// Auto-generated by fnrpc. DO NOT EDIT.");
    let export_str = match exporter.export(types, FnrpcFormat) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("fnrpc: failed to generate TypeScript bindings:\n{e}");
            eprintln!(
                "fnrpc: hint — if this is a BigInt-style integer (u64/i64/usize/...), either \
                 use a smaller integer type, serialize it as a string, or override the field \
                 with `#[specta(type = specta_typescript::Number)]` to accept precision loss. \
                 See https://docs.rs/specta-typescript/latest/specta_typescript/struct.Error.html#bigint-forbidden"
            );
            panic!("fnrpc: TypeScript contract generation aborted due to an unsupported type (see above)");
        }
    };

    let mut out = String::new();
    out.push_str("// Auto-generated by fnrpc. DO NOT EDIT.\n");
    out.push_str("// This file has been generated by Specta. Do not edit this file manually.\n");

    // Write all exported type definitions (skip duplicate header from exporter)
    if !export_str.is_empty() {
        for line in export_str.lines() {
            // Skip the header lines that exporter also emits
            if line.starts_with("// Auto-generated") || line.starts_with("// This file has been") {
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
    }

    // Build the Procedures interface
    out.push_str("export type Procedures = {\n");
    for p in procedures {
        let meta = &p.meta;
        let kind = meta.kind;
        let method = meta.method;
        let error_ref = p
            .error_ts_ref
            .clone()
            .unwrap_or_else(|| "RpcErr".to_string());
        out.push_str(&format!(
            "  {}: {{ kind: \"{kind}\"; method: \"{method}\"; input: {}; output: {}; error: {} }};\n",
            meta.key,
            p.input.ts_ref,
            p.output.ts_ref,
            error_ref,
        ));
    }
    out.push_str("}\n");

    out.push_str("\nexport const __procedureMeta = {\n");
    for p in procedures {
        let meta = &p.meta;
        let kind = meta.kind;
        let method = meta.method;
        out.push_str(&format!(
            "  {}: {{ kind: \"{kind}\", method: \"{method}\" }},\n",
            meta.key,
        ));
    }
    out.push_str("} as const;\n");

    out
}

/// Generate and write a TypeScript client file to disk.
///
/// Shortcut for calling [`generate_ts_client`] and writing the result
/// with [`std::fs::write`].
///
/// # Errors
///
/// Returns `io::Error` if the file cannot be written.
pub fn write_ts_client<Ctx: Send + Sync + 'static>(
    router: &RpcRouter<Ctx>,
    output_path: &Path,
) -> std::io::Result<()> {
    let content = generate_ts_client(router);
    std::fs::write(output_path, content)
}
