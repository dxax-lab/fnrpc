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
} from "../../../../packages/fnrpc-client/src";
import type { Procedures } from "./bindings";
import { __procedureMeta, __protocol } from "./bindings";

// The e2e server registers EnvelopeCodecPlugin, so the client must pair with
// the same codec plugin by name (checked against __protocol at startup).
export const fnrpc = createClient<Procedures>(
  fetchTransport({
    url: "http://localhost:3000",
    plugin: EnvelopeCodecPlugin,
    protocol: __protocol,
  }),
  __procedureMeta,
);
