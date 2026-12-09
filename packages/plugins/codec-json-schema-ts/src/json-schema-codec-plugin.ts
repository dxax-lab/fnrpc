/**
 * JSON Schema codec plugin.
 *
 * Wire format: plain JSON, no `{ json, meta }` envelope. BigInt-style values
 * are carried as strings; this plugin uses the JSON Schema contract emitted
 * by the Rust `JsonSchemaContractGenPlugin` to know which leaves to convert.
 *
 * Pairs with the server-side `JsonSchemaCodecPlugin` (`"json-schema"`).
 * The caller must pass the plugin explicitly — never auto-detected.
 */

import type { RpcCodecPlugin } from "@fnrpc/client";

/** Minimal JSON Schema shape used by the codec. */
interface JsonSchemaNode {
  type?: string;
  format?: string;
  pattern?: string;
  properties?: Record<string, JsonSchemaNode>;
  items?: JsonSchemaNode | JsonSchemaNode[];
  anyOf?: JsonSchemaNode[];
  $ref?: string;
}

/** Shape of the `__jsonSchemas` constant from codegen. */
export interface JsonSchemas {
  definitions: Record<string, JsonSchemaNode>;
  procedures: Record<string, { input: string; output: string }>;
}

function clone<T>(value: T): T {
  if (Array.isArray(value)) return value.map(clone) as T;
  if (value !== null && typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value)) out[k] = clone(v);
    return out as T;
  }
  return value;
}

function resolveRef(schemas: JsonSchemas, node: JsonSchemaNode): JsonSchemaNode {
  if (node.$ref) {
    const name = node.$ref.split("/").pop()!;
    return schemas.definitions[name] ?? {};
  }
  return node;
}

/** Walk value alongside schema, applying `fn` to bigint-formatted leaves. */
function walk(
  value: unknown,
  schema: JsonSchemaNode,
  schemas: JsonSchemas,
  fn: (leaf: unknown) => unknown,
): unknown {
  const node = resolveRef(schemas, schema);
  if (node.format === "uint64" || node.format === "int64") {
    return fn(value);
  }
  if (value === null || typeof value !== "object") return value;

  if (node.anyOf) {
    for (const variant of node.anyOf) {
      if (variant.type === "object" || variant.properties) {
        return walk(value, variant, schemas, fn);
      }
    }
    return value;
  }
  if (node.properties) {
    const obj = value as Record<string, unknown>;
    for (const [key, childSchema] of Object.entries(node.properties)) {
      if (key in obj) obj[key] = walk(obj[key], childSchema, schemas, fn);
    }
    return obj;
  }
  if (Array.isArray(value) && node.items) {
    const items = node.items;
    if (Array.isArray(items)) {
      value.forEach((v, i) => (value[i] = walk(v, items[i] ?? {}, schemas, fn)));
    } else if (items) {
      value.forEach((v, i) => (value[i] = walk(v, items, schemas, fn)));
    }
    return value;
  }
  return value;
}

/** Create a codec plugin from the generated `__jsonSchemas` contract. */
export function createJsonSchemaCodecPlugin(schemas: JsonSchemas): RpcCodecPlugin {
  function schemaFor(path: string | undefined, direction: "input" | "output"): JsonSchemaNode | null {
    if (!path) return null;
    const names = schemas.procedures[path];
    if (!names) return null;
    const name = names[direction];
    return schemas.definitions[name] ?? null;
  }

  return {
    name: "json-schema",
    encodeInput(input, path) {
      const schema = schemaFor(path, "input");
      if (!schema) return input;
      return walk(clone(input), schema, schemas, (v) =>
        typeof v === "bigint" ? v.toString() : v,
      );
    },
    decodeOutput(value, path) {
      const schema = schemaFor(path, "output");
      if (!schema) return value;
      return walk(clone(value), schema, schemas, (v) =>
        typeof v === "string" ? BigInt(v) : v,
      );
    },
  };
}
