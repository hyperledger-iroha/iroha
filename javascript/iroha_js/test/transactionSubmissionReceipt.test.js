//! Single-submit admission against a signed transaction and matching receipt.
import { signedTransactionSchemaHashHex } from "./fixtures/signedTransactionSchema.js";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { bls12_381 } from "@noble/curves/bls12-381.js";
import { secp256k1 } from "@noble/curves/secp256k1.js";

import { ToriiClient, ToriiHttpError } from "../src/toriiClient.js";
import { TORII_TEST_NATIVE_BINDING } from "../src/toriiTestHooks.js";
import { parseSubmissionReceiptJson, validateSubmissionReceipt } from "../src/transactionSubmissionReceipt.js";

// The V1 log transaction and receipt use distinct Ed25519 test seeds (32 bytes of 0x41 and 0x42).
const vector = JSON.parse(readFileSync(
  new URL("../../../fixtures/sdk/transaction_submission_receipt_v1.json", import.meta.url), "utf8",
));
const signed = Buffer.from(vector.signed_transaction_versioned_hex, "hex");
const hash = vector.signed_transaction_hash_hex;
const frame = Buffer.from(vector.receipt_norito_base64, "base64");
const receipt = vector.receipt;
const headers = { "x-iroha-entrypoint-hash": hash, "x-iroha-signed-transaction-hash": hash };
const response = (payload = receipt, extraHeaders = {}) =>
  Response.json(payload, { status: 202, headers: { ...headers, ...extraHeaders } });

function transport(reply, overrides = {}, timeoutMs) {
  let posts = 0;
  const client = new ToriiClient("https://node.example", {
    ...(timeoutMs === undefined ? {} : { timeoutMs }),
    [TORII_TEST_NATIVE_BINDING]: {
      accountPublicKeyAdmit(curve, bytes) {
        const group = new Map([[3, bls12_381.G1], [5, bls12_381.G2]]).get(curve);
        if (!group || group.Point.fromBytes(bytes).is0()) throw new Error("invalid BLS key");
      },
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
          data_model_version: 5,
          signed_transaction_schema_hash_hex: signedTransactionSchemaHashHex,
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

test("Node times out a stalled submission without replay", { timeout: 5_000 }, async () => {
  const { client, posts } = transport(() => new Promise(() => {}), {}, 25);
  await assert.rejects(client.submitTransaction(signed), /request timed out after 25 ms/u);
  assert.equal(posts(), 1);
});

test("Node stops waiting for an aborted submission and disposes of a late receipt", async () => {
  const controller = new AbortController();
  const reason = new Error("stop waiting for admission");
  const started = Promise.withResolvers();
  const late = Promise.withResolvers();
  let cancellations = 0;
  const { client, posts } = transport(() => {
    started.resolve();
    return late.promise;
  });
  let settled = false;
  const result = client.submitTransaction(signed, { signal: controller.signal });
  const rejected = assert.rejects(result, (error) => error === reason);
  result.then(() => { settled = true; }, () => { settled = true; });
  await started.promise;
  controller.abort(reason);
  await new Promise((resolve) => setImmediate(resolve));
  const settledBeforeReply = settled;
  late.resolve(new Response(new ReadableStream({
    cancel() { cancellations += 1; },
  }), { status: 202, headers }));
  await rejected;
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(settledBeforeReply, true);
  assert.equal(cancellations, 1);
  assert.equal(posts(), 1);
});

test("Node never treats a malformed or misrouted conflict as duplicate admission", async () => {
  const duplicate = '{"code":"already_committed","message":"duplicate"}';
  for (const [body, url] of [
    ['{"code":"queue_full","code":"already_committed","message":"duplicate"}'],
    ['{"code":"already_committed"}'],
    ['{"code":"already_enqueued","message":"m","details":{"reject_code":null}}'],
    [duplicate, "https://another.example/v1/pipeline/transactions"],
  ]) {
    const { client, posts } = transport(() => {
      const reply = new Response(body, { status: 409, headers: { "content-type": "application/json" } });
      return url ? { status: 409, headers: reply.headers, body: reply.body, url } : reply;
    });
    let waits = 0;
    client.waitForTransactionStatus = async () => { waits += 1; };
    await assert.rejects(
      client.submitTransactionAndWait(signed),
      (error) => url ? /receipt URL/u.test(error.message) : error instanceof ToriiHttpError && error.status === 409,
    );
    assert.equal(waits, 0);
    assert.equal(posts(), 1);
  }
});

test("a contradictory or misrouted 202 cannot start a status wait", async () => {
  for (const [reply, expected] of [
    [() => response(receipt, { "x-iroha-reject-code": "queue_full" }), /rejection code/u],
    [() => ({
      status: 202, redirected: true, headers: new Headers(headers), body: null,
    }), /redirected/u],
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

test("Node checks both BLS groups through the client's native key owner for JSON and Norito", async () => {
  for (const [curve, prefix, group] of [[3, "ea0130", bls12_381.G1], [5, "eb0160", bls12_381.G2]]) {
    const bytes = group.Point.BASE.toBytes(true);
    const signer = prefix + Buffer.from(bytes).toString("hex").toUpperCase();
    const signedReceipt = { ...receipt, payload: { ...receipt.payload, signer } };
    for (const binary of [false, true]) {
      const refusal = new Error("native key refused");
      const calls = [];
      const { client } = transport(() => binary
        ? new Response(frame, { status: 202, headers: { ...headers, "content-type": "application/x-norito" } })
        : response(signedReceipt), {
        decodeTransactionReceiptJson: () => JSON.stringify(signedReceipt),
        accountPublicKeyAdmit(id, key) { calls.push([id, key]); throw refusal; },
      });
      await assert.rejects(client.submitTransaction(signed), (error) => error.cause === refusal);
      assert.deepEqual(calls, [[curve, bytes]]);
    }
    const missing = transport(() => response(signedReceipt), { accountPublicKeyAdmit: undefined });
    await assert.rejects(missing.client.submitTransaction(signed), /signer/u);
  }
});

test("browser receipt validation checks nonidentity BLS keys without a native binding", () => {
  for (const [prefix, group] of [["ea0130", bls12_381.G1], ["eb0160", bls12_381.G2]]) {
    const withKey = (point) => ({
      ...receipt, payload: { ...receipt.payload, signer: prefix + point.toHex(true).toUpperCase() },
    });
    const valid = withKey(group.Point.BASE);
    assert.deepEqual(parseSubmissionReceiptJson(JSON.stringify(valid), "application/json", hash), valid);
    assert.throws(() => validateSubmissionReceipt(withKey(group.Point.ZERO), hash), /signer/u);
  }
});

test("missing or invalid local identity prevents dispatch", async () => {
  for (const hashSignedTransaction of [undefined, () => Buffer.alloc(32)]) {
    const { client, posts } = transport(response, { hashSignedTransaction });
    await assert.rejects(client.submitTransaction(signed), /hash/iu);
    assert.equal(posts(), 0);
  }
});
