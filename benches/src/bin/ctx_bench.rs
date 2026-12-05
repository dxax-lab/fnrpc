//! Compare context-access strategies for fnrpc handlers.
//!
//! - `generic`: xitca-style — handler gets `&Ctx` (compile-time monomorphized,
//!   direct field access, zero runtime lookup). This is fnrpc's current model.
//! - `erased`: Dioxus-style — handler gets a non-generic context with an
//!   `Extensions` map, and extracts the value by TypeId on every call.
//!
//! Both perform the same arithmetic so the only difference is context access.

use std::any::Any;
use std::hint::black_box;

use dhat::{Alloc, HeapStats, Profiler};

#[global_allocator]
static ALLOC: Alloc = Alloc;

// ── Approach 2: compile-time generic context ──────────────────────

struct TypedCtx {
    a: u64,
    b: u64,
}

trait TypedHandler {
    fn exec(ctx: &TypedCtx, input: u64) -> u64;
}

struct TypedAdd;
impl TypedHandler for TypedAdd {
    #[inline(never)]
    fn exec(ctx: &TypedCtx, input: u64) -> u64 {
        input + ctx.a + ctx.b
    }
}

// ── Approach 1: runtime-typed context (Extensions-like) ────────────

struct ErasedCtx(http::Extensions);

impl ErasedCtx {
    fn new() -> Self {
        let mut ext = http::Extensions::new();
        ext.insert(A(1u64));
        ext.insert(B(2u64));
        Self(ext)
    }
    #[inline(never)]
    fn get<T: CtxValue + Clone + Send + Sync + 'static>(&self) -> u64 {
        self.0.get::<T>().expect("missing").value()
    }
}
trait CtxValue { fn value(&self) -> u64; }
#[derive(Clone)] struct A(u64);
#[derive(Clone)] struct B(u64);
impl CtxValue for A { fn value(&self) -> u64 { self.0 } }
impl CtxValue for B { fn value(&self) -> u64 { self.0 } }

trait ErasedHandler {
    fn exec(ctx: &ErasedCtx, input: u64) -> u64;
}

struct ErasedAdd;
impl ErasedHandler for ErasedAdd {
    #[inline(never)]
    fn exec(ctx: &ErasedCtx, input: u64) -> u64 {
        input + ctx.get::<A>() + ctx.get::<B>()
    }
}

// ── Benchmarks ─────────────────────────────────────────────────────

fn bench_generic(n: usize) -> u64 {
    let ctx = TypedCtx { a: 1, b: 2 };
    let mut sum: u64 = 0;
    for i in 0..n {
        sum = sum.wrapping_add(black_box(TypedAdd::exec(&ctx, i as u64)));
    }
    sum
}

fn bench_erased(n: usize) -> u64 {
    let ctx = ErasedCtx::new();
    let mut sum: u64 = 0;
    for i in 0..n {
        sum = sum.wrapping_add(black_box(ErasedAdd::exec(&ctx, i as u64)));
    }
    sum
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(|s| s.as_str()).unwrap_or("both");
    let n: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1_000_000);

    let _p = Profiler::builder().file_name("benches/target/dhat-ctx.json").build();

    let t0 = std::time::Instant::now();
    if mode == "generic" || mode == "both" {
        let s = bench_generic(n);
        println!("generic: {s} in {:?}", t0.elapsed());
    }
    let t1 = std::time::Instant::now();
    if mode == "erased" || mode == "both" {
        let s = bench_erased(n);
        println!("erased:  {s} in {:?}", t1.elapsed());
    }

    let stats = HeapStats::get();
    println!("heap: {}B, {} blks total", stats.total_bytes, stats.total_blocks);
}
