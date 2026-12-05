/**
 * Client-side codec plugins.
 *
 * A plugin is paired **by name** with a server-side `CodecPlugin`. The user
 * passes the plugin explicitly to the transport; nothing is auto-detected
 * from the response shape. A client with no plugin (the default identity
 * plugin) knows nothing about envelopes — it treats the server response as
 * the value directly.
 */

/** A client-side codec plugin, paired with a server-side `CodecPlugin`. */
export interface RpcCodecPlugin {
  /** Equal to the server `CodecPlugin::name()` this plugin pairs with. */
  readonly name: string;
  /** Encode a JS value into the request body sent to the server. */
  encodeInput(input: unknown, path?: string): unknown;
  /** Decode a server response body into a JS value. */
  decodeOutput(value: unknown, path?: string): unknown;
}

/**
 * Default plugin — identity codec. Pairs with the server's `JsonCodecPlugin`
 * (`"json"`). Knows nothing about envelopes or metadata.
 */
export const BareCodecPlugin: RpcCodecPlugin = {
  name: "json",
  encodeInput: (input) => input,
  decodeOutput: (value) => value,
};

export { EnvelopeCodecPlugin } from "./envelope-codec-plugin";
export { createJsonSchemaCodecPlugin } from "./json-schema-codec-plugin";
export type { JsonSchemas } from "./json-schema-codec-plugin";
