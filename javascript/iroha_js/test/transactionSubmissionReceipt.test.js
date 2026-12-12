//! Single-submit admission against a Rust-signed receipt for the shared ML-DSA transfer.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { bls12_381 } from "@noble/curves/bls12-381.js";
import { secp256k1 } from "@noble/curves/secp256k1.js";

import { ToriiClient, ToriiHttpError } from "../src/toriiClient.js";
import { TORII_TEST_NATIVE_BINDING } from "../src/toriiTestHooks.js";

function fixture(name) {
  return JSON.parse(readFileSync(new URL(`../../../fixtures/sdk/${name}.json`, import.meta.url), "utf8"));
}

const transfer = fixture("nexus_connect_transfer_ml_dsa_v1").expected;
const signed = Buffer.from(transfer.signed_transaction_versioned_hex, "hex");
const hash = transfer.signed_transaction_hash_hex;
// Rust TransactionSubmissionReceipt::sign, with an Ed25519 fixture key from
// KeyPair::from_seed(vec![0x5a; 32], ...), height 7 and submitted_at_ms 1234567890.
const vector = fixture("transaction_submission_receipt_v1");
const frame = Buffer.from(vector.receipt_norito_base64, "base64");
const receipt = vector.receipt;
const headers = { "x-iroha-entrypoint-hash": hash, "x-iroha-signed-transaction-hash": hash };
const response = (payload = receipt, extraHeaders = {}) =>
  Response.json(payload, { status: 202, headers: { ...headers, ...extraHeaders } });

function transport(reply, overrides = {}) {
  let posts = 0;
  const client = new ToriiClient("https://node.example", {
    [TORII_TEST_NATIVE_BINDING]: {
      encodeSignedTransactionVersioned: (bytes) => Buffer.from(bytes),
      hashSignedTransaction(bytes) {
        assert.deepEqual(bytes, signed);
        return Buffer.from(hash, "hex");
      },
      decodeTransactionReceiptJson(bytes) {
        assert.deepEqual(bytes, frame);
        return JSON.stringify(receipt);
      },
      ...overrides,
    },
    fetchImpl: async (url, init) => {
      if (String(url).endsWith("/v1/node/capabilities")) {
        return Response.json({
          abi_version: 1,
          data_model_version: 4,
          crypto: {
            sm: { enabled: false, allowed_signing: ["ed25519"], acceleration: { policy: "scalar" } },
            curves: { registry_version: 1, allowed_curve_ids: [1] },
          },
        });
      }
      assert.equal(init.method, "POST", "a failed admission must never start polling");
      assert.equal(init.redirect, "error");
      assert.deepEqual(init.body, signed);
      posts += 1;
      return reply();
    },
  });
  return { client, posts: () => posts };
}

test("Node checks the same signed identity on JSON and Norito receipt paths", async () => {
  assert.equal(vector.signed_transaction_hash_hex, hash);
  for (const reply of [
    response,
    () => new Response(frame, { status: 202, headers: { ...headers, "content-type": "application/x-norito" } }),
  ]) {
    const { client, posts } = transport(reply);
    assert.deepEqual(await client.submitTransaction(signed), receipt);
    assert.equal(posts(), 1);
  }
});

test("header-only admission accepts proxy and minimal responses, preserving zero routing IDs", async () => {
  for (const extra of [{}, { "preference-applied": "return=minimal" }]) {
    const { client } = transport(() => new Response(null, { status: 202, headers: { ...headers, ...extra } }));
    assert.equal(await client.submitTransaction(signed), null);
  }
  const { client } = transport(() => response(receipt, {
    "x-iroha-route-lane-id": "0", "x-iroha-route-dataspace-id": "0",
  }));
  assert.deepEqual(await client.submitTransaction(signed), {
    ...receipt, route: { acceptedBy: "https://node.example", laneId: 0, dataspaceId: 0 },
  });
});

test("only a 202 with two exact matching transaction hash headers acknowledges admission", async () => {
  for (const status of [200, 201, 204]) {
    const { client, posts } = transport(() => new Response(null, { status, headers }));
    await assert.rejects(client.submitTransaction(signed),
      (error) => error instanceof ToriiHttpError && error.status === status);
    assert.equal(posts(), 1);
  }
  for (const key of Object.keys(headers)) {
    for (const value of [undefined, hash.toUpperCase(), "cd".repeat(32), `${hash}, ${hash}`]) {
      const invalid = { ...headers, [key]: value };
      if (value === undefined) delete invalid[key];
      const { client, posts } = transport(() => new Response(null, { status: 202, headers: invalid }));
      await assert.rejects(client.submitTransactionAndWait(signed), new RegExp(key, "u"));
      assert.equal(posts(), 1);
    }
  }
});

test("a contradictory or misrouted 202 cannot start a status wait", async () => {
  for (const [reply, expected] of [
    [() => response(receipt, { "x-iroha-reject-code": "queue_full" }), /rejection code/u],
    [() => ({
      status: 202, url: "https://another.example/v1/pipeline/transactions",
      headers: new Headers(headers), body: null,
    }), /receipt URL/u],
  ]) {
    const { client, posts } = transport(reply);
    await assert.rejects(client.submitTransactionAndWait(signed), expected);
    assert.equal(posts(), 1);
  }
});

test("a 202 with matching headers cannot substitute a different receipt or bare hash", async () => {
  for (const field of ["entrypoint_hash", "signed_transaction_hash"]) {
    for (const value of [null, hash, `hash:${"AB".repeat(32)}#B99E`, receipt.payload[field].slice(0, -1) + "Z"]) {
      const wrong = { ...receipt, payload: { ...receipt.payload, [field]: value } };
      for (const reply of [
        () => response(wrong),
        () => new Response(frame, { status: 202, headers: { ...headers, "content-type": "application/x-norito" } }),
      ]) {
        const { client, posts } = transport(reply, { decodeTransactionReceiptJson: () => JSON.stringify(wrong) });
        await assert.rejects(client.submitTransactionAndWait(signed), new RegExp(field, "u"));
        assert.equal(posts(), 1);
      }
    }
  }
});

test("nonempty acknowledgements require a typed, unambiguous lossless receipt", async () => {
  const json = JSON.stringify(receipt);
  const raw = (text, type = "application/json") => new Response(text, {
    status: 202, headers: { ...headers, "content-type": type },
  });
  for (const reply of [
    () => response(null),
    () => response({ accepted: true }),
    () => response({ ...receipt, extra: 1 }),
    () => response({ ...receipt, signature: "" }),
    () => response({ ...receipt, signature: "00".repeat(64) }),
    () => raw("\uFEFF"),
    () => response({ ...receipt, payload: { ...receipt.payload, signer: "unknown" } }),
    () => response({ ...receipt, payload: { ...receipt.payload, submitted_at_ms: -1 } }),
    () => raw(json.replace('"submitted_at_height":7', '"submitted_at_height":18446744073709551616')),
    () => raw(json.replace('"signature":', '"signature":"00","signature":')),
    () => raw(json, "text/plain"),
    () => raw(frame, "application/x-norito-extra"),
    () => new Response(null, { status: 202, headers: { ...headers, "content-length": "1" } }),
  ]) {
    const { client, posts } = transport(reply);
    await assert.rejects(client.submitTransaction(signed));
    assert.equal(posts(), 1);
  }
  const exact = json.replace('"submitted_at_height":7', '"submitted_at_height":18446744073709551615');
  const { client } = transport(() => raw(exact));
  assert.equal((await client.submitTransaction(signed)).payload.submitted_at_height, (1n << 64n) - 1n);
});

test("receipt signer framing must identify a supported key of the declared shape", async () => {
  const edKey = receipt.payload.signer.slice(6);
  for (const signer of [
    "0001FF", "ed0101FF", `ed810020${edKey}`, `ed01a000${edKey}`,
    `ed0120${"00".repeat(32)}`, `e7012102${"FF".repeat(32)}`,
    `ea0130${"00".repeat(48)}`, `862643000004${"00".repeat(63)}`,
  ]) {
    const { client, posts } = transport(() => response({
      ...receipt, payload: { ...receipt.payload, signer },
    }));
    await assert.rejects(client.submitTransaction(signed), /signer/u);
    assert.equal(posts(), 1);
  }
});

test("receipt shape checks accept compressed curve keys and SM2 distinguished IDs", async () => {
  const sm2 = JSON.parse(readFileSync(new URL("../../../fixtures/sm/sm2_fixture.json", import.meta.url), "utf8"));
  for (const signer of [
    "e70121" + secp256k1.Point.BASE.toHex(true).toUpperCase(),
    "ea0130" + bls12_381.G1.Point.BASE.toHex(true).toUpperCase(),
    "eb0160" + bls12_381.G2.Point.BASE.toHex(true).toUpperCase(),
    sm2.public_key_multihash,
  ]) {
    const { client } = transport(() => response({ ...receipt, payload: { ...receipt.payload, signer } }));
    assert.equal((await client.submitTransaction(signed)).payload.signer, signer);
  }
});

test("missing or invalid local identity prevents dispatch", async () => {
  for (const hashSignedTransaction of [undefined, () => Buffer.alloc(32)]) {
    const { client, posts } = transport(response, { hashSignedTransaction });
    await assert.rejects(client.submitTransaction(signed), /hash/iu);
    assert.equal(posts(), 0);
  }
});
