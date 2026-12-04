import { describe, expect, test } from "bun:test";
import {
  BareCodecPlugin,
  EnvelopeCodecPlugin,
  fetchTransport,
} from "../src/index";

describe("paired codec plugins", () => {
  test("BareCodecPlugin is the identity and knows no envelope", () => {
    expect(BareCodecPlugin.name).toBe("json");
    const envelope = { json: "hi", meta: [] };
    expect(BareCodecPlugin.decodeOutput(envelope)).toBe(envelope);
    expect(BareCodecPlugin.encodeInput({ id: 1 })).toEqual({ id: 1 });
  });

  test("EnvelopeCodecPlugin decodes { json, meta } and restores BigInt", () => {
    expect(EnvelopeCodecPlugin.name).toBe("json-envelope");
    expect(EnvelopeCodecPlugin.decodeOutput({ json: "hi", meta: [] })).toBe("hi");
    expect(
      EnvelopeCodecPlugin.decodeOutput({
        json: "18446744073709551615",
        meta: [[0]],
      }),
    ).toBe(18446744073709551615n);
  });

  test("EnvelopeCodecPlugin encodes BigInt fields as strings", () => {
    expect(EnvelopeCodecPlugin.encodeInput({ id: 1n })).toEqual({ id: "1" });
  });

  test("fetchTransport rejects a mismatched plugin name", () => {
    expect(() =>
      fetchTransport({ url: "http://x", protocol: "json-envelope" }),
    ).toThrow(/mismatch/);
    expect(() =>
      fetchTransport({ url: "http://x", protocol: "json-envelope", plugin: EnvelopeCodecPlugin }),
    ).not.toThrow();
    expect(() => fetchTransport({ url: "http://x", protocol: "json" })).not.toThrow();
  });
});
