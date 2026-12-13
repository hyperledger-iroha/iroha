// Exact per-entry batch admission responses, with injected canonical codec/HTTP owners.
import test from "node:test";
import assert from "node:assert/strict";
import { ToriiClient as SourceToriiClient, TransactionBatchAdmissionAmbiguousError } from "../src/toriiClient.js";
import { TORII_TEST_NATIVE_BINDING } from "../src/toriiTestHooks.js";
// Capability authentication is covered by its own suite. This response-parser
// fixture supplies that prior observation while exercising the actual batch POST.
class ToriiClient extends SourceToriiClient {
  async getNodeCapabilities() { return { dataModelVersion: 5 }; }
}
const BASE_URL = "http://127.0.0.1:8080";
function canonicalTransactionCodecNative(overrides = {}) {
  return {
    encodeSignedTransactionVersioned: (payload) => Buffer.from(payload),
    encodeTransactionPayloadBatch: () => Buffer.from([1]),
    ...overrides,
  };
}

const payloads = [Buffer.from([1, 0xab]), Buffer.from([1, 0xcd])];
// Fixed HashOf wire literals keep the checksums independent of the SDK encoder.
const wireOutcomes = [
  { signed_transaction_hash: `hash:${"AB".repeat(32)}#B99E`, status: 202, reject_code: null },
  { signed_transaction_hash: `hash:${"CD".repeat(32)}#2A02`, status: 503, reject_code: "transaction_dispatch_outcome_unknown" },
];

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
    [TORII_TEST_NATIVE_BINDING]: canonicalTransactionCodecNative({
      hashSignedTransaction: (payload) => Buffer.alloc(32, payload[1]),
    }),
  });
  try {
    return await client.submitTransactionBatch(payloads);
  } finally {
    assert.equal(posts, 1);
  }
}

test("submitTransactionBatch binds ordered HashOf outcomes and exposes raw status hashes", async () => {
  assert.deepEqual(await submitPartial(JSON.stringify(wireOutcomes)), {
    acceptedCount: 1,
    outcomes: [
      { signed_transaction_hash: "ab".repeat(32), status: 202, reject_code: null },
      { signed_transaction_hash: "cd".repeat(32), status: 503, reject_code: "transaction_dispatch_outcome_unknown" },
    ],
  });
  const refused = wireOutcomes.map((entry) => ({ ...entry, status: 403, reject_code: null }));
  assert.equal((await submitPartial(JSON.stringify(refused), "0")).acceptedCount, 0);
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

