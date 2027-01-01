//! Transport regressions: base-path prefixes, protocol probes, fetch receivers,
//! capability preflight, transaction hashes and event-stream filters/cancellation.
import { signedTransactionSchemaHashHex } from "./fixtures/signedTransactionSchema.js";
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";

import { ToriiClient, TransactionStatusError } from "../src/toriiClient.js";
import { ToriiBrowserClient } from "../src/toriiBrowserClient.js";
import { readSseEvents, SSE_FRAME_MAX_CHARS } from "../src/toriiEventStream.js";
import { NexusAppClient } from "../src/nexusApp.js";
import { NoritoRpcClient } from "../src/noritoRpcClient.js";
import { TORII_TEST_NATIVE_BINDING } from "../src/toriiTestHooks.js";
import { ToriiDataModelMismatchError } from "../src/toriiCompatibility.js";
import { Filter, ListQueryError, ToriiError, ToriiHttpError, ToriiStreamGapError, field } from "../src/index.js";

const SIGNED_TRANSACTION = Uint8Array.of(0x01, 0xaa, 0xbb);
const TRANSACTION_HASH = `${"ab".repeat(31)}cd`;
const appliedStatus = {
  hash: TRANSACTION_HASH, scope: "global", resolved_from: "state",
  status: { kind: "Applied", block_height: 7 },
};

function jsonResponse(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function capabilities(dataModelVersion = 5) {
  return {
    abi_version: 1,
    data_model_version: dataModelVersion,
    signed_transaction_schema_hash_hex: signedTransactionSchemaHashHex,
    crypto: {
      sm: {
        enabled: false,
        default_hash: "sha2_256",
        allowed_signing: ["ed25519"],
        sm2_distid_default: "",
        openssl_preview: false,
        acceleration: { scalar: true, neon_sm3: false, neon_sm4: false, policy: "scalar-only" },
      },
      curves: { registry_version: 1, allowed_curve_ids: [1] },
    },
  };
}

function minimalSubmissionResponse() {
  return new Response(null, {
    status: 202,
    headers: {
      "x-iroha-entrypoint-hash": TRANSACTION_HASH,
      "x-iroha-signed-transaction-hash": TRANSACTION_HASH,
    },
  });
}

function transactionNative(overrides = {}) {
  return {
    encodeSignedTransactionVersioned: (payload) => Buffer.from(payload),
    hashSignedTransaction: () => Buffer.from(TRANSACTION_HASH, "hex"),
    ...overrides,
  };
}

test("a base URL path prefix is preserved for every request", async () => {
  const urls = [];
  const client = new ToriiClient("https://gateway.example/torii/", {
    fetchImpl: async (url) => {
      urls.push(String(url));
      return jsonResponse({ items: [], next_cursor: null });
    },
  });
  await client.domains.list();
  assert.deepEqual(urls, ["https://gateway.example/torii/v1/domains/query"]);
  const browserUrls = [];
  const browser = new ToriiBrowserClient("https://gateway.example/torii", {
    fetchImpl: async (url) => {
      browserUrls.push(String(url));
      return jsonResponse({ items: [], next_cursor: null });
    },
  });
  await browser.domains.list();
  assert.deepEqual(browserUrls, ["https://gateway.example/torii/v1/domains/query"]);
});

test("getHealth and getMetrics use the protocol probes /health and /metrics", async () => {
  const requests = [];
  const client = new ToriiClient("https://node.example", {
    fetchImpl: async (url, init) => {
      requests.push([String(url), new Headers(init.headers).get("accept")]);
      const text = String(url).endsWith("/health") ? "Healthy" : "# TYPE block_height gauge\nblock_height 7\n";
      return new Response(text, { status: 200, headers: { "content-type": "text/plain" } });
    },
  });
  assert.deepEqual(await client.getHealth(), { status: "Healthy" });
  assert.equal(await client.getMetrics(), "# TYPE block_height gauge\nblock_height 7\n");
  assert.deepEqual(requests, [
    ["https://node.example/health", "text/plain"],
    ["https://node.example/metrics", "text/plain"],
  ]);
  await assert.rejects(() => client.getMetrics({ asText: true }), /unsupported fields: asText/u);
});

test("fetch implementations are never invoked with a client receiver", async () => {
  const receivers = [];
  function strictFetch() {
    receivers.push(this);
    return Promise.resolve(jsonResponse({ items: [], next_cursor: null }));
  }
  await new ToriiClient("https://node.example", { fetchImpl: strictFetch }).domains.list();
  const browser = new ToriiBrowserClient("https://node.example", { fetchImpl: strictFetch });
  await browser.domains.list();
  await browser.getAccountCapabilities().catch(() => {});
  const rpc = new NoritoRpcClient("https://node.example", {
    fetchImpl: function rpcFetch() {
      receivers.push(this);
      return Promise.resolve(new Response(new Uint8Array([1]), { status: 200, headers: { "content-type": "application/x-norito" } }));
    },
  });
  await rpc.call("/v1/pipeline/transactions", new Uint8Array([1])).catch(() => {});
  assert(receivers.length >= 4);
  assert(receivers.every((receiver) => receiver === undefined), "fetch is called as a plain function");
});

test("the transaction preflight reads public capabilities without credentials and never poisons the client", async () => {
  const requests = [];
  let capabilityStatus = 503;
  const client = new ToriiClient("https://node.example", {
    fetchImpl: async (url, init) => {
      requests.push({ url: String(url), headers: new Headers(init.headers), credentials: init.credentials });
      if (String(url).endsWith("/v1/node/capabilities")) {
        return capabilityStatus === 200
          ? jsonResponse(capabilities())
          : jsonResponse({ code: "unavailable", message: "warming up" }, capabilityStatus);
      }
      return minimalSubmissionResponse();
    },
    maxRetries: 0,
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
  });
  await assert.rejects(
    () => client.submitTransaction(SIGNED_TRANSACTION),
    (error) => error instanceof ToriiHttpError && error.status === 503,
  );
  capabilityStatus = 200;
  await client.submitTransaction(SIGNED_TRANSACTION);
  assert.deepEqual(
    requests.map((request) => new URL(request.url).pathname),
    ["/v1/node/capabilities", "/v1/node/capabilities", "/v1/pipeline/transactions"],
  );
  const probe = requests[1];
  assert.equal(probe.credentials, "omit");
  assert.equal(probe.headers.get("x-iroha-signature"), null);
  await client.submitTransaction(SIGNED_TRANSACTION);
  assert.equal(requests.length, 4, "a successful probe is cached");
});

test("a duplicate-shaped capability conflict cannot start polling for an unsent transaction", async () => {
  const calls = [];
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    fetchImpl: async (url) => {
      calls.push(new URL(url).pathname);
      return jsonResponse({ code: "already_committed", message: "conflict" }, 409);
    },
  });
  client.waitForTransactionStatus = async () => { calls.push("wait"); };
  await assert.rejects(client.submitTransactionAndWait(SIGNED_TRANSACTION),
    (error) => error instanceof ToriiHttpError && error.status === 409);
  assert.deepEqual(calls, ["/v1/node/capabilities"]);
});

test("Node hashes and submits one snapshot even when resolving the waiter recycles the input", async () => {
  const bytes = Buffer.from(SIGNED_TRANSACTION);
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(), fetchImpl: unexpectedFetch,
  });
  Object.defineProperty(client, "waitForTransactionStatus", {
    get() {
      bytes.fill(0);
      return async () => appliedStatus;
    },
  });
  client.submitTransaction = async (sent) => assert.deepEqual(sent, Buffer.from(SIGNED_TRANSACTION));
  assert.deepEqual(await client.submitTransactionAndWait(bytes), appliedStatus);
});

test("Node checks cancellation after resolving capabilities and before dispatch", async () => {
  for (const method of ["waitForTransactionStatus", "submitTransaction"]) {
    const controller = new AbortController();
    const client = new ToriiClient("https://node.example", {
      [TORII_TEST_NATIVE_BINDING]: transactionNative(), fetchImpl: unexpectedFetch,
    });
    let posts = 0;
    client.submitTransaction = async () => { posts++; };
    client.waitForTransactionStatus = async () => appliedStatus;
    const delegate = client[method];
    Object.defineProperty(client, method, {
      get() {
        controller.abort(null);
        return delegate;
      },
    });
    await assert.rejects(client.submitTransactionAndWait(SIGNED_TRANSACTION, {
      signal: controller.signal,
    }), (reason) => reason === null);
    assert.equal(posts, 0);
  }
});

test("Node stops waiting for delegated submission and finality on abort", async () => {
  for (const method of ["submitTransaction", "waitForTransactionStatus"]) {
    const controller = new AbortController();
    const client = new ToriiClient("https://node.example", {
      [TORII_TEST_NATIVE_BINDING]: transactionNative(), fetchImpl: unexpectedFetch,
    });
    client.submitTransaction = async () => {};
    client.waitForTransactionStatus = async () => appliedStatus;
    const ready = Promise.withResolvers();
    const stalled = Promise.withResolvers();
    client[method] = (_, { signal }) => {
      ready.resolve(signal);
      return stalled.promise;
    };
    const result = client.submitTransactionAndWait(SIGNED_TRANSACTION, { signal: controller.signal });
    const signal = await ready.promise;
    controller.abort(null);
    try {
      await assert.rejects(Promise.race([result, new Promise((resolve) => {
        setImmediate(() => resolve("still waiting"));
      })]), (reason) => reason === null);
      assert.ok(signal.aborted);
    } finally {
      stalled.reject(new Error("late failure"));
    }
  }
});

test("Node enforces both zero and finite deadlines on a delegated finality wait", async (t) => {
  let elapsed = 0;
  t.mock.method(performance, "now", () => elapsed);
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(), fetchImpl: unexpectedFetch,
  });
  client.submitTransaction = async () => {};
  const reads = [];
  client.waitForTransactionStatus = async (_, { signal }) => {
    reads.push(signal);
    elapsed += 10;
    return appliedStatus;
  };
  for (const timeoutMs of [0, 10]) {
    await assert.rejects(client.submitTransactionAndWait(SIGNED_TRANSACTION, { timeoutMs }),
      (error) => error.name === "TransactionTimeoutError" && error.hashHex === TRANSACTION_HASH);
  }
  assert.equal(reads.length, 1);
  assert.equal(reads[0].aborted, true);
});

test("Node submission preserves the built-in waiter's attempt and payload diagnostics", async () => {
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(), fetchImpl: unexpectedFetch,
  });
  const queued = {
    hash: TRANSACTION_HASH, scope: "global", resolved_from: "queue", status: { kind: "Queued" },
  };
  client.submitTransaction = async () => {};
  client.getTransactionStatus = async () => queued;
  await assert.rejects(client.submitTransactionAndWait(SIGNED_TRANSACTION, { maxAttempts: 1 }), {
    name: "TransactionTimeoutError", hashHex: TRANSACTION_HASH, attempts: 1, payload: queued,
  });
});

test("Node validates delegated progress before reporting it to the status observer", async () => {
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(), fetchImpl: unexpectedFetch,
  });
  const seen = [];
  client.submitTransaction = async () => {};
  client.waitForTransactionStatus = async (_hash, { onStatus }) => {
    for (const [kind, record] of [
      ["Applied", null],
      [null, appliedStatus],
      ["Rejected", appliedStatus],
      ["Applied", { ...appliedStatus, hash: "cd".repeat(32) }],
      ["Applied", { ...appliedStatus, scope: "local" }],
      ["Applied", { ...appliedStatus, status: { kind: "Applied" } }],
    ]) {
      await assert.rejects(async () => onStatus(kind, record, 1), /status|scope|hash|height/iu);
    }
    await onStatus(null, null, 1);
    await onStatus("Applied", appliedStatus, 2);
    return appliedStatus;
  };
  const result = await client.submitTransactionAndWait(SIGNED_TRANSACTION, {
    onStatus: (kind, record, attempt) => { seen.push([kind, record, attempt]); },
  });
  assert.deepEqual(result, appliedStatus);
  assert.deepEqual(seen, [[null, null, 1], ["Applied", appliedStatus, 2]]);
});

test("Node snapshots a synchronous delegated wait result before it can change", async () => {
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(), fetchImpl: unexpectedFetch,
  });
  client.submitTransaction = async () => {};
  const observed = [];
  client.waitForTransactionStatus = (_hash, { onStatus }) => {
    const reply = structuredClone(appliedStatus);
    reply.status.kind = "Rejected";
    queueMicrotask(() => {
      reply.status.kind = "Applied";
      onStatus("Applied", reply, 1);
    });
    return reply;
  };
  await assert.rejects(client.submitTransactionAndWait(SIGNED_TRANSACTION, {
    onStatus: (kind) => { observed.push(kind); },
  }), { name: "TypeError", hashHex: TRANSACTION_HASH });
  assert.deepEqual(observed, []);
});

test("Node captures the finality waiter before dispatch and validates its snapshot", async () => {
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(), fetchImpl: unexpectedFetch,
  });
  let posts = 0;
  let lookups = 0;
  let reply = structuredClone(appliedStatus);
  client.submitTransaction = async () => { posts++; };
  client.waitForTransactionStatus = undefined;
  await assert.rejects(client.submitTransactionAndWait(SIGNED_TRANSACTION), /waitForTransactionStatus/u);
  assert.equal(posts, 0);
  Object.defineProperty(client, "waitForTransactionStatus", {
    get() {
      assert.equal(lookups++, posts);
      return async function (hash) {
        assert.equal(this, client);
        assert.equal(hash, TRANSACTION_HASH);
        return reply;
      };
    },
  });
  const result = await client.submitTransactionAndWait(SIGNED_TRANSACTION);
  reply.status.kind = "Rejected";
  assert.deepEqual(result, appliedStatus);
  reply = { ...appliedStatus, resolved_from: "queue" };
  await assert.rejects(client.submitTransactionAndWait(SIGNED_TRANSACTION),
    (error) => error.hashHex === TRANSACTION_HASH && /Applied/u.test(error.message));
  assert.equal(lookups, 2);
  assert.equal(posts, 2);
});

test("only duplicate responses for the submitted identity start polling", async () => {
  const other = "cd".repeat(32);
  for (const key of ["tx_hash", "entrypoint_hash"]) {
    let posts = 0;
    let waits = 0;
    const client = new ToriiClient("https://node.example", {
      [TORII_TEST_NATIVE_BINDING]: transactionNative(),
      fetchImpl: async (url) => {
        if (String(url).endsWith("/capabilities")) return jsonResponse(capabilities());
        return jsonResponse({
          code: "already_committed", message: "duplicate",
          details: { [key]: ++posts === 1 ? other : TRANSACTION_HASH },
        }, 409);
      },
    });
    client.waitForTransactionStatus = async (hash) => { waits += 1; return { ...appliedStatus, hash }; };
    await assert.rejects(client.submitTransactionAndWait(SIGNED_TRANSACTION),
      (error) => error instanceof ToriiHttpError && error.status === 409);
    assert.equal(waits, 0);
    assert.deepEqual(await client.submitTransactionAndWait(SIGNED_TRANSACTION), appliedStatus);
    assert.equal(posts, 2);
    assert.equal(waits, 1);
  }
});

for (const method of ["registerSorafsPinManifest", "registerSorafsPinManifestTyped"]) {
  test(`${method} binds the admission to the signed transaction and the pin endpoint`, async () => {
    const admission = { status: "submitted", tx_hash_hex: TRANSACTION_HASH, manifest_digest_hex: "bc".repeat(32) };
    let reply;
    let posts = 0;
    const client = new ToriiClient("https://node.example", {
      [TORII_TEST_NATIVE_BINDING]: transactionNative(),
      retryMethods: ["POST"], maxRetries: 2, backoffInitialMs: 1,
      fetchImpl: (_url, init) => {
        if (init.method === "GET") return jsonResponse(capabilities());
        posts++;
        assert.equal(init.redirect, "error");
        return reply;
      },
    });
    const submit = () => client[method](SIGNED_TRANSACTION);
    reply = jsonResponse(admission, 202);
    assert.deepEqual(await submit(), admission);
    const json = JSON.stringify(admission);
    const invalid = [
      jsonResponse({ ...admission, tx_hash_hex: "cd".repeat(32) }, 202),
      jsonResponse({ ...admission, manifest_digest_hex: "BC".repeat(32) }, 202),
      jsonResponse({ ...admission, status: "confirmed" }, 202),
      jsonResponse({ ...admission, pin_fee: "1" }, 202),
      new Response(json.replace("{", '{"status":"rejected",'), {
        status: 202, headers: { "content-type": "application/json" },
      }),
      new Response(json, { status: 202 }),
      new Response(" ".repeat(1024 * 1024) + json, {
        status: 202, headers: { "content-type": "application/json" },
      }),
      { status: 202, url: "https://node.example/other", body: Response.json(admission).body,
        headers: new Headers({ "content-type": "application/json" }) },
      ...["x-iroha-entrypoint-hash", "x-iroha-signed-transaction-hash", "x-iroha-reject-code"].map((key) =>
        Response.json(admission, { status: 202, headers: { [key]: "cd".repeat(32) } })),
    ];
    for (reply of invalid) await assert.rejects(submit());
    assert.equal(posts, 1 + invalid.length);
  });
}

test("pin registration observes cancellation even when fetch ignores its signal", { timeout: 5000 }, async () => {
  const pending = Promise.withResolvers();
  const started = Promise.withResolvers();
  const controller = new AbortController();
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    fetchImpl: (_url, init) => {
      if (init.method === "GET") return jsonResponse(capabilities());
      started.resolve();
      return pending.promise;
    },
  });
  const outcome = client.registerSorafsPinManifest(SIGNED_TRANSACTION, { signal: controller.signal })
    .catch((error) => error);
  await started.promise;
  const reason = new Error("disconnected");
  controller.abort(reason);
  try {
    assert.equal(await Promise.race([outcome, new Promise((resolve) => setImmediate(resolve, "stuck"))]), reason);
  } finally {
    pending.resolve(jsonResponse({}, 202));
    await outcome;
  }
});

test("cancelling the last submission detaches a stalled capability probe before immediate retry", async () => {
  for (const method of ["submitTransaction", "submitTransactionBatch", "registerSorafsPinManifest"]) {
    const controller = new AbortController();
    const first = Promise.withResolvers();
    const signals = [];
    let posts = 0;
    const client = new ToriiClient("https://node.example", {
      [TORII_TEST_NATIVE_BINDING]: transactionNative(), timeoutMs: 0, maxRetries: 0,
      fetchImpl: (url, init) => {
        if (init.method === "POST") {
          posts++;
          return minimalSubmissionResponse();
        }
        signals.push(init.signal);
        return signals.length === 1 ? first.promise : jsonResponse(capabilities());
      },
    });
    const input = method === "submitTransactionBatch" ? [SIGNED_TRANSACTION] : SIGNED_TRANSACTION;
    const cancelled = client[method](input, { signal: controller.signal });
    const reason = new Error("caller left");
    controller.abort(reason);
    const retry = client.submitTransaction(SIGNED_TRANSACTION);
    try {
      await assert.rejects(cancelled, (error) => error === reason);
      assert.equal(signals.length, 2, method);
      assert.equal(signals[0].aborted, true);
      await retry;
      assert.equal(posts, 1);
    } finally {
      first.resolve(jsonResponse(capabilities()));
      await Promise.allSettled([cancelled, retry]);
    }
  }
});

test("a caller cancelled during signal registration cannot start a capability probe", async () => {
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    fetchImpl: () => minimalSubmissionResponse(),
  });
  let probes = 0;
  client.getNodeCapabilities = () => {
    probes++;
    return { dataModelVersion: 5, signedTransactionSchemaHashHex };
  };
  const signal = {
    aborted: false,
    reason: new Error("cancelled while subscribing"),
    addEventListener(_type, listener) {
      this.aborted = true;
      listener();
    },
    removeEventListener() {},
  };
  await assert.rejects(client.submitTransaction(SIGNED_TRANSACTION, { signal }),
    (reason) => reason === signal.reason);
  assert.equal(probes, 0);
  await client.submitTransaction(SIGNED_TRANSACTION);
  assert.equal(probes, 1);
});

test("a submission started during signal registration shares the same capability probe", { timeout: 5000 }, async () => {
  let probes = 0;
  let posts = 0;
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    fetchImpl: () => { posts++; return minimalSubmissionResponse(); },
  });
  client.getNodeCapabilities = () => {
    probes++;
    return { dataModelVersion: 5, signedTransactionSchemaHashHex };
  };
  let sibling;
  const signal = {
    aborted: false,
    addEventListener() { sibling ??= client.submitTransaction(SIGNED_TRANSACTION); },
    removeEventListener() {},
  };
  const original = client.submitTransaction(SIGNED_TRANSACTION, { signal });
  await Promise.all([original, sibling]);
  assert.equal(probes, 1);
  assert.equal(posts, 2);
});

test("one cancelled caller cannot interrupt a capability probe shared by another submission", async () => {
  const pending = Promise.withResolvers();
  const controller = new AbortController();
  const signals = [];
  let posts = 0;
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(), timeoutMs: 0,
    fetchImpl: (url, init) => {
      if (init.method === "POST") {
        posts++;
        return minimalSubmissionResponse();
      }
      signals.push(init.signal);
      return pending.promise;
    },
  });
  const cancelled = client.submitTransaction(SIGNED_TRANSACTION, { signal: controller.signal });
  const survivor = client.submitTransaction(SIGNED_TRANSACTION);
  controller.abort(null);
  pending.resolve(jsonResponse(capabilities()));
  await assert.rejects(cancelled, (reason) => reason === null);
  await survivor;
  await client.submitTransaction(SIGNED_TRANSACTION);
  assert.equal(signals.length, 1);
  assert.equal(signals[0].aborted, false);
  assert.equal(posts, 2);
});

test("an abandoned capability result cannot match the client while a later probe is in flight", async () => {
  const pending = [Promise.withResolvers(), Promise.withResolvers()];
  const controller = new AbortController();
  let probes = 0;
  let posts = 0;
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    fetchImpl: () => { posts++; return minimalSubmissionResponse(); },
  });
  client.getNodeCapabilities = () => pending[probes++]?.promise ?? { dataModelVersion: 5, signedTransactionSchemaHashHex };
  const first = client.submitTransaction(SIGNED_TRANSACTION, { signal: controller.signal });
  controller.abort();
  await assert.rejects(first, { name: "AbortError" });
  const second = client.submitTransaction(SIGNED_TRANSACTION);
  pending[0].resolve({ dataModelVersion: 5, signedTransactionSchemaHashHex });
  await new Promise((resolve) => setImmediate(resolve));
  const third = client.submitTransaction(SIGNED_TRANSACTION);
  pending[1].resolve({ dataModelVersion: 6 });
  const results = await Promise.allSettled([second, third]);
  assert.equal(probes, 2);
  assert.equal(posts, 0);
  for (const result of results) assert.ok(result.reason instanceof ToriiDataModelMismatchError);
  await client.submitTransaction(SIGNED_TRANSACTION);
  assert.equal(probes, 3);
  assert.equal(posts, 1);
});

test("a capability advert with an explicit rejection cannot authorize a submission", async () => {
  let posts = 0;
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    fetchImpl: (url, init) => {
      if (init.method === "POST") { posts++; return minimalSubmissionResponse(); }
      return Response.json(capabilities(), { headers: { "x-iroha-reject-code": "busy" } });
    },
  });
  await assert.rejects(client.submitTransaction(SIGNED_TRANSACTION), /rejection code/u);
  assert.equal(posts, 0);
});

test("browser capability discovery rejects contradictory success responses", async () => {
  const client = new ToriiBrowserClient("https://node.example", {
    fetchImpl: () => Response.json(capabilities(), { headers: { "x-iroha-reject-code": "busy" } }),
  });
  await assert.rejects(client.getNodeCapabilities(), /rejection code/u);
});

test("browser status polling checks the same status that selected the success path", async () => {
  const client = new ToriiBrowserClient("https://node.example", {
    fetchImpl: () => {
      const response = Response.json(appliedStatus, { headers: { "x-iroha-reject-code": "busy" } });
      return { ok: true, body: response.body, headers: response.headers };
    },
  });
  await assert.rejects(client.getTransactionStatus(TRANSACTION_HASH), /rejection code/u);
});

test("Node checks rejection headers against the actual transaction status response", async () => {
  const client = new ToriiClient("https://node.example", {
    fetchImpl: () => Object.defineProperty(
      Response.json(appliedStatus, { headers: { "x-iroha-reject-code": "busy" } }),
      "status", { value: 202 },
    ),
  });
  await assert.rejects(client.getTransactionStatus(TRANSACTION_HASH), /rejection code/u);
});

test("an ignored capability timeout does not pin the shared submission preflight", { timeout: 5000 }, async () => {
  const pending = Promise.withResolvers();
  const expired = Promise.withResolvers();
  let probes = 0;
  let posts = 0;
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    timeoutMs: 100,
    maxRetries: 0,
    fetchImpl: async (url, { signal }) => {
      if (String(url).endsWith("/capabilities")) {
        if (++probes > 1) return jsonResponse(capabilities());
        signal.addEventListener("abort", () => expired.resolve(), { once: true });
        return pending.promise;
      }
      posts += 1;
      return minimalSubmissionResponse();
    },
  });
  const first = client.submitTransaction(SIGNED_TRANSACTION);
  const outcome = first.then(() => "submitted", () => "timed out");
  await expired.promise;
  try {
    assert.equal(await Promise.race([outcome, new Promise((resolve) => setImmediate(resolve, "stuck"))]), "timed out");
    assert.equal(posts, 0);
    await client.submitTransaction(SIGNED_TRANSACTION);
    assert.equal(probes, 2);
    assert.equal(posts, 1);
  } finally {
    pending.resolve(jsonResponse(capabilities()));
    await outcome;
  }
  assert.equal(posts, 1, "a late capability response must not dispatch the expired transaction");
});

const AMBIGUOUS_NODE_VERSIONS = [
  '{"abi_version":1,"data_model_version":9,"data_\\u006dodel_version":5}',
  '{"abi_version":1,"data_model_version":5.0000000000000001}',
  '{"abi_version":1,"data_model_version":"005"}',
  '{"abi_version":65536,"data_model_version":5}',
  '{"abi_version":1,"data_model_version":4294967296}',
].map((versions) => `${versions.slice(0, -1)},"crypto":${JSON.stringify(capabilities().crypto)}}`);

test("submission preflight never caches a rounded or ambiguous version", async () => {
  let probes = 0;
  let posts = 0;
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    fetchImpl: async (_url, init) => {
      if (init.method === "POST") {
        posts += 1;
        return minimalSubmissionResponse();
      }
      const body = AMBIGUOUS_NODE_VERSIONS[probes++];
      return body === undefined ? jsonResponse(capabilities())
        : new Response(body, { headers: { "content-type": "application/json" } });
    },
  });
  for (const body of AMBIGUOUS_NODE_VERSIONS) {
    await assert.rejects(client.submitTransaction(SIGNED_TRANSACTION), undefined, body);
    assert.equal(posts, 0);
  }
  await client.submitTransaction(SIGNED_TRANSACTION);
  assert.equal(probes, AMBIGUOUS_NODE_VERSIONS.length + 1);
  assert.equal(posts, 1);
});

test("browser node discovery rejects ambiguous versions and non-JSON media types", async () => {
  for (const [body, mediaType] of [
    ...AMBIGUOUS_NODE_VERSIONS.map((text) => [text, "application/json"]),
    [JSON.stringify(capabilities()), "text/plain"],
  ]) {
    const client = new ToriiBrowserClient("https://node.example", {
      fetchImpl: async () => new Response(body, {
        headers: { "content-type": mediaType },
      }),
    });
    await assert.rejects(client.getNodeCapabilities(), undefined, body);
  }
});

test("submission preflight never caches capabilities returned by a different endpoint", async () => {
  const probes = [];
  let posts = 0;
  const client = new ToriiClient("https://node.example/prefix", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    fetchImpl: async (url, init) => {
      if (init.method === "POST") {
        posts += 1;
        return minimalSubmissionResponse();
      }
      probes.push(init.redirect);
      const response = jsonResponse(capabilities());
      const expected = "https://node.example/prefix/v1/node/capabilities";
      assert.equal(String(url), expected);
      return {
        body: response.body, status: 200, headers: response.headers,
        redirected: probes.length === 1, url: probes.length === 2 ? "https://other.example/" : expected,
      };
    },
  });
  await assert.rejects(client.submitTransaction(SIGNED_TRANSACTION), /redirect/u);
  await assert.rejects(client.submitTransaction(SIGNED_TRANSACTION), /URL/u);
  assert.equal(posts, 0);
  await client.submitTransaction(SIGNED_TRANSACTION);
  assert.equal(posts, 1);
  assert.deepEqual(probes, ["error", "error", "error"]);
});

test("a data-model mismatch is reported and probed again on the next submission", async () => {
  let version = 9;
  let probes = 0;
  const client = new ToriiClient("https://node.example", {
    fetchImpl: async (url) => {
      if (String(url).endsWith("/v1/node/capabilities")) {
        probes += 1;
        return jsonResponse(capabilities(version));
      }
      return minimalSubmissionResponse();
    },
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
  });
  await assert.rejects(
    () => client.submitTransaction(SIGNED_TRANSACTION),
    (error) => error instanceof ToriiDataModelMismatchError && error.actual === 9,
  );
  version = 5;
  await client.submitTransaction(SIGNED_TRANSACTION);
  assert.equal(probes, 2);
});

test("transaction preflight blocks invalid schema adverts before POST and retries with the Rust hash", async () => {
  const requests = [];
  const advert = capabilities();
  const client = new ToriiClient("https://node.example", {
    fetchImpl: async (url, init) => {
      const path = new URL(url).pathname;
      requests.push(`${init.method} ${path}`);
      return path === "/v1/node/capabilities" ? jsonResponse(advert) : minimalSubmissionResponse();
    },
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
  });

  for (const invalid of [
    undefined, null, 42, "", "ab", "x".repeat(32), signedTransactionSchemaHashHex.toUpperCase(),
    ` ${signedTransactionSchemaHashHex}`, "00".repeat(16),
  ]) {
    // JSON serialization omits the field when its value is undefined.
    advert.signed_transaction_schema_hash_hex = invalid;
    await assert.rejects(client.submitTransaction(SIGNED_TRANSACTION), /signed_transaction_schema_hash_hex/u);
    assert.deepEqual(requests.splice(0), ["GET /v1/node/capabilities"]);
  }
  await assert.rejects(client.submitTransactionBatch([SIGNED_TRANSACTION]), /signed_transaction_schema_hash_hex/u);
  assert.deepEqual(requests.splice(0), ["GET /v1/node/capabilities"]);

  advert.signed_transaction_schema_hash_hex = signedTransactionSchemaHashHex;
  await client.submitTransaction(SIGNED_TRANSACTION);
  await client.submitTransaction(SIGNED_TRANSACTION);
  assert.deepEqual(requests, [
    "GET /v1/node/capabilities", "POST /v1/pipeline/transactions", "POST /v1/pipeline/transactions",
  ]);
});

test("submitTransactionAndWait derives the transaction hash and verifies an asserted one", async () => {
  const statusQueries = [];
  let submissions = 0;
  const fetchImpl = async (url) => {
    const parsed = new URL(String(url));
    if (parsed.pathname === "/v1/node/capabilities") return jsonResponse(capabilities());
    if (parsed.pathname === "/v1/pipeline/transactions") {
      submissions += 1;
      return minimalSubmissionResponse();
    }
    statusQueries.push(parsed.searchParams.get("hash"));
    return jsonResponse({
      hash: parsed.searchParams.get("hash"),
      status: { kind: "Applied", block_height: 3 },
      scope: "global",
      resolved_from: "state",
    });
  };
  const client = new ToriiClient("https://node.example", {
    fetchImpl,
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
  });
  const status = await client.submitTransactionAndWait(SIGNED_TRANSACTION, { intervalMs: 0 });
  assert.equal(status.hash, TRANSACTION_HASH);
  assert.deepEqual(statusQueries, [TRANSACTION_HASH]);
  await client.submitTransactionAndWait(SIGNED_TRANSACTION, { hashHex: TRANSACTION_HASH, intervalMs: 0 });
  await assert.rejects(
    () => client.submitTransactionAndWait(SIGNED_TRANSACTION, { hashHex: `${"11".repeat(31)}13` }),
    /does not match the signed transaction hash/u,
  );
  assert.equal(submissions, 2, "a mismatched hash is rejected before submission");
});

function sseResponse(chunks, { onCancel } = {}) {
  const encoder = new TextEncoder();
  return new Response(
    new ReadableStream({
      start(controller) {
        for (const chunk of chunks) controller.enqueue(encoder.encode(chunk));
      },
      cancel() {
        onCancel?.();
      },
    }),
    { status: 200, headers: { "content-type": "text/event-stream" } },
  );
}

test("SSE accepts a frame at the limit when the blank line spans reads", async () => {
  const frame = 'data: {"n":1}\n:'.padEnd(SSE_FRAME_MAX_CHARS, "x");
  for (const chunks of [[frame + "\n", "\n"], [frame + "\r", "\n\r\n"]]) {
    const events = readSseEvents(sseResponse(chunks).body, { throwIfAborted() {} });
    assert.deepEqual((await events.next()).value.data, { n: 1 });
    await events.return();
  }
});

test("SSE delivers earlier events before an oversized frame in the same read", async () => {
  const oversized = ":".padEnd(SSE_FRAME_MAX_CHARS + 1, "x");
  for (const ending of ["\n\n", ""]) {
    let cancelled = 0;
    const response = sseResponse(['data: {"n":1}\n\n' + oversized + ending], {
      onCancel: () => { cancelled += 1; },
    });
    const events = readSseEvents(response.body, { throwIfAborted() {} });
    assert.deepEqual((await events.next()).value.data, { n: 1 });
    await assert.rejects(events.next(), /SSE frame exceeds/u);
    assert.equal(cancelled, 1);
  }
});

test("SSE flushes strict UTF-8 validation at EOF", async () => {
  const body = new Response(Uint8Array.of(0xc2)).body;
  const events = readSseEvents(body, { fatal: true, throwIfAborted() {} });
  await assert.rejects(events.next(), TypeError);
});

for (const Client of [ToriiClient, ToriiBrowserClient]) {
  test(Client.name + " splits SSE at blank lines across UTF-8, CRLF, CR and LF chunks", async () => {
    const bytes = new TextEncoder().encode(
      ': ping\r\n\r\nid: 7\r\nretry: 15\r\ndata: {"text":\r\ndata: "東京"}\r\n\r\n' +
      'data: {"n":2}\n\r\ndata: {"n":3}\r\rdata: {"n":4}\r\n\n' +
      'data: {"unfinished":true}\n',
    );
    const client = new Client("https://node.example", {
      fetchImpl: async () => new Response(new ReadableStream({
        start(controller) {
          for (const byte of bytes) controller.enqueue(Uint8Array.of(byte));
          controller.close();
        },
      }), { headers: { "content-type": "text/event-stream" } }),
    });
    const stream = client.streamEvents();
    assert.deepEqual((await stream.next()).value, {
      data: { text: "東京" }, raw: '{"text":\n"東京"}', id: "7", retry: 15, event: null,
    });
    for (const n of [2, 3, 4]) assert.deepEqual((await stream.next()).value.data, { n });
    if (Client === ToriiClient) {
      assert.equal((await stream.next()).done, true);
    } else {
      await assert.rejects(stream.next(), (error) => error.code === "stream_unexpected_eof");
    }
  });

  test(Client.name + " discards buffered events after cancellation", async () => {
    let cancelled = 0;
    const controller = new AbortController();
    const client = new Client("https://node.example", {
      fetchImpl: async () => sseResponse(['data: {"n":1}\n\ndata: {"n":2}\n\n'], {
        onCancel: () => { cancelled += 1; },
      }),
    });
    const stream = client.streamEvents({ signal: controller.signal });
    assert.deepEqual((await stream.next()).value.data, { n: 1 });
    controller.abort(new Error("stop reading events"));
    await assert.rejects(stream.next(), /stop reading events/u);
    assert.equal(cancelled, 1);
  });

  test(Client.name + " cancels before SSE headers arrive and disposes late responses", async () => {
    let dispatch;
    const started = new Promise((resolve) => { dispatch = resolve; });
    let release;
    const pending = new Promise((resolve) => { release = resolve; });
    const controller = new AbortController();
    const client = new Client("https://node.example", {
      fetchImpl: () => { dispatch(); return pending; },
    });
    const stream = client.streamEvents({ signal: controller.signal });
    const next = stream.next();
    await started;
    controller.abort(new Error("aborted during connect"));
    let cancelled = 0;
    const outcome = next.then(() => "event", (error) => error);
    const beforeRelease = await Promise.race([outcome, new Promise((resolve) => setImmediate(resolve))]);
    release(sseResponse([], { onCancel: () => { cancelled += 1; } }));
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(beforeRelease, controller.signal.reason);
    assert.equal(cancelled, 1);
  });
}

test("streamEvents sends the canonical text filter and stops when the caller aborts", async () => {
  let requested;
  let cancelled = 0;
  const client = new ToriiClient("https://node.example", {
    fetchImpl: async (url) => {
      requested = new URL(String(url));
      return sseResponse(['data: {"category":"Other","event":"Time","summary":"t"}\n\n'], { onCancel: () => { cancelled += 1; } });
    },
  });
  const filter = field("tx_hash").eq("abc").and(field("tx_status").in(["Approved", "Rejected"]));
  const controller = new AbortController();
  const events = client.streamEvents({ filter, signal: controller.signal });
  const first = await events.next();
  assert.deepEqual(first.value.data, { category: "Other", event: "Time", summary: "t" });
  assert.equal(requested.pathname, "/v1/events/sse");
  assert.equal(requested.searchParams.get("filter"), 'tx_hash = "abc" and tx_status in ["Approved", "Rejected"]');
  const next = events.next();
  controller.abort(new Error("unsubscribe"));
  await assert.rejects(next, /unsubscribe/u);
  assert.equal(cancelled, 1, "aborting cancels the response body");

  const open = client.streamEvents({ filter: 'block_status = "Committed"' });
  await open.next();
  assert.equal(requested.searchParams.get("filter"), 'block_status = "Committed"');
  await open.return();
  assert.equal(cancelled, 2, "leaving the loop cancels the response body");
});

test("event filters reject the retired object shapes", () => {
  const client = new ToriiClient("https://node.example", { fetchImpl: async () => jsonResponse({}) });
  for (const retired of [{ Pipeline: { Block: {} } }, { VerifyingKey: { id_matcher: {} } }, { Eq: ["a", 1] }]) {
    assert.throws(
      () => client.streamEvents({ filter: retired }),
      (error) => error instanceof ListQueryError && error.code === "invalid_filter",
    );
  }
  assert.throws(
    () => client.streamEvents({ filter: field("metadata.x").eq({ a: 1 }) }),
    /no text form/u,
  );
});

test("ToriiBrowserClient.streamEvents filters with the same grammar and surfaces gaps", async () => {
  let requested;
  const client = new ToriiBrowserClient("https://node.example", {
    fetchImpl: async (url) => {
      requested = new URL(String(url));
      return sseResponse([
        'data: {"category":"Pipeline","event":"Block","status":"Committed"}\n\n',
        'event: stream_error\ndata: {"code":"lagged","message":"dropped 3 events","dropped_messages":3}\n\n',
      ]);
    },
  });
  const seen = [];
  await assert.rejects(
    (async () => {
      for await (const event of client.streamEvents({ filter: Filter.parse("tx_status = 'Approved'") })) {
        seen.push(event.data);
      }
    })(),
    (error) => {
      assert(error instanceof ToriiStreamGapError);
      assert.equal(error.code, "lagged");
      assert.equal(error.droppedMessages, 3);
      return true;
    },
  );
  assert.deepEqual(seen, [{ category: "Pipeline", event: "Block", status: "Committed" }]);
  assert.equal(requested.pathname, "/v1/events/sse");
  assert.equal(requested.searchParams.get("filter"), 'tx_status = "Approved"');
});

test("ToriiBrowserClient.streamEvents stops on abort and on early exit", { timeout: 5_000 }, async () => {
  let cancelled = 0;
  const client = new ToriiBrowserClient("https://node.example", {
    fetchImpl: async () => sseResponse(['data: {"category":"Other","event":"Time","summary":"t"}\n\n'], { onCancel: () => { cancelled += 1; } }),
  });
  const controller = new AbortController();
  controller.signal.addEventListener("abort", (event) => event.stopImmediatePropagation());
  const events = client.streamEvents({ filter: 'block_status = "Applied"', signal: controller.signal });
  assert.deepEqual((await events.next()).value.data, { category: "Other", event: "Time", summary: "t" });
  const pending = events.next();
  // Let the stream subscribe and block on the next read before cancelling.
  await new Promise((resolve) => setImmediate(resolve));
  controller.abort(new Error("unsubscribe"));
  await assert.rejects(pending, /unsubscribe/u);
  assert.equal(cancelled, 1, "aborting cancels the response body");

  const open = client.streamEvents();
  await open.next();
  await open.return();
  assert.equal(cancelled, 2, "leaving the loop cancels the response body");
});

test("a rejected event filter surfaces the server error envelope on both clients", async () => {
  const envelope = {
    code: "invalid_filter",
    message: "invalid `filter`: unknown field `tx_stat` (column 1)",
    details: { field: "filter", actual: "tx_stat", expected: "tx_hash, tx_status, block_height", hint: "tx_status" },
  };
  const fetchImpl = async () => jsonResponse(envelope, 400);
  for (const client of [
    new ToriiClient("https://node.example", { fetchImpl, maxRetries: 0 }),
    new ToriiBrowserClient("https://node.example", { fetchImpl }),
  ]) {
    await assert.rejects(
      client.streamEvents({ filter: 'tx_stat = "Applied"' }).next(),
      (error) => {
        assert(error instanceof ToriiHttpError, client.constructor.name);
        assert.equal(error.status, 400);
        assert.equal(error.code, "invalid_filter");
        assert.equal(error.errorMessage, envelope.message);
        assert.deepEqual(error.details, envelope.details);
        assert.equal(typeof error.details.expected, "string", "expected fields are a comma-separated string");
        return true;
      },
    );
  }
});

test("ToriiBrowserClient.getNodeCapabilities is an unsigned public read", async () => {
  const requests = [];
  const client = new ToriiBrowserClient("https://node.example", {
    defaultHeaders: { Authorization: "Bearer testing", "X-API-Token": "test-token" },
    fetchImpl: async (url, init) => {
      requests.push({ url: new URL(String(url)), init });
      if (requests.length > 1) return jsonResponse({ message: "bad status request" }, 400);
      return jsonResponse(capabilities());
    },
  });
  const advert = await client.getNodeCapabilities();
  assert.equal(advert.data_model_version, 5);
  assert.equal(requests.length, 1);
  assert.equal(requests[0].url.pathname, "/v1/node/capabilities");
  assert.equal(requests[0].init.method, "GET");
  assert.equal(requests[0].init.credentials, "omit");
  assert.equal(new Headers(requests[0].init.headers).get("authorization"), null);
  assert.equal(new Headers(requests[0].init.headers).get("x-api-token"), null);
  assert.equal(requests[0].init.redirect, "error");
  assert.equal(new Headers(requests[0].init.headers).get("accept"), "application/json");
  assert.equal(new Headers(requests[0].init.headers).get("x-iroha-signature"), null);
  await assert.rejects(
    () => client.getNodeCapabilities({ sign: () => ({}) }),
    /unsupported/u,
  );
  await assert.rejects(client.getTransactionStatus(TRANSACTION_HASH), ToriiHttpError);
  const headers = new Headers(requests[1].init.headers);
  assert.equal(headers.get("authorization"), "Bearer testing");
  assert.equal(headers.get("x-api-token"), "test-token");
});

for (const method of ["getNodeCapabilities", "getAccountCapabilities"]) {
  test(`browser ${method} preserves cancellation before handling a late response`, async () => {
    const controller = new AbortController();
    controller.signal.addEventListener("abort", (event) => event.stopImmediatePropagation());
    const reason = new Error("cancel preflight");
    const client = new ToriiBrowserClient("https://node.example", {
      timeoutMs: 5_000,
      fetchImpl: async (_, { signal }) => {
        signal.addEventListener("abort", (event) => event.stopImmediatePropagation());
        controller.abort(reason);
        return jsonResponse({}, 403);
      },
    });
    await assert.rejects(client[method]({ signal: controller.signal }), (error) => error === reason);
  });
}

test("browser node capabilities must come from the configured endpoint", async () => {
  const expected = "https://node.example/prefix/v1/node/capabilities";
  const client = new ToriiBrowserClient("https://node.example/prefix", {
    fetchImpl: async (url) => {
      assert.equal(String(url), expected);
      const response = jsonResponse(capabilities());
      return {
        status: response.status, body: response.body, headers: response.headers,
        url: "https://node.example/v1/node/capabilities", redirected: false,
      };
    },
  });
  await assert.rejects(client.getNodeCapabilities(), /URL/u);
});

test("browser node capabilities reject empty, non-object and oversized replies", async () => {
  for (const body of ["", "null", "[]", JSON.stringify({ padding: " ".repeat(1024 * 1024) })]) {
    const client = new ToriiBrowserClient("https://node.example", {
      fetchImpl: async () => new Response(body, { headers: { "content-type": "application/json" } }),
    });
    await assert.rejects(client.getNodeCapabilities(), /object|JSON|exceeds/u);
  }
});

const EVENT_FRAMES = [
  'data: {"category":"Pipeline","event":"Transaction","hash":"aa","lane_id":1,"dataspace_id":18446744073709551615,"block_height":9007199254740993,"status":"Rejected","rejection_code":"validation","rejection_reason":"The transaction failed validation."}\n\n',
  'data: {"category":"Pipeline","event":"Block","status":"Rejected","rejection_code":"EmptyBlock"}\n\n',
  'data: {"category":"Data","event":"Hologram","summary":"a kind this SDK does not know"}\n\n',
  'data: {"category":"Interstellar","event":"Ping"}\n\n',
];

test("event payloads decode u64 values exactly and pass unknown kinds through on both clients", async () => {
  const clients = [
    (fetchImpl) => new ToriiClient("https://node.example", { fetchImpl }),
    (fetchImpl) => new ToriiBrowserClient("https://node.example", { fetchImpl }),
  ];
  for (const makeClient of clients) {
    const client = makeClient(async () => sseResponse([...EVENT_FRAMES, "data: [1, 2]\n\n"]));
    const seen = [];
    await assert.rejects(
      (async () => {
        for await (const frame of client.streamEvents()) {
          assert.equal(frame.event, null);
          seen.push(frame.data);
        }
      })(),
      (error) => {
        assert(error instanceof ToriiError, client.constructor.name);
        assert.equal(error.code, "invalid_response");
        assert.match(error.message, /not a JSON object/u);
        return true;
      },
    );
    assert.equal(seen.length, 4, client.constructor.name);
    assert.equal(seen[0].dataspace_id, 18_446_744_073_709_551_615n);
    assert.equal(seen[0].block_height, 9_007_199_254_740_993n);
    assert.equal(seen[0].lane_id, 1);
    assert.equal(seen[0].rejection_code, "validation");
    assert.deepEqual(seen[1], { category: "Pipeline", event: "Block", status: "Rejected", rejection_code: "EmptyBlock" });
    assert.deepEqual(seen[2], { category: "Data", event: "Hologram", summary: "a kind this SDK does not know" });
    assert.deepEqual(seen[3], { category: "Interstellar", event: "Ping" });
  }
});

test("ToriiClient.streamEvents yields the terminal stream_error frame unchanged", async () => {
  const client = new ToriiClient("https://node.example", {
    fetchImpl: async () => sseResponse([
      EVENT_FRAMES[1],
      'event: stream_error\ndata: {"code":"stream_lagged","message":"lost events","dropped_messages":4,"replay_available":false}\n\n',
    ]),
  });
  const events = client.streamEvents();
  assert.equal((await events.next()).value.data.status, "Rejected");
  const gap = (await events.next()).value;
  assert.equal(gap.event, "stream_error");
  assert.deepEqual(gap.data, { code: "stream_lagged", message: "lost events", dropped_messages: 4, replay_available: false });
  await events.return();
});

for (const Client of [ToriiClient, ToriiBrowserClient]) {
  test(`${Client.name} binds raw pipeline status to the requested hash and scope`, async () => {
    for (const scope of ["local", "global"]) {
      const expected = {
        hash: TRANSACTION_HASH,
        scope,
        resolved_from: "state",
        status: { kind: "Applied", block_height: 5 },
      };
      let reply = expected;
      const client = new Client("https://node.example", {
        fetchImpl: async () => jsonResponse(reply),
      });
      const read = () => client.getTransactionStatus(TRANSACTION_HASH, { scope });
      assert.deepEqual(await read(), expected);
      reply = { ...expected, scope: scope === "local" ? "global" : "local" };
      await assert.rejects(read(), /scope/u);
      reply = { ...expected, hash: "cd".repeat(32) };
      await assert.rejects(read(), /hash/u);
    }
  });

  test(`${Client.name} rejects ambiguous successful status replies`, async () => {
    const text = `{"hash":"${"cd".repeat(32)}","hash":"${TRANSACTION_HASH}",`
      + '"scope":"global","status":{"kind":"Queued"},"resolved_from":"queue"}';
    const client = new Client("https://node.example", {
      fetchImpl: async () => new Response(text, { headers: { "content-type": "application/json" } }),
    });
    await assert.rejects(client.getTransactionStatus(TRANSACTION_HASH), /duplicate/u);
  });

  test(`${Client.name} requires a bounded, exact pipeline status absence envelope`, async () => {
    const code = "pipeline_transaction_status_not_found";
    const identity = { hash: TRANSACTION_HASH, scope: "local" };
    const envelope = (lookup) => ({
      code, message: "No status", details: { [code]: lookup },
    });
    const exact = JSON.stringify(envelope(identity));
    let reply;
    const client = new Client("https://node.example", { fetchImpl: async () => reply });
    const read = (body, type = "application/json") => {
      reply = new Response(body, { status: 404, headers: { "content-type": type } });
      return client.getTransactionStatus(TRANSACTION_HASH, { scope: "local" });
    };
    assert.equal(await read(exact.padEnd(4096), "application/json; charset=utf-8"), null);
    for (const invalid of [
      "", "{}", JSON.stringify({ ...envelope(identity), code: "route_unavailable" }),
      JSON.stringify(envelope({ ...identity, hash: "cd".repeat(32) })),
      JSON.stringify(envelope({ ...identity, scope: "global" })),
      JSON.stringify(envelope({ ...identity, alias: "retired" })),
      JSON.stringify({ ...envelope(identity), details: { [code]: identity, extra: "bad" } }),
      exact.replace('"scope":', '"scope":"global","scope":'),
      exact.padEnd(4097),
    ]) {
      await assert.rejects(read(invalid));
    }
    await assert.rejects(read(exact, "text/plain"));
  });

  test(`${Client.name} continues after non-state failure hints`, async () => {
    const client = new Client("https://node.example", {
      fetchImpl: async () => jsonResponse(observations.shift()),
    });
    const status = (kind, source) => ({
      hash: TRANSACTION_HASH,
      scope: "global",
      resolved_from: source,
      status: kind === "Applied" ? { kind, block_height: 7 } : { kind },
    });
    const applied = status("Applied", "state");
    const observations = [status("Rejected", "cache"), status("Expired", "queue"), applied];
    assert.deepEqual(
      await client.waitForTransactionStatus(TRANSACTION_HASH, { intervalMs: 0, maxAttempts: 3 }),
      applied,
    );
    assert.equal(observations.length, 0);
  });
}

for (const [kind, makeResponse, error] of [
  ["JSON", () => jsonResponse({}), /text\/event-stream/u],
  ["missing body", () => new Response(null, { headers: { "content-type": "text/event-stream" } }), /body/u],
  ["closed stream", () => new Response(new ReadableStream({
    start(controller) { controller.close(); },
  }), { headers: { "content-type": "text/event-stream" } }), /closed/u],
  ["failed stream", () => new Response(new ReadableStream({
    start(controller) { controller.error(new Error("failed on open")); },
  }), { headers: { "content-type": "text/event-stream" } }), /failed on open/u],
  ["locked body", () => {
    const response = sseResponse([]);
    response.body.getReader();
    return response;
  }, /locked/u],
  ["redirect", () => ({
    status: 200, redirected: true, headers: new Headers({ "content-type": "text/event-stream" }),
    body: sseResponse([]).body,
  }), /redirect/u],
  ["wrong filter", (url) => ({
    status: 200, url: new URL(url).origin + "/v1/events/sse",
    headers: new Headers({ "content-type": "text/event-stream" }), body: sseResponse([]).body,
  }), /URL/u],
]) {
  test("rejection capture blocks submission on a successful response with " + kind, async () => {
    let submitted = false;
    const client = new ToriiClient("https://node.example", {
      [TORII_TEST_NATIVE_BINDING]: transactionNative(),
      fetchImpl: async (url) => makeResponse(url),
    });
    client.submitTransaction = async () => { submitted = true; };
    client.waitForTransactionStatus = async () => ({});
    await assert.rejects(
      client.submitTransactionAndWait(SIGNED_TRANSACTION, { captureRejection: true }), error,
    );
    assert.equal(submitted, false);
  });
}

test("cancelling a pending rejection subscription stops the read before submission", async () => {
  const controller = new AbortController();
  controller.signal.addEventListener("abort", (event) => event.stopImmediatePropagation());
  const started = Promise.withResolvers();
  const response = Promise.withResolvers();
  const requests = [];
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    fetchImpl: (url, init) => {
      requests.push([init.method, new URL(url).pathname]);
      started.resolve(init.signal);
      return response.promise;
    },
  });
  const pending = client.submitTransactionAndWait(SIGNED_TRANSACTION, {
    signal: controller.signal, captureRejection: true,
  });
  const signal = await started.promise;
  const reason = new Error("cancel before POST");
  controller.abort(reason);
  const cancelled = signal.aborted;
  response.resolve(jsonResponse({}, 403));
  await assert.rejects(pending, (error) => error === reason);
  assert.equal(cancelled, true);
  assert.deepEqual(requests, [["GET", "/v1/events/sse"]]);
});

test("rejection capture opens a direct reader before posting and releases it afterward", async () => {
  let cancelled = 0;
  const response = sseResponse([], { onCancel: () => { cancelled += 1; } });
  const client = new ToriiClient("https://node.example/prefix/", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    fetchImpl: async (url, init) => {
      assert.equal(init.redirect, "error");
      assert.equal(new URL(url).pathname, "/prefix/v1/events/sse");
      return { status: 200, url: String(url), body: response.body,
        headers: new Headers({ "content-type": "Text/Event-Stream; charset=utf-8" }) };
    },
  });
  client.submitTransaction = async () => { assert.equal(response.body.locked, true); };
  client.waitForTransactionStatus = async () => appliedStatus;
  await client.submitTransactionAndWait(SIGNED_TRANSACTION, { captureRejection: true });
  assert.equal(cancelled, 1);
  assert.equal(response.body.locked, false);
});

test("Node SSE closes a custom iterator only once even if its return never settles", async () => {
  const controller = new AbortController();
  let returns = 0;
  const client = new ToriiClient("https://node.example", {
    fetchImpl: async () => ({
      status: 200,
      body: {
        [Symbol.asyncIterator]() {
          return {
            next: () => Promise.resolve({ done: false, value: new TextEncoder().encode("data: {}\r\r") }),
            return: () => { returns += 1; return new Promise(() => {}); },
          };
        },
      },
    }),
  });
  const stream = client.streamEvents({ signal: controller.signal });
  await stream.next();
  controller.abort(new Error("close iterator"));
  await assert.rejects(stream.next(), /close iterator/u);
  assert.equal(returns, 1);
});

test("rejection capture only annotates a matching state rejection from the wait", async () => {
  const other = "cd".repeat(32);
  const rejected = { ...appliedStatus, status: { kind: "Rejected", block_height: 7 } };
  const stream = (_path, { onOpen }) => {
    onOpen();
    return [{ event: null, data: {
      category: "Pipeline", event: "Transaction", hash: TRANSACTION_HASH,
      status: "Rejected", rejection_code: "validation", rejection_reason: "Rejected at execution",
      block_height: 7,
    } }];
  };
  for (const [phase, hash, record] of [
    ["submit", TRANSACTION_HASH, rejected],
    ["wait", other, { ...rejected, hash: other }],
    ["wait", other, rejected],
    ["wait", TRANSACTION_HASH, { ...rejected, hash: other }],
    ["wait", TRANSACTION_HASH, { ...rejected, scope: "local" }],
    ["wait", TRANSACTION_HASH, { ...rejected, resolved_from: "cache" }],
    ["wait", TRANSACTION_HASH, appliedStatus],
    ["abort", TRANSACTION_HASH, rejected],
    ["frozen", TRANSACTION_HASH, rejected],
    ["reused", TRANSACTION_HASH, rejected],
    ["matching", TRANSACTION_HASH, rejected],
  ]) {
    const failure = new TransactionStatusError(hash, "Rejected", record);
    if (phase === "frozen") Object.freeze(failure);
    const original = failure.message;
    let lookups = 0;
    const client = new ToriiClient("https://node.example", {
      [TORII_TEST_NATIVE_BINDING]: transactionNative(),
      fetchImpl: async () => {
        lookups++;
        if (phase === "reused") failure.payload = { ...record, hash: other };
        return jsonResponse({}, 404);
      },
    });
    client._streamSse = stream;
    const controller = new AbortController();
    client.submitTransaction = async () => { if (phase === "submit") throw failure; };
    client.waitForTransactionStatus = async () => {
      if (phase === "abort") controller.abort(failure);
      throw failure;
    };
    await assert.rejects(client.submitTransactionAndWait(SIGNED_TRANSACTION, {
      captureRejection: true, signal: controller.signal,
    }), (error) => error === failure);
    if (phase === "matching") {
      assert.equal(failure.rejectionCode, "validation");
      assert.equal(failure.rejectionReason, "Rejected at execution");
      assert.equal(lookups, 1);
    } else {
      assert.equal(failure.message, original);
      assert.equal(failure.rejectionReason, undefined);
      assert.equal(failure.rejectionCode, undefined);
      assert.equal(lookups, phase === "reused" ? 1 : 0);
    }
  }
});

test("rejection capture submits the signed bytes used to start the observer", async () => {
  const payload = Uint8Array.of(0, ...SIGNED_TRANSACTION, 0).subarray(1, 4);
  let posted;
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: transactionNative(),
    fetchImpl: async (url, init) => {
      if (String(url).endsWith("/capabilities")) return jsonResponse(capabilities());
      if (init.method === "POST") {
        posted = Array.from(init.body);
        return minimalSubmissionResponse();
      }
      return jsonResponse({
        hash: TRANSACTION_HASH, scope: "global", resolved_from: "state",
        status: { kind: "Applied", block_height: 5 },
      });
    },
  });
  client._streamSse = (_route, { onOpen }) => {
    onOpen();
    return [];
  };
  const pending = client.submitTransactionAndWait(payload, { captureRejection: true });
  payload[1] ^= 1;
  await pending;
  assert.deepEqual(posted, Array.from(SIGNED_TRANSACTION));
});

const statusBaseUrl = "https://node.example";
const unexpectedFetch = async () => assert.fail("unexpected network request");
const nexusStatusClient = (fetchImpl = unexpectedFetch) => new NexusAppClient({
  toriiBaseUrl: statusBaseUrl, chainDiscriminant: 369, fetchImpl,
}).toriiClient;

test("executed block readers preserve the exact Norito bytes decoded by Fetch", async () => {
  const wire = Buffer.from([1, 0, 255, 128]);
  const headers = {
    "content-type": "application/x-norito",
    "content-encoding": "gzip",
    "content-length": String(gzipSync(wire).length),
  };
  for (const Client of [ToriiClient, ToriiBrowserClient]) {
    const client = new Client(statusBaseUrl, {
      fetchImpl: async () => new Response(wire, { headers }),
    });
    assert.deepEqual(Buffer.from(await client.getLedgerExecutedBlockWire(7)), wire);
    const truncated = new Client(statusBaseUrl, {
      fetchImpl: async () => new Response(wire, { headers: { ...headers, "content-encoding": "identity" } }),
    });
    await assert.rejects(truncated.getLedgerExecutedBlockWire(7), /Content-Length/u);
  }
});

test("browser transaction submission observes cancellation even when a sibling listener stops propagation", async () => {
  const fixture = JSON.parse(readFileSync(
    new URL("../../../fixtures/sdk/nexus_connect_transfer_ml_dsa_v1.json", import.meta.url),
  ));
  const signed = Buffer.from(fixture.expected.signed_transaction_versioned_hex, "hex");
  const hash = fixture.expected.signed_transaction_hash_hex;
  const controller = new AbortController();
  const reason = new Error("wallet closed during submission");
  controller.signal.addEventListener("abort", (event) => event.stopImmediatePropagation());
  let posts = 0;
  const client = new ToriiBrowserClient(statusBaseUrl, {
    networkPrefix: fixture.transfer_input.account_chain_discriminant,
    timeoutMs: 5_000,
    fetchImpl: async () => {
      posts += 1;
      controller.abort(reason);
      return new Response(null, { status: 202, headers: {
        "x-iroha-entrypoint-hash": hash,
        "x-iroha-signed-transaction-hash": hash,
      } });
    },
  });
  const submit = () => client.submitTransaction(signed, { signal: controller.signal });
  await assert.rejects(submit(), (error) => error === reason);
  await assert.rejects(submit(), (error) => error === reason);
  assert.equal(posts, 1);
});

for (const [name, makeClient, timeoutName] of [
  ["ToriiClient", (fetchImpl = unexpectedFetch) => new ToriiClient(statusBaseUrl, { fetchImpl }), "TransactionTimeoutError"],
  ["ToriiBrowserClient", (fetchImpl = unexpectedFetch) => new ToriiBrowserClient(statusBaseUrl, { fetchImpl }), "ToriiBrowserTransactionTimeoutError"],
  ["NexusAppClient", nexusStatusClient, "BrowserTransactionStatusTimeoutError"],
]) {
  test(`${name} refuses an Applied response carrying a rejection header`, async () => {
    let reads = 0;
    const client = makeClient(async () => {
      reads++;
      return Response.json({
        hash: TRANSACTION_HASH, scope: "global", resolved_from: "state",
        status: { kind: "Applied", block_height: 7 },
      }, { headers: { "x-iroha-reject-code": "queue_full" } });
    });
    await assert.rejects(client.waitForTransactionStatus(TRANSACTION_HASH, {
      maxAttempts: 1,
    }), /rejection code/u);
    assert.equal(reads, 1);
  });

  test(`${name} rejects a conflicting rejection header on a scoped status miss`, async () => {
    const code = "pipeline_transaction_status_not_found";
    const miss = { code, message: "missing", details: { [code]: { hash: TRANSACTION_HASH, scope: "global" } } };
    let reject = code;
    const client = makeClient(async () => Response.json(miss, {
      status: 404, headers: { "x-iroha-reject-code": reject },
    }));
    assert.equal(await client.getTransactionStatus(TRANSACTION_HASH), null);
    for (reject of ["route_unavailable", ""]) {
      await assert.rejects(client.getTransactionStatus(TRANSACTION_HASH), /reject/i);
    }
  });

  for (const status of [200, 404]) {
    test(`${name} rejects a UTF-8 BOM before the HTTP ${status} transaction status envelope`, async () => {
      const code = "pipeline_transaction_status_not_found";
      const payload = status === 200 ? appliedStatus : {
        code, message: "not found", details: { [code]: { hash: TRANSACTION_HASH, scope: "global" } },
      };
      const client = makeClient(async () => new Response(`\uFEFF${JSON.stringify(payload)}`, {
        status, headers: { "content-type": "application/json" },
      }));
      const observations = [];
      await assert.rejects(client.waitForTransactionStatus(TRANSACTION_HASH, {
        maxAttempts: 1, onStatus: (kind) => observations.push(kind),
      }), /invalid JSON/u);
      assert.deepEqual(observations, []);
    });
  }

  test(`${name} bounds compressed and decoded status responses independently`, async () => {
    const code = "pipeline_transaction_status_not_found";
    const miss = JSON.stringify({
      code, message: "not found", details: { [code]: { hash: TRANSACTION_HASH, scope: "global" } },
    });
    // Fetch exposes the decoded stream and retains the encoded Content-Length.
    const read = (body, encoding, length = gzipSync(body).length) => {
      const client = makeClient(async () => new Response(body, { status: 404, headers: {
        "content-type": "application/json",
        ...(encoding === undefined ? {} : { "content-encoding": encoding }),
        "content-length": String(length),
      } }));
      return client.getTransactionStatus(TRANSACTION_HASH);
    };
    assert.equal(await read(miss.padEnd(4096), "GZip"), null);
    await assert.rejects(read(miss.padEnd(4097), "gzip"), /4096/u);
    await assert.rejects(read(miss, "gzip", 4097), /4096/u);
    await assert.rejects(read(miss, "gzip", 0), /Content-Length/u);
    await assert.rejects(read("", "gzip"), /Content-Length/u);
    await assert.rejects(read(miss, "gzip", "01"), /Content-Length/u);
    for (const encoding of [undefined, "identity", "unknown", "gzip, unknown"]) {
      await assert.rejects(read(miss, encoding, miss.length + 1), /Content-Length/u);
    }
  });

  test(`${name} requires a height for state Applied and keeps heightless hints pending`, async () => {
    const status = (source, height) => ({
      hash: TRANSACTION_HASH, scope: "global", resolved_from: source,
      status: { kind: "Applied", ...(height === undefined ? {} : { block_height: height }) },
    });
    const applied = status("state", 8);
    const reads = [
      status("state"), status("cache", 0), status("cache"), status("queue"), applied,
    ];
    const client = makeClient(async () => jsonResponse(reads.shift()));
    await assert.rejects(client.getTransactionStatus(TRANSACTION_HASH), /height/u);
    await assert.rejects(client.getTransactionStatus(TRANSACTION_HASH), /height/u);
    const result = await client.waitForTransactionStatus(TRANSACTION_HASH, {
      intervalMs: 0, maxAttempts: 3,
    });
    assert.deepEqual(result, applied);
    assert.equal(reads.length, 0);
  });

  test(`${name} does not settle from a cache hint when no height is available`, async () => {
    const client = makeClient();
    client.getTransactionStatus = async () => ({
      hash: TRANSACTION_HASH, scope: "global", resolved_from: "cache",
      status: { kind: "Applied" },
    });
    await assert.rejects(
      client.waitForTransactionStatus(TRANSACTION_HASH, { maxAttempts: 1 }),
      { name: timeoutName, attempts: 1 },
    );
  });

  test(`${name} counts elapsed time independently of wall-clock adjustments`, async (t) => {
    const client = makeClient();
    let wall = 10_000;
    let elapsed = 0;
    t.mock.method(Date, "now", () => wall);
    t.mock.method(performance, "now", () => elapsed);
    const applied = {
      hash: TRANSACTION_HASH, scope: "global", resolved_from: "state",
      status: { kind: "Applied", block_height: 7 },
    };
    client.getTransactionStatus = async () => {
      wall -= 5_000;
      elapsed += 100;
      return applied;
    };
    await assert.rejects(
      client.waitForTransactionStatus(TRANSACTION_HASH, { timeoutMs: 100 }),
      { name: timeoutName },
    );
    client.getTransactionStatus = async () => {
      wall += 5_000;
      elapsed += 10;
      return applied;
    };
    assert.deepEqual(await client.waitForTransactionStatus(TRANSACTION_HASH, { timeoutMs: 100 }), applied);
  });

  test(`${name} lets cancellation run between immediate zero-interval reads`, async () => {
    const controller = new AbortController();
    const reason = new Error("stop polling before the next read");
    const client = makeClient();
    let calls = 0;
    let timer;
    client.getTransactionStatus = async () => {
      calls += 1;
      if (calls === 1) timer = setTimeout(() => controller.abort(reason), 0);
      return null;
    };
    try {
      await assert.rejects(
        client.waitForTransactionStatus(TRANSACTION_HASH, {
          intervalMs: 0, maxAttempts: 3, signal: controller.signal,
        }),
        (error) => error === reason,
      );
      assert.equal(calls, 1);
    } finally {
      clearTimeout(timer);
    }
  });

  test(`${name} snapshots a synchronous refusal before the reader recycles its record`, async () => {
    const client = makeClient();
    const reply = structuredClone(appliedStatus);
    reply.status.kind = "Rejected";
    client.getTransactionStatus = () => {
      queueMicrotask(() => { reply.status.kind = "Applied"; });
      return reply;
    };
    await assert.rejects(client.waitForTransactionStatus(TRANSACTION_HASH, { maxAttempts: 1 }),
      (error) => error.status === "Rejected" && error.payload.status.kind === "Rejected");
    assert.equal(reply.status.kind, "Applied");
  });

  test(`${name} rechecks cancellation between reader lookup and dispatch`, async () => {
    const client = makeClient();
    const controller = new AbortController();
    let reads = 0;
    Object.defineProperty(client, "getTransactionStatus", {
      get() {
        controller.abort(null);
        return () => { reads++; return appliedStatus; };
      },
    });
    await assert.rejects(client.waitForTransactionStatus(TRANSACTION_HASH, {
      signal: controller.signal, maxAttempts: 1,
    }), (error) => error === null);
    assert.equal(reads, 0);
  });

  test(`${name} retains the classified status when a delegated reader reuses its record`, async () => {
    for (const [kind, source] of [["Applied", "state"], ["Rejected", "state"], ["Applied", "cache"]]) {
      const client = makeClient();
      const shared = {
        hash: TRANSACTION_HASH, scope: "global", resolved_from: source,
        status: { kind, block_height: 7 },
      };
      const original = structuredClone(shared);
      client.getTransactionStatus = async () => shared;
      const reuse = () => {
        shared.status.kind = kind === "Applied" ? "Rejected" : "Applied";
        shared.status.block_height = 9;
        shared.hash = "cd".repeat(32);
      };
      const options = {
        maxAttempts: 1,
        async onStatus() {
          await Promise.resolve();
          reuse();
        },
      };
      const outcome = await client.waitForTransactionStatus(TRANSACTION_HASH, options)
        .then((result) => ({ result }), (error) => ({ error }));
      if (source === "cache") assert.equal(outcome.error?.name, timeoutName);
      else if (kind === "Rejected") assert.equal(outcome.error?.status, kind);
      else assert.ok(outcome.result);
      assert.deepEqual(outcome.result ?? outcome.error.payload, original);
      assert.equal(shared.status.block_height, 9);
    }
  });

  test(`${name} excludes late reads from the last validated timeout observation`, async (t) => {
    let now = 0;
    t.mock.method(performance, "now", () => now);
    const client = makeClient();
    const pending = {
      hash: TRANSACTION_HASH, scope: "global", resolved_from: "queue", status: { kind: "Queued" },
    };
    let reads = 0;
    client.getTransactionStatus = async () => {
      if (++reads === 1) return pending;
      now = 100;
      return { ...pending, resolved_from: "state", status: { kind: "Applied", block_height: 7 } };
    };
    await assert.rejects(client.waitForTransactionStatus(TRANSACTION_HASH, {
      intervalMs: 0, timeoutMs: 100, maxAttempts: 2,
    }), { name: timeoutName, attempts: 2, payload: pending });
  });

  test(`${name} validates supplied heights on non-Applied delegated reads`, async () => {
    const client = makeClient();
    for (const kind of ["Rejected", "Expired", "Queued"]) {
      client.getTransactionStatus = async () => ({
        hash: TRANSACTION_HASH, scope: "global", resolved_from: "state",
        status: { kind, block_height: 0 },
      });
      await assert.rejects(client.waitForTransactionStatus(TRANSACTION_HASH, {
        maxAttempts: 1,
      }), /height/u);
    }
  });

  test(`${name} keeps observer edits out of the transaction result`, async () => {
    const applied = {
      hash: TRANSACTION_HASH, scope: "global", resolved_from: "state",
      status: { kind: "Applied", block_height: 7 },
    };
    const client = makeClient(async () => jsonResponse(applied));
    const result = await client.waitForTransactionStatus(TRANSACTION_HASH, {
      onStatus(kind, observation) {
        assert.equal(kind, "Applied");
        observation.status.kind = "Rejected";
        observation.hash = "changed";
      },
    });
    assert.deepEqual(result, applied);
  });

  for (const stage of ["read", "observer"]) {
    test(`${name} preserves the deadline when a late ${stage} throws`, async (t) => {
      let now = 0;
      t.mock.method(performance, "now", () => now);
      let readSignal;
      const client = makeClient();
      const failLate = () => {
        now += 100;
        throw new Error("late error");
      };
      client.getTransactionStatus = async (_hash, { signal }) => {
        readSignal = signal;
        if (stage === "read") failLate();
        return null;
      };
      await assert.rejects(
        client.waitForTransactionStatus(TRANSACTION_HASH, {
          timeoutMs: 100, ...(stage === "observer" ? { onStatus: failLate } : {}),
        }),
        { name: timeoutName, attempts: 1 },
      );
      assert.equal(readSignal.aborted, true);
    });
  }

  test(`${name} rejects a late Applied result and starts no post-deadline reads`, async (t) => {
    let now = 0;
    t.mock.method(performance, "now", () => now);
    const client = makeClient();
    let calls = 0;
    client.getTransactionStatus = async () => {
      calls += 1;
      now += 100;
      return {
        hash: TRANSACTION_HASH, scope: "global", resolved_from: "state",
        status: { kind: "Applied", block_height: 7 },
      };
    };
    await assert.rejects(
      client.waitForTransactionStatus(TRANSACTION_HASH, { timeoutMs: 100, maxAttempts: 2 }),
      { name: timeoutName },
    );
    assert.equal(calls, 1);
  });

  for (const method of ["getTransactionStatus", "waitForTransactionStatus"]) {
    test(`${name} ${method} honors abort when a sibling listener stops propagation`, async () => {
      const controller = new AbortController();
      const reason = new Error("stop before status response");
      controller.signal.addEventListener("abort", (event) => event.stopImmediatePropagation());
      const fetchImpl = async () => {
        controller.abort(reason);
        return jsonResponse({
          hash: TRANSACTION_HASH, scope: "global", resolved_from: "state",
          status: { kind: "Applied", block_height: 7 },
        });
      };
      const client = name === "ToriiBrowserClient"
        ? new ToriiBrowserClient(statusBaseUrl, { timeoutMs: 5_000, fetchImpl })
        : makeClient(fetchImpl);
      await assert.rejects(
        client[method](TRANSACTION_HASH, { signal: controller.signal }),
        (error) => error === reason,
      );
    });
  }

  test(`${name} stops a stalled status read when Fetch consumes its own abort event`, async () => {
    const controller = new AbortController();
    const reason = new Error("stop stalled Fetch");
    const started = Promise.withResolvers();
    const reply = Promise.withResolvers();
    const client = makeClient((_url, { signal }) => {
      signal.addEventListener("abort", (event) => event.stopImmediatePropagation());
      started.resolve();
      return reply.promise;
    });
    const outcome = client.getTransactionStatus(TRANSACTION_HASH, { signal: controller.signal })
      .catch((error) => error);
    await started.promise;
    controller.abort(reason);
    const beforeReply = await Promise.race([outcome, new Promise((resolve) => setImmediate(resolve))]);
    reply.resolve(jsonResponse({
      hash: TRANSACTION_HASH, scope: "global", resolved_from: "state",
      status: { kind: "Applied", block_height: 7 },
    }));
    await outcome;
    assert.equal(beforeReply, reason);
  });

  test(`${name} propagates caller cancellation through a stalled status read`, { timeout: 2_000 }, async () => {
    const controller = new AbortController();
    const reason = new Error("cancel status wait");
    const client = makeClient();
    let calls = 0;
    client.getTransactionStatus = async (_hash, { signal }) => {
      calls += 1;
      controller.abort(reason);
      assert.equal(signal.reason, reason);
      return new Promise(() => {});
    };
    const wait = () => client.waitForTransactionStatus(TRANSACTION_HASH, {
      signal: controller.signal, timeoutMs: 1000,
    });
    await assert.rejects(wait(), (error) => error === reason);
    await assert.rejects(wait(), (error) => error === reason);
    assert.equal(calls, 1);
  });

  test(`${name} bounds a stalled read and aborts its signal`, { timeout: 2000 }, async () => {
    const client = makeClient();
    let readSignal;
    client.getTransactionStatus = async (_hash, { signal }) => {
      readSignal = signal;
      return new Promise(() => {});
    };
    await assert.rejects(
      client.waitForTransactionStatus(TRANSACTION_HASH, { timeoutMs: 25 }),
      { name: timeoutName },
    );
    assert.equal(readSignal.aborted, true);
  });
}

test("NexusAppClient splits long polling intervals at the platform timer limit", async (t) => {
  const client = nexusStatusClient();
  const timerLimit = 2_147_483_647;
  let now = 0;
  const delays = [];
  t.mock.method(performance, "now", () => now);
  t.mock.method(globalThis, "setTimeout", (callback, delay) => {
    delays.push(delay);
    now += delay;
    queueMicrotask(callback);
  });
  client.getTransactionStatus = async () => null;
  await assert.rejects(
    client.waitForTransactionStatus(TRANSACTION_HASH, {
      intervalMs: timerLimit + 17, timeoutMs: null, maxAttempts: 2,
    }),
    { name: "BrowserTransactionStatusTimeoutError", attempts: 2 },
  );
  assert.deepEqual(delays, [timerLimit, 17]);
});

test("ToriiBrowserClient distinguishes an attempt limit from a deadline", async () => {
  const client = new ToriiBrowserClient(statusBaseUrl, { fetchImpl: unexpectedFetch });
  client.getTransactionStatus = async () => null;
  await assert.rejects(
    client.waitForTransactionStatus(TRANSACTION_HASH, { maxAttempts: 2, intervalMs: 0 }),
    { name: "ToriiBrowserTransactionTimeoutError", attempts: 2, message: /after 2 attempts/u },
  );
});

test("ToriiClient bounds asynchronous status observers and preserves the last observation", {
  timeout: 2000,
}, async () => {
  const client = new ToriiClient("https://node.example", { fetchImpl: async () => assert.fail() });
  const pending = {
    hash: TRANSACTION_HASH, scope: "global", resolved_from: "queue", status: { kind: "Queued" },
  };
  client.getTransactionStatus = async () => pending;
  await assert.rejects(
    client.waitForTransactionStatus(TRANSACTION_HASH, {
      timeoutMs: 25,
      onStatus: () => new Promise(() => {}),
    }),
    { name: "TransactionTimeoutError", attempts: 1, payload: pending },
  );
});

for (const Client of [ToriiClient, ToriiBrowserClient, NoritoRpcClient]) {
  test(`${Client.name} accepts request deadlines beyond the signed timer range`, async () => {
    const applied = {
      hash: TRANSACTION_HASH, scope: "global", resolved_from: "state",
      status: { kind: "Applied", block_height: 7 },
    };
    const client = new Client(statusBaseUrl, {
      timeoutMs: 2 ** 31,
      async fetchImpl(_url, { signal }) {
        // Overflowing a signed 32-bit platform timer would abort in 1 ms.
        await new Promise((resolve) => setTimeout(resolve, 12));
        signal.throwIfAborted();
        return Client === NoritoRpcClient ? new Response(Uint8Array.of(7)) : jsonResponse(applied);
      },
    });
    if (Client === NoritoRpcClient) {
      assert.deepEqual(await client.call("/read", Uint8Array.of(1)), Uint8Array.of(7));
    } else {
      assert.deepEqual(await client.getTransactionStatus(TRANSACTION_HASH), applied);
    }
  });
}

test("an asynchronous telemetry failure cannot interrupt a retry or escape unhandled", async () => {
  let calls = 0;
  const telemetry = [];
  const client = new ToriiClient("http://node.example", {
    allowInsecure: true,
    authToken: "test-only",
    maxRetries: 1,
    backoffInitialMs: 0,
    async fetchImpl() {
      calls += 1;
      return calls === 1 ? new Response(null, { status: 503 }) : new Response("OK\n");
    },
    async retryTelemetryHook(event) {
      telemetry.push(event.status);
      throw new Error("telemetry unavailable");
    },
    async insecureTransportTelemetryHook(event) {
      telemetry.push(event.method);
      throw new Error("telemetry unavailable");
    },
  });
  assert.equal((await client.getHealth()).status, "OK");
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(calls, 2);
  assert.deepEqual(telemetry, ["GET", 503]);
});
