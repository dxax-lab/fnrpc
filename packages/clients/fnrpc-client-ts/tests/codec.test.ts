import { describe, expect, test } from "bun:test";
import { BareCodecPlugin } from "../src/index";

describe("paired codec plugins", () => {
  test("BareCodecPlugin is the identity and knows no envelope", () => {
    expect(BareCodecPlugin.name).toBe("json");
    const envelope = { json: "hi", meta: [] };
    expect(BareCodecPlugin.decodeOutput(envelope)).toBe(envelope);
    expect(BareCodecPlugin.encodeInput({ id: 1 })).toEqual({ id: 1 });
  });

});
