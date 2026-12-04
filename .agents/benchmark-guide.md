# Benchmark Guide for fnrpc

## Heap Allocation Analysis (dhat)

```bash
# Available scenarios
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-macro 1000   # fnrpc-web single router
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-mw 1000      # fnrpc-web + middleware
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-multi 1000   # fnrpc-web multi router + static
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-noop-raw 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-post 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-manual 1000
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-subscribe 1000  # fnrpc-web subscribe dispatch
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-web-sse 1000       # fnrpc-web SSE response (1 event)
cargo run -p benches --bin dhat_compare --features dhat-heap -- fnrpc-xitca-web 1000   # fnrpc on xitca-web
cargo run -p benches --bin dhat_compare --features dhat-heap -- xitca-web 1000          # plain xitca-web
cargo run -p benches --bin dhat_compare --features dhat-heap -- xitca-web-mw 1000       # xitca-web + middleware
cargo run -p benches --bin dhat_compare --features dhat-heap -- xitca-web-multi 1000    # xitca-web multi + static
```

## Current Results (per 1000 ops)

Re-verified 2026-12-04. Numbers below are with the **default bare-JSON codec**
(no envelope, no schema reflection). With the opt-in `EnvelopeCodecPlugin`
(the historical wire format), `subscribe` = 45B/4blks and `sse` = 1,543B/14blks
— verified at baseline commit `da9dd7d0b80bac5c53e3af849ab695cbdbd3d839`.
Other figures were also stale at that commit (fnrpc-xitca-web, multi,
fnrpc-axum, noop_raw) and POST was missing entirely — all corrected here.

| Benchmark | fnrpc-web | fnrpc-xitca-web | fnrpc-axum | xitca-web | axum |
|---|---|---|---|---|---|
| echo_get | 845B, 6blks | 1,289B, 9blks | 2,416B, 22blks | 1,048B, 8blks | 2,373B, 20blks |
| echo_post | 853B, 7blks | — | — | 263B, 6blks | — |
| echo_get + mw | 845B, 6blks | — | — | 1,048B, 8blks | — |
| echo_get (multi + static) | 1,045B, 8blks | — | — | 1,048B, 8blks | — |
| noop_raw | **96B, 2blks** | 496B, 4blks | — | 176B, 2blks | — |
| subscribe | **28B, 2blks** | — | — | — | — |
| sse (1 event) | **852B, 7blks** | — | — | — | — |
| sse (10 events) | — | — | — | 2,224B, 26blks | — |

Scenario names: `echo_get` = `fnrpc-web`; `echo_post` = `fnrpc-web-post`;
`noop_raw` = `fnrpc-web-f-text-raw`; `subscribe` = `fnrpc-web-subscribe`;
`sse` = `fnrpc-web-sse`.

Key insight:
- fnrpc-web single router has zero Box::pin (845B) — lowest allocation of all frameworks compared
- fnrpc-web noop_raw: **96B/2blks** — matches theoretical minimum (Handler::call directly)
- fnrpc-web multi router adds one Box::pin at route boundary (1,045B), matching xitca-web
- POST costs +1 block over GET (owned request body vs borrowed query string)
- fnrpc-xitca-web has xitca-web framework tax (+444B vs fnrpc-web on echo_get)
- fnrpc-axum ≈ axum native (+43B), framework tax already high
- **fnrpc-web is 2.8× more allocation-efficient than axum on echo_get**
- CallResult unification + WS transport did not change any of these numbers (verified before/after)
- Dropping BigInt/envelope reflection from the default codec restored subscribe to 28B/2blks and sse to 852B/7blks (from 45B/4blks and 1,543B/14blks with the envelope plugin); BigInt support is now opt-in via `EnvelopeCodecPlugin`
