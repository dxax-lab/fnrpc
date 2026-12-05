/**
 * JSON Schema codec plugin.
 *
 * Wire format: plain JSON, no `{ json, meta }` envelope. BigInt-style values
 * are carried as strings; this plugin uses the schema paths emitted by the
 * Rust codegen (`__bigintPaths`) to know which leaves to convert.
 *
 * Pairs with the server-side `JsonSchemaCodecPlugin` (`"json-schema"`).
 * The caller must pass the matching plugin explicitly — never auto-detected.
 */

import type { RpcCodecPlugin } from ".";

/** Paths from codegen: procedure key -> { in: string[][], out: string[][] }. */
export type BigintPaths = Record<
  string,
  { in: string[][]; out: string[][] }
>;

type Direction = "in" | "out";

/** Walk `value` and apply `fn` at every schema path (wildcard `"*"` fans out). */
function walkPaths(
  value: unknown,
  paths: string[][],
  fn: (leaf: unknown) => unknown,
): unknown {
  if (paths.length === 0) return value;
  const result = clone(value);
  for (const path of paths) {
    applyAt(result, path, 0, fn);
  }
  return result;
}

/** structuredClone cannot clone bigint, so use a JSON-ish deep clone. */
function clone<T>(value: T): T {
  if (Array.isArray(value)) return value.map(clone) as T;
  if (value !== null && typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value)) out[k] = clone(v);
    return out as T;
  }
  return value;
}

function applyAt(
  node: unknown,
  path: string[],
  i: number,
  fn: (leaf: unknown) => unknown,
): void {
  if (node === null || typeof node !== "object") return;
  const seg = path[i];
  if (seg === "*") {
    const last = i === path.length - 1;
    const children = Array.isArray(node)
      ? node
      : Object.values(node as Record<string, unknown>);
    if (last) {
      // Replace each child with fn(child) — need to mutate the container.
      if (Array.isArray(node)) {
        for (let idx = 0; idx < node.length; idx++) node[idx] = fn(node[idx]);
      } else {
        const obj = node as Record<string, unknown>;
        for (const key of Object.keys(obj)) obj[key] = fn(obj[key]);
      }
    } else {
      for (const child of children) applyAt(child, path, i + 1, fn);
    }
    return;
  }
  const obj = node as Record<string, unknown>;
  if (!(seg in obj)) return;
  if (i === path.length - 1) {
    obj[seg] = fn(obj[seg]);
  } else {
    applyAt(obj[seg], path, i + 1, fn);
  }
}

/** Create a codec plugin from the generated `__bigintPaths` map. */
export function createJsonSchemaCodecPlugin(paths: BigintPaths): RpcCodecPlugin {
  return {
    name: "json-schema",
    encodeInput(input, path) {
      if (!path) return input;
      const leafPaths = paths[path]?.in;
      return leafPaths
        ? walkPaths(input, leafPaths, (v) =>
            typeof v === "bigint" ? v.toString() : v,
          )
        : input;
    },
    decodeOutput(value, path) {
      if (!path) return value;
      const leafPaths = paths[path]?.out;
      return leafPaths
        ? walkPaths(value, leafPaths, (v) =>
            typeof v === "string" ? BigInt(v) : v,
          )
        : value;
    },
  };
}
