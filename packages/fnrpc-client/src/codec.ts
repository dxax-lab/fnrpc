import { deserialize, toRustJson } from "./serializer";

/**
 * A client-side codec, paired by name with a server-side `CodecPlugin`.
 *
 * The server codec owns the wire format; the client codec must match it.
 * A mismatched pair is a protocol error, not something to auto-detect —
 * auto-detection would let a client silently mis-decode a server value that
 * happens to look like an envelope.
 */
export interface RpcCodec {
  /** Must equal `serverCodec.name()` to pair correctly. */
  readonly name: string;
  /** Encode a JS value into the body sent to the server. */
  encodeInput(input: unknown): unknown;
  /** Decode a server response body back into a JS value. */
  decodeOutput(value: unknown): unknown;
}

/**
 * Default codec: bare JSON, no envelope. Pairs with the server's
 * `JsonCodecPlugin` (name `"json"`).
 */
export const bareCodec: RpcCodec = {
  name: "json",
  // Same input encoding for both codecs: BigInt fields become strings via
  // toRustJson. Only response decoding differs (bare vs envelope).
  encodeInput: (input) => toRustJson(input),
  decodeOutput: (value) => value,
};

/**
 * BigInt-envelope codec. Pairs with the server's `EnvelopeCodecPlugin`
 * (name `"json-envelope"`). Response values are `{ json, meta }` envelopes
 * restored via the shared `deserialize`; inputs are plain JSON with BigInt
 * fields encoded as strings via `toRustJson`-compatible serialization.
 */
export const envelopeCodec: RpcCodec = {
  name: "json-envelope",
  encodeInput: (input) => toRustJson(input),
  decodeOutput: (value) => {
    if (
      typeof value !== "object" ||
      value === null ||
      !("json" in value) ||
      !("meta" in value) ||
      !Array.isArray((value as { meta: unknown }).meta)
    ) {
      throw new Error(
        `fnrpc: codec "json-envelope" expected a { json, meta } envelope, got a non-envelope payload. ` +
          `Check that the server registered EnvelopeCodecPlugin.`,
      );
    }
    return deserialize(value);
  },
};

/** Built-in codecs, keyed by their paired server codec name. */
export const codecs: Record<string, RpcCodec> = {
  [bareCodec.name]: bareCodec,
  [envelopeCodec.name]: envelopeCodec,
};
