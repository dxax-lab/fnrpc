/**
 * Typed fnrpc client for the e2e example.
 *
 * `Procedures` and `__procedureMeta` are generated from the server's router by
 * `cargo run --bin gen_fnrpc` (see `server/src/bin/gen_fnrpc.rs`).
 */
import {
  createClient,
  fetchTransport,
  EnvelopeCodecPlugin,
} from "../../../../packages/clients/fnrpc-client-ts/src";
import type { Procedures } from "./bindings";
import { __procedureMeta } from "./bindings";

// The e2e server registers EnvelopeCodecPlugin, so the client explicitly
// pairs with the same codec plugin. TS clients must always pass their plugin.
export const fnrpc = createClient<Procedures>(
  fetchTransport({
    url: "http://localhost:3000",
    plugin: EnvelopeCodecPlugin,
  }),
  __procedureMeta,
);
