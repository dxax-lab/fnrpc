import { describe, it, expect, afterEach } from "bun:test";
import { fetchTransport } from "../src/UntypedClient";

const originalFetch = globalThis.fetch;
afterEach(() => { globalThis.fetch = originalFetch; });

function captureFetch() {
  const calls: Array<{ url: string; init: RequestInit }> = [];
  globalThis.fetch = ((url: string | URL | Request, init?: RequestInit) => {
    calls.push({ url: String(url), init: init ?? {} });
    return Promise.resolve(new Response(JSON.stringify({ json: null, meta: [] }), {
      status: 200, headers: { "content-type": "application/json" },
    }));
  }) as typeof fetch;
  return calls;
}

describe("fetchTransport method-driven GET/POST", () => {
  it("defaults to POST without a method argument", async () => {
    const calls = captureFetch();
    const transport = fetchTransport({ url: "http://x" });
    await transport("p", { a: 1 }, "rpc");
    expect(calls[0].init.method).toBe("POST");
  });

  it("uses GET when method says GET", async () => {
    const calls = captureFetch();
    const transport = fetchTransport({ url: "http://x" });
    await transport("p", { a: 1 }, "rpc", undefined, "GET");
    expect(calls[0].init.method).toBe("GET");
    expect(calls[0].url).toContain("?input=");
  });

  it("does not GET just because an old kind would have been query", async () => {
    const calls = captureFetch();
    const transport = fetchTransport({ url: "http://x" });
    await transport("p", { a: 1 }, "rpc", undefined, "POST");
    expect(calls[0].init.method).toBe("POST");
  });
});
