export * from "./types";
export { fetchTransport, consumeEventIterator } from "./UntypedClient";
export {
  BareCodecPlugin,
  EnvelopeCodecPlugin,
  createJsonSchemaCodecPlugin,
  type RpcCodecPlugin,
  type JsonSchemas,
} from "./plugins";
export { tauriTransport } from "./tauri";
export {
  createClient,
  createProceduresProxy,
  getQueryKey,
  traverseClient,
} from "./createClient";
export type {
  Client,
  ProcedureCallable,
  ProcedureWithKind,
  VoidIfInputNull,
} from "./createClient";
export { RpcError, isRpcError, safe } from "./error";
