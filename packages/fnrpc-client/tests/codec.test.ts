import { describe, expect, test } from "bun:test";
import { bareCodec, envelopeCodec, fetchTransport } from "../src/index";

describe("paired codecs", () => {
  test("bareCodec passes values through untouched", () => {
    expect(bareCodec.name).toBe("json");
    expect(bareCodec.decodeOutput({ id: 1 })).toEqual({ id: 1 });
  });

  test("envelopeCodec decodes { json, meta } and restores BigInt", () => {
    expect(envelopeCodec.name).toBe("json-envelope");
    expect(envelopeCodec.decodeOutput({ json: "hi", meta: [] })).toBe("hi");
    expect(
      envelopeCodec.decodeOutput({ json: "18446744073709551615", meta: [[0]] }),
    ).toBe(18446744073709551615n);
  });

  test("envelopeCodec rejects a bare payload (no auto-detection)", () => {
    expect(() => envelopeCodec.decodeOutput("bare")).toThrow(/json-envelope/);
    expect(() => envelopeCodec.decodeOutput({ json: "hi" })).toThrow(/envelope/);
  });

  test("bareCodec does NOT auto-parse an envelope", () => {
    const envelope = { json: "hi", meta: [] };
    expect(bareCodec.decodeOutput(envelope)).toBe(envelope);
  });

  test("fetchTransport rejects a mismatched protocol name", () => {
    expect(() =>
      fetchTransport({ url: "http://x", protocol: "json-envelope" }),
    ).toThrow(/codec mismatch/);
    expect(() => fetchTransport({ url: "http://x", protocol: "json" })).not.toThrow();
  });
});
