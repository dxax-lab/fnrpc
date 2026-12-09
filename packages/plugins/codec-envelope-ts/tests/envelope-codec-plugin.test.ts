import { describe, expect, test } from "bun:test";
import { EnvelopeCodecPlugin } from "../src/index";

describe("EnvelopeCodecPlugin", () => {
  test("decodes { json, meta } and restores BigInt", () => {
    expect(EnvelopeCodecPlugin.name).toBe("json-envelope");
    expect(EnvelopeCodecPlugin.decodeOutput({ json: "hi", meta: [] })).toBe("hi");
    expect(
      EnvelopeCodecPlugin.decodeOutput({
        json: "18446744073709551615",
        meta: [[0]],
      }),
    ).toBe(18446744073709551615n);
  });

  test("encodes BigInt fields as strings", () => {
    expect(EnvelopeCodecPlugin.encodeInput({ id: 1n })).toEqual({ id: "1" });
  });
});
