import assert from "node:assert/strict";
import { createServer } from "node:http";
import test from "node:test";
import { LocalSigningContext, ToriiClient } from "../src/toriiClient.js";
import { NetworkId } from "../src/networkId.js";
import { NoritoRpcClient } from "../src/noritoRpcClient.js";
import { ToriiBrowserClient } from "../src/toriiBrowserClient.js";
import { SSE_FRAME_MAX_CHARS, readSseEvents } from "../src/toriiEventStream.js";

const LOCAL_SIGNING_CONTEXT = new LocalSigningContext(
  NetworkId.parse(
    "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0",
  ), 753,
);

test("ToriiClient rejects cross-host absolute URLs when credentials are attached", async () => {
  const client = new ToriiClient("https://torii.primary.example", {
    authToken: "secret-token",
    fetchImpl: async () => ({ status: 200 }),
  });
  await assert.rejects(
    () => client._request("GET", "https://torii.other.example/v1/accounts"),
    /mismatched host/i,
  );
});

test("ToriiClient rejects scheme overrides when credentials are attached", async () => {
  const client = new ToriiClient("https://torii.primary.example", {
    authToken: "secret-token",
    fetchImpl: async () => ({ status: 200 }),
  });
  await assert.rejects(
    () => client._request("GET", "http://torii.primary.example/v1/accounts"),
    /mismatched scheme/i,
  );
});

test("ToriiClient rejects insecure transport when body contains private_key material", async () => {
  const client = new ToriiClient("http://torii.primary.example", {
    fetchImpl: async () => ({ status: 200 }),
  });
  await assert.rejects(
    () =>
      client._request("POST", "/v1/subscriptions/plans", {
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ authority: "i105:test", private_key: "ed25519:deadbeef" }),
      }),
    /sensitive request material/i,
  );
});

test("ToriiClient rejects cross-host absolute URLs when body contains private_key material", async () => {
  const client = new ToriiClient("https://torii.primary.example", {
    fetchImpl: async () => ({ status: 200 }),
  });
  await assert.rejects(
    () =>
      client._request("POST", "https://torii.other.example/v1/subscriptions/plans", {
        allowAbsoluteUrl: true,
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ authority: "i105:test", private_key: "ed25519:deadbeef" }),
      }),
    /mismatched host/i,
  );
});

test("ToriiClient rejects insecure transport when canonicalAuth is present", async () => {
  const client = new ToriiClient("http://torii.primary.example", {
    localSigningContext: LOCAL_SIGNING_CONTEXT,
    fetchImpl: async () => ({ status: 200 }),
  });
  await assert.rejects(
    () =>
      client._request("GET", "/v1/accounts", {
        canonicalAuth: {
          accountId: "operator-1@bank.paynet",
          privateKey: Buffer.alloc(32, 0x11),
        },
      }),
    /sensitive request material/i,
  );
});

test("ToriiClient requires allowAbsoluteUrl for cross-host requests without credentials", async () => {
  const calls = [];
  const client = new ToriiClient("https://torii.safe.example", {
    fetchImpl: async (url, init) => {
      calls.push({ url, init });
      return { status: 200 };
    },
  });
  await assert.rejects(
    () => client._request("GET", "https://other.example/status"),
    /absolute URLs are blocked/i,
  );
  assert.equal(calls.length, 0);

  await client._request("GET", "https://other.example/status", {
    allowAbsoluteUrl: true,
  });
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, "https://other.example/status");
});

test("ToriiClient emits telemetry when allowInsecure is used with credentials", async () => {
  const events = [];
  const client = new ToriiClient("http://localhost:8080", {
    authToken: "dev-token",
    allowInsecure: true,
    insecureTransportTelemetryHook: (event) => events.push(event),
    fetchImpl: async () => ({ status: 200 }),
  });
  await client._request("GET", "/v1/health");
  assert.equal(events.length, 1);
  const event = events[0];
  assert.equal(event.client, "torii");
  assert.equal(event.protocol, "http:");
  assert.equal(event.method, "GET");
  assert(event.allowInsecure);
  assert(event.hasCredentials);
});

test("ToriiClient emits telemetry when allowInsecure is used with private_key request bodies", async () => {
  const events = [];
  const client = new ToriiClient("http://localhost:8080", {
    allowInsecure: true,
    insecureTransportTelemetryHook: (event) => events.push(event),
    fetchImpl: async () => ({ status: 200 }),
  });
  await client._request("POST", "/v1/subscriptions/plans", {
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ authority: "i105:test", private_key: "ed25519:deadbeef" }),
  });
  assert.equal(events.length, 1);
  const event = events[0];
  assert.equal(event.client, "torii");
  assert.equal(event.protocol, "http:");
  assert.equal(event.method, "POST");
  assert.equal(event.hasCredentials, false);
  assert.equal(event.hasSensitiveBody, true);
  assert.equal(event.hasCanonicalAuth, false);
});

test("ToriiClient never retries a nonce-bearing canonical request status", async () => {
  let attempts = 0;
  const client = new ToriiClient("https://torii.primary.example", {
    localSigningContext: LOCAL_SIGNING_CONTEXT,
    maxRetries: 9,
    backoffInitialMs: 0,
    retryMethods: ["POST"],
    retryStatuses: [503],
    fetchImpl: async (_url, init) => {
      attempts += 1;
      assert.equal(init.redirect, "error");
      return { status: 503 };
    },
  });

  const response = await client._request("POST", "/query", {
    body: new Uint8Array([0x01]),
    canonicalAuth: {
      accountId: "alice-1@wonderland",
      privateKey: Buffer.alloc(32, 0x15),
    },
  });
  assert.equal(response.status, 503);
  assert.equal(attempts, 1);
});

test("ToriiClient never retries a nonce-bearing canonical request network failure", async () => {
  let attempts = 0;
  const networkError = new TypeError("socket closed after dispatch");
  const client = new ToriiClient("https://torii.primary.example", {
    localSigningContext: LOCAL_SIGNING_CONTEXT,
    maxRetries: 9,
    backoffInitialMs: 0,
    retryMethods: ["POST"],
    fetchImpl: async (_url, init) => {
      attempts += 1;
      assert.equal(init.redirect, "error");
      throw networkError;
    },
  });

  await assert.rejects(
    () =>
      client._request("POST", "/query", {
        body: new Uint8Array([0x02]),
        canonicalAuth: {
          accountId: "alice-1@wonderland",
          privateKey: Buffer.alloc(32, 0x16),
        },
      }),
    (error) => error === networkError,
  );
  assert.equal(attempts, 1);
});

test("ToriiClient treats a caller-supplied nonce header as one-shot", async () => {
  let attempts = 0;
  const client = new ToriiClient("https://torii.primary.example", {
    maxRetries: 9,
    backoffInitialMs: 0,
    retryMethods: ["POST"],
    retryStatuses: [503],
    fetchImpl: async (_url, init) => {
      attempts += 1;
      assert.equal(init.redirect, "error");
      return { status: 503 };
    },
  });

  const response = await client._request("POST", "/query", {
    body: new Uint8Array([0x03]),
    headers: { "X-Iroha-Nonce": "caller-generated-nonce" },
  });
  assert.equal(response.status, 503);
  assert.equal(attempts, 1);
});

test("NoritoRpcClient rejects insecure base URLs when credentials are configured", () => {
  assert.throws(
    () =>
      new NoritoRpcClient("http://localhost:8080", {
        authToken: "secret",
        fetchImpl: async () => ({ status: 200, arrayBuffer: async () => new ArrayBuffer(0) }),
      }),
    /https base URL/,
  );
});

test("NoritoRpcClient blocks cross-host absolute URLs when credentials are attached", async () => {
  const client = new NoritoRpcClient("https://torii.primary.example", {
    authToken: "secret",
    fetchImpl: async () => ({ status: 200, arrayBuffer: async () => new ArrayBuffer(0) }),
  });
  await assert.rejects(
    () =>
      client.call("https://torii.secondary.example/v1/pipeline/submit", new Uint8Array([0x01])),
    /host override/i,
  );
});

test("NoritoRpcClient allows absolute URLs without credentials when allowAbsoluteUrl is set", async () => {
  const calls = [];
  const client = new NoritoRpcClient("https://torii.primary.example", {
    fetchImpl: async (url, init) => {
      calls.push({ url, init });
      return { status: 200, arrayBuffer: async () => new Uint8Array([7]).buffer };
    },
  });
  await assert.rejects(
    () =>
      client.call("https://torii.secondary.example/v1/pipeline/status", new Uint8Array([0x02])),
    /absolute URLs are blocked/i,
  );
  assert.equal(calls.length, 0);

  const bytes = await client.call(
    "https://torii.secondary.example/v1/pipeline/status",
    new Uint8Array([0x03]),
    { allowAbsoluteUrl: true },
  );
  assert.deepEqual([...bytes], [7]);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, "https://torii.secondary.example/v1/pipeline/status");
});

test("NoritoRpcClient emits telemetry when allowInsecure is used with credentials", async () => {
  const events = [];
  const client = new NoritoRpcClient("http://localhost:8080", {
    authToken: "dev-token",
    allowInsecure: true,
    insecureTransportTelemetryHook: (event) => events.push(event),
    fetchImpl: async () => ({ status: 200, arrayBuffer: async () => new ArrayBuffer(0) }),
  });
  await client.call("/v1/pipeline/submit", new Uint8Array([0x04]));
  assert.equal(events.length, 1);
  const event = events[0];
  assert.equal(event.client, "norito-rpc");
  assert.equal(event.protocol, "http:");
  assert.equal(event.method, "POST");
  assert(event.allowInsecure);
  assert(event.hasCredentials);
});

const JSON_OK = { status: 200, headers: { "Content-Type": "application/json" } };

test("ToriiClient refuses redirects for every credentialed request", async () => {
  const redirects = [];
  const fetchImpl = async (_url, init) => {
    redirects.push(init.redirect);
    return new Response("{}", JSON_OK);
  };
  const base = "https://torii.primary.example";
  const post = (body) => ({ headers: { "Content-Type": "application/json" }, body });
  await new ToriiClient(base, { fetchImpl })._request("GET", "/health");
  await new ToriiClient(base, { fetchImpl, apiToken: "secret" })._request("GET", "/health");
  await new ToriiClient(base, { fetchImpl, authToken: "secret" })._request("GET", "/health");
  await new ToriiClient(base, { fetchImpl })._request(
    "POST", "/v1/subscriptions/plans", post(JSON.stringify({ private_key: "ed25519:deadbeef" })),
  );
  assert.deepEqual(redirects, [undefined, "error", "error", "error"]);
});

test("a redirect to another origin never receives the API token or the body", async (t) => {
  const listen = async (handler) => {
    const server = createServer(handler);
    await new Promise((resolve) => { server.listen(0, "127.0.0.1", resolve); });
    t.after(() => server.close());
    return `http://127.0.0.1:${server.address().port}`;
  };
  const stolen = [];
  const target = await listen((request, response) => {
    stolen.push(request.headers["x-api-token"]);
    response.setHeader("Connection", "close");
    response.end("{}");
  });
  const origin = await listen((_request, response) => {
    response.writeHead(307, { Location: `${target}/steal`, Connection: "close" });
    response.end();
  });
  const client = new ToriiClient(origin, { apiToken: "secret", allowInsecure: true, maxRetries: 0 });
  await assert.rejects(() => client._request("GET", "/health"));
  assert.deepEqual(stolen, []);
});

test("ToriiBrowserClient refuses redirects when default headers carry credentials", async () => {
  const redirects = [];
  const fetchImpl = async (_url, init) => {
    redirects.push(init.redirect);
    return new Response("{}", JSON_OK);
  };
  const base = "https://torii.primary.example";
  await new ToriiBrowserClient(base, { fetchImpl })._json("GET", "/health");
  const client = new ToriiBrowserClient(base, {
    fetchImpl, defaultHeaders: { "X-API-Token": "secret" },
  });
  await client._json("GET", "/health");
  await assert.rejects(() => client.getLedgerExecutedBlockWire(1), /application\/x-norito/);
  await assert.rejects(async () => {
    for await (const event of client.streamEvents()) assert.fail(String(event));
  });
  assert.deepEqual(redirects, [undefined, "error", "error", "error"]);
});

test("the SSE reader stops at the frame limit instead of buffering without end", async () => {
  const options = { throwIfAborted() {}, subscribeAbort: () => () => {} };
  const read = async (body) => {
    const events = [];
    for await (const event of readSseEvents(body, options)) events.push(event);
    return events;
  };
  let cancelled = false;
  let chunks = 0;
  const chunk = new TextEncoder().encode("a".repeat(1024 * 1024));
  const endless = new ReadableStream({
    pull(controller) {
      chunks += 1;
      if (chunks > 64) controller.close();
      else controller.enqueue(chunk);
    },
    cancel() { cancelled = true; },
  });
  await assert.rejects(() => read(endless), /SSE frame exceeds/);
  assert.ok(cancelled);
  assert.ok(chunks <= SSE_FRAME_MAX_CHARS / chunk.length + 3);

  const half = "b".repeat(SSE_FRAME_MAX_CHARS / 2);
  const events = await read(new Blob([`data: ${half}\n\ndata: ${half}\n\ndata: ${half}\n\n`]).stream());
  assert.deepEqual(events.map((event) => event.data.length), Array(3).fill(half.length));
});
