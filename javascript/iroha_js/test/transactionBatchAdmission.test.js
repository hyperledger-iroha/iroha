// Exact per-entry batch admission responses, with injected canonical codec/HTTP owners.
import { signedTransactionSchemaHashHex } from "./fixtures/signedTransactionSchema.js";
import test from "node:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { gzipSync } from "node:zlib";
import { ToriiClient as SourceToriiClient, TransactionBatchAdmissionAmbiguousError } from "../src/toriiClient.js";
import { TORII_TEST_NATIVE_BINDING } from "../src/toriiTestHooks.js";
import { ToriiHttpError } from "../src/toriiErrors.js";
// Capability authentication is covered by its own suite. This response-parser
// fixture supplies that prior observation while exercising the actual batch POST.
class ToriiClient extends SourceToriiClient {
  async getNodeCapabilities() { return { dataModelVersion: 5, signedTransactionSchemaHashHex }; }
}
const BASE_URL = "http://127.0.0.1:8080";
function canonicalTransactionCodecNative(overrides = {}) {
  return {
    encodeSignedTransactionVersioned: (payload) => Buffer.from(payload),
    encodeTransactionPayloadBatch: () => Buffer.from([1]),
    hashSignedTransaction: (payload) => Buffer.alloc(32, payload[1]),
    ...overrides,
  };
}

const payloads = [Buffer.from([1, 0xab]), Buffer.from([1, 0xcd])];
// Fixed HashOf wire literals keep the checksums independent of the SDK encoder.
const wireOutcomes = [
  { signed_transaction_hash: `hash:${"AB".repeat(32)}#B99E`, status: 202, reject_code: null },
  { signed_transaction_hash: `hash:${"CD".repeat(32)}#2A02`, status: 503, reject_code: "transaction_dispatch_outcome_unknown" },
];
const expectedPartial = {
  acceptedCount: 1,
  outcomes: [
    { signed_transaction_hash: "ab".repeat(32), status: 202, reject_code: null },
    { signed_transaction_hash: "cd".repeat(32), status: 503, reject_code: "transaction_dispatch_outcome_unknown" },
  ],
};

async function submitPartial(body, count = "1", type = "application/json") {
  let posts = 0;
  const client = new ToriiClient(BASE_URL, {
    fetchImpl: async (url, init) => {
      assert.equal(url, `${BASE_URL}/v1/pipeline/transactions/batch`);
      assert.equal(init.method, "POST");
      const headers = new Headers(init.headers);
      assert.equal(headers.get("content-type"), "application/x-norito");
      assert.equal(headers.get("accept"), "application/json");
      posts += 1;
      return new Response(body, {
        status: 207,
        headers: { "content-type": type, "x-iroha-transactions-accepted": count },
      });
    },
    [TORII_TEST_NATIVE_BINDING]: canonicalTransactionCodecNative(),
  });
  try {
    return await client.submitTransactionBatch(payloads);
  } finally {
    assert.equal(posts, 1);
  }
}

test("submitTransactionBatch binds ordered HashOf outcomes and exposes raw status hashes", async () => {
  assert.deepEqual(await submitPartial(JSON.stringify(wireOutcomes)), expectedPartial);
  const refused = wireOutcomes.map((entry) => ({ ...entry, status: 403, reject_code: null }));
  assert.equal((await submitPartial(JSON.stringify(refused), "0")).acceptedCount, 0);
});

test("submitTransactionBatch reads a gzip HTTP 207 through Fetch without replaying the POST", async (t) => {
  const body = JSON.stringify(wireOutcomes);
  const compressed = gzipSync(body);
  assert.notEqual(compressed.length, Buffer.byteLength(body));
  const requests = [];
  const server = createServer((request, response) => {
    request.resume();
    requests.push([request.method, request.url]);
    response.writeHead(207, {
      "content-type": "application/json",
      "content-encoding": "gzip",
      "content-length": compressed.length,
      "x-iroha-transactions-accepted": "1",
    });
    response.end(compressed);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => { server.closeAllConnections(); server.close(); });
  const client = new ToriiClient(`http://127.0.0.1:${server.address().port}`, {
    [TORII_TEST_NATIVE_BINDING]: canonicalTransactionCodecNative(),
  });
  assert.deepEqual(await client.submitTransactionBatch(payloads), expectedPartial);
  assert.deepEqual(requests, [["POST", "/v1/pipeline/transactions/batch"]]);
});

test("submitTransactionBatch rejects substituted, noncanonical or incomplete partial outcomes", async () => {
  const [first, second] = wireOutcomes;
  const body = JSON.stringify(wireOutcomes);
  for (const [description, malformed, count, mediaType] of [
    ["wrong hash", [{ ...first, signed_transaction_hash: second.signed_transaction_hash }, second]],
    ["raw hash", [{ ...first, signed_transaction_hash: "ab".repeat(32) }, second]],
    ["wrong checksum", [{ ...first, signed_transaction_hash: `hash:${"AB".repeat(32)}#B99F` }, second]],
    ["reordered", [second, first]],
    ["missing", [first]],
    ["count", wireOutcomes, "0"],
    ["all accepted", [first, { ...second, status: 202, reject_code: null }], "2"],
    ["invalid status", [first, { ...second, status: 200 }]],
    ["missing reject_code", [first, { ...second, reject_code: undefined }]],
    ["contradictory rejection", [{ ...first, reject_code: "queue_full" }, second]],
    ["extra field", [first, { ...second, extra: null }]],
    ["duplicate field", body.replace('"status":503', '"status":202,"status":503')],
    ["fractional spelling", body.replace('"status":503', '"status":503.0')],
    ["non-JSON type", wireOutcomes, "1", "text/plain"],
  ]) {
    await assert.rejects(
      () => submitPartial(typeof malformed === "string" ? malformed : JSON.stringify(malformed), count, mediaType),
      TransactionBatchAdmissionAmbiguousError,
      description,
    );
  }
});

test("submitTransactionBatch requires the full count on empty HTTP 202 acknowledgements", async () => {
  let count = "2";
  const client = new ToriiClient(BASE_URL, {
    fetchImpl: async () => new Response(null, {
      status: 202,
      headers: { "x-iroha-transactions-accepted": count, "preference-applied": "return=minimal" },
    }),
    [TORII_TEST_NATIVE_BINDING]: canonicalTransactionCodecNative(),
  });
  assert.deepEqual(await client.submitTransactionBatch(payloads), { acceptedCount: 2 });
  count = "0";
  await assert.rejects(() => client.submitTransactionBatch(payloads), TransactionBatchAdmissionAmbiguousError);
});

test("a full accepted count cannot override conflicting batch responses", async () => {
  const accepted = { "x-iroha-transactions-accepted": "2" };
  for (const reply of [
    () => new Response(null, { status: 202, headers: { ...accepted, "x-iroha-reject-code": "queue_full" } }),
    () => Response.json(wireOutcomes, { status: 202, headers: accepted }),
    () => new Response(null, { status: 202, headers: { ...accepted, "content-length": "1" } }),
    () => ({ status: 202, headers: new Headers(accepted), body: null, url: `${BASE_URL}/different` }),
    () => ({ status: 202, headers: new Headers(accepted), body: null, redirected: true }),
  ]) {
    let posts = 0;
    const client = new ToriiClient(BASE_URL, {
      fetchImpl: async () => { posts += 1; return reply(); },
      [TORII_TEST_NATIVE_BINDING]: canonicalTransactionCodecNative(),
    });
    await assert.rejects(() => client.submitTransactionBatch(payloads), TransactionBatchAdmissionAmbiguousError);
    assert.equal(posts, 1);
  }
});

test("ambiguous batch replies retain immutable local hashes in input order", async () => {
  const accepted = { "x-iroha-transactions-accepted": "2" };
  for (const [label, reply] of [
    ["lost", () => { throw new Error("disconnected"); }],
    ["network error", () => Response.error()],
    ["provisional", () => ({ status: 100 })],
    ["invalid final status", () => ({ status: 600 })],
    ["wrong endpoint", () => ({ url: BASE_URL + "/other", status: 202, headers: new Headers(accepted) })],
    ["missing count", () => new Response(null, { status: 202 })],
    ["partial 202", () => new Response(null, { status: 202, headers: { "x-iroha-transactions-accepted": "1" } })],
    ["unexpected body", () => new Response("{}", { status: 202, headers: accepted })],
    ["unreadable routing header", () => ({
      status: 202,
      body: null,
      headers: { get(name) {
        if (name === "x-iroha-route-lane-id") throw new Error("unreadable lane");
        return accepted[name] ?? null;
      } },
    })],
    ["malformed outcomes", () => Response.json([], { status: 207, headers: accepted })],
    ["unexpected success", () => new Response(null, { status: 204 })],
    ["conflicting refusal", () => new Response(null, { status: 503, headers: accepted })],
  ]) {
    const inputs = payloads.map((bytes) => Buffer.from(bytes));
    let posts = 0;
    const client = new ToriiClient(BASE_URL, {
      maxRetries: 5, retryMethods: ["POST"],
      [TORII_TEST_NATIVE_BINDING]: canonicalTransactionCodecNative(),
      fetchImpl: async () => {
        posts += 1;
        inputs[0].fill(0);
        inputs.reverse();
        return reply();
      },
    });
    await assert.rejects(client.submitTransactionBatch(inputs), (error) => {
      assert.ok(error instanceof TransactionBatchAdmissionAmbiguousError, label);
      assert.equal(error.retryable, false);
      assert.equal(error.expectedCount, 2);
      assert.deepEqual(error.transactionHashes, ["ab".repeat(32), "cd".repeat(32)], label);
      assert.ok(Object.isFrozen(error.transactionHashes));
      return true;
    });
    assert.equal(posts, 1, label);
  }
});

test("explicit batch HTTP refusals without an admission claim still surface as HTTP errors", async () => {
  for (const status of [308, 400, 429, 503]) {
    const client = new ToriiClient(BASE_URL, {
      [TORII_TEST_NATIVE_BINDING]: canonicalTransactionCodecNative(),
      fetchImpl: async () => new Response(null, { status }),
    });
    await assert.rejects(client.submitTransactionBatch(payloads),
      (error) => error instanceof ToriiHttpError && error.status === status);
  }
});

test("batch admission rejects missing or unhashable entries before dispatch", async () => {
  let posts = 0;
  const client = new ToriiClient(BASE_URL, {
    [TORII_TEST_NATIVE_BINDING]: canonicalTransactionCodecNative(),
    fetchImpl: async () => {
      posts += 1;
      return new Response(null, { status: 202, headers: { "x-iroha-transactions-accepted": "2" } });
    },
  });
  const sparse = [payloads[0]];
  sparse.length = 2;
  await assert.rejects(client.submitTransactionBatch(sparse), /payload/u);
  await assert.rejects(client.submitTransactionBatch([payloads[0], Buffer.from([1, 2])]), /hash/iu);
  assert.equal(posts, 0);
});

test("cancellation during batch preparation is known to precede dispatch", async () => {
  const controller = new AbortController();
  const reason = new Error("stopped preparing");
  let posts = 0;
  const client = new ToriiClient(BASE_URL, {
    [TORII_TEST_NATIVE_BINDING]: canonicalTransactionCodecNative({
      encodeTransactionPayloadBatch() { controller.abort(reason); return Buffer.from([1]); },
    }),
    fetchImpl: async () => { posts += 1; },
  });
  await assert.rejects(client.submitTransactionBatch(payloads, { signal: controller.signal }),
    (error) => error === reason);
  assert.equal(posts, 0);
});

