// Benchmarks — no library code.
// `compare` is the dhat heap-allocation suite; it only builds with the
// `dhat-heap` feature (all its modules reference `dhat`).
fnrpc::define_ctx!();
fnrpc::set_codec!(fnrpc::codec::JsonCodecPlugin);
#[cfg(feature = "dhat-heap")]
pub mod compare;
