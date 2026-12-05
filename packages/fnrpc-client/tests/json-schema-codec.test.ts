import { describe, expect, test } from "bun:test";
import { createJsonSchemaCodecPlugin } from "../src/index";

const paths = {
  big_echo: {
    in: [["id"], ["list", "*"]],
    out: [["id"], ["list", "*"]],
  },
};

describe("JSON Schema codec plugin", () => {
  const plugin = createJsonSchemaCodecPlugin(paths);

  test("pairs by name", () => {
    expect(plugin.name).toBe("json-schema");
  });

  test("encodes BigInt fields as strings along schema paths", () => {
    const input = { id: 42n, list: [1n, 2n], other: "x" };
    expect(plugin.encodeInput(input, "big_echo")).toEqual({
      id: "42",
      list: ["1", "2"],
      other: "x",
    });
  });

  test("decodes BigInt strings back along schema paths", () => {
    const value = { id: "42", list: ["1", "2"], other: "x" };
    expect(plugin.decodeOutput(value, "big_echo")).toEqual({
      id: 42n,
      list: [1n, 2n],
      other: "x",
    });
  });

  test("wire format is plain JSON, no envelope", () => {
    const encoded = plugin.encodeInput({ id: 7n }, "big_echo");
    expect(encoded).not.toHaveProperty("json");
    expect(encoded).not.toHaveProperty("meta");
  });

  test("unknown procedure leaves value untouched", () => {
    expect(plugin.encodeInput({ id: 1n }, "unknown")).toEqual({ id: 1n });
  });
});
