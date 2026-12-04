import { deserialize, toRustJson } from "./envelope-serializer";
import type { RpcCodecPlugin } from "./index";

/**
 * BigInt-envelope codec plugin. Pairs with the server's `EnvelopeCodecPlugin`
 * (name `"json-envelope"`).
 *
 * This plugin is the **only** place in the default client bundle that knows
 * about `{ json, meta }`. Without it, the client treats every response as an
 * opaque JSON value and never inspects it for metadata.
 *
 * `decodeOutput` simply delegates to `deserialize` and trusts that the
 * paired server produced an envelope. It does not guess from the response
 * shape — a mismatched pair is caught earlier by the `__protocol` name check
 * in the transport config (or surfaces as a bad payload in schema decoding).
 */
export const EnvelopeCodecPlugin: RpcCodecPlugin = {
  name: "json-envelope",
  encodeInput: (input) => toRustJson(input),
  decodeOutput: (value) => deserialize(value),
};
