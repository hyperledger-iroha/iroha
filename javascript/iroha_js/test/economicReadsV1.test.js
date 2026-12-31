// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { ed25519 } from "@noble/curves/ed25519.js";

import {
  canonicalRequestSignatureMessage, LocalSigningContext, NetworkId,
  ToriiClient, ToriiHttpError, verifyEd25519,
} from "../src/index.js";
import {
  COMPACT_LEN_FLAG, encodeNoritoField, frameNoritoPayload, NORITO_FRAME_HEADER_LENGTH,
  schemaHashForTypeName, withNoritoCompactLengths,
} from "../src/noritoValueCodecs.js";
import { errorEnvelopeFrame, jsonErrorEnvelope } from "./helpers/toriiErrorEnvelope.js";

const vectors = JSON.parse(readFileSync(
  new URL("../../../fixtures/governance/economic_reads_v1.json", import.meta.url), "utf8",
));
const origin = "https://torii.invalid";
const networkId = NetworkId.parse(vectors.network_id);
const localSigningContext = new LocalSigningContext(networkId, vectors.chain_discriminant);
// Same Ed25519 seed as iroha_data_model/examples/economic_read_vectors.rs.
const canonicalAuth = { accountId: "reader@sora", privateKey: Buffer.alloc(32, 7) };
const publicKey = Buffer.from(ed25519.getPublicKey(canonicalAuth.privateKey));
const norito = "application/x-norito";
const limit = 32 * 1024;
const { id, case_id: caseId } = vectors;
const reads = {
  facility: ["getEconomicFacilityWireV1", [id]],
  mandate: ["getEconomicMandateWireV1", [id]],
  order: ["getEconomicOrderWireV1", [id]],
  receipt: ["getEconomicReceiptWireV1", [id]],
  petition: ["getEconomicPetitionWireV1", [id, caseId]],
  participation: ["getEconomicParticipationWireV1", [id]],
  own_participation: ["getOwnEconomicParticipationWireV1", [id]],
};
const frames = Object.fromEntries(vectors.reads.map((row) => [row.name, Buffer.from(row.frame_hex, "hex")]));
const orderSchema = schemaHashForTypeName(vectors.reads.find((row) => row.name === "order").record);
const orderPayload = frames.order.subarray(NORITO_FRAME_HEADER_LENGTH);

function client(fetchImpl) {
  return new ToriiClient(origin, { localSigningContext, maxRetries: 5, fetchImpl });
}

function reply(body, headers = {}) {
  return new Response(body, { headers: { "Content-Type": norito, ...headers } });
}

test("economic reads sign exactly the seven GET paths and return the original bytes", async () => {
  assert.deepEqual(Object.keys(frames), Object.keys(reads));
  assert.equal(orderPayload.readBigUInt64LE(34), BigInt(vectors.height));
  for (const { name, path } of vectors.reads) {
    const [method, args] = reads[name];
    const calls = [];
    const torii = client(async (url, init) => {
      calls.push({ url, init });
      return reply(frames[name]);
    });
    const wire = await torii[method](...args, { canonicalAuth });
    assert.deepEqual(wire, frames[name]);
    assert.equal(calls.length, 1);
    const { url, init } = calls.pop();
    assert.equal(url, origin + path);
    assert.equal(init.method, "GET");
    assert.equal(init.body, undefined);
    assert.equal(init.redirect, "error");
    assert.equal(init.cache, "no-store");
    const headers = new Headers(init.headers);
    assert.equal(headers.get("accept"), norito);
    assert.equal(headers.get("accept-encoding"), "identity");
    assert.equal(headers.get("cache-control"), "no-store");
    assert.equal(headers.get("x-iroha-account"), canonicalAuth.accountId);
    assert.equal(headers.get("x-iroha-public-key"), publicKey.toString("base64"));
    const message = canonicalRequestSignatureMessage({
      networkId, method: "GET", path, query: "", body: Buffer.alloc(0),
      timestampMs: Number(headers.get("x-iroha-timestamp-ms")),
      nonce: headers.get("x-iroha-nonce"),
    });
    assert.ok(verifyEd25519(message, Buffer.from(headers.get("x-iroha-signature"), "base64"), publicKey));
  }
});

test("economic reads refuse all foreign networks, subjects, cases and accounts", async () => {
  const expected = Object.keys(reads).flatMap((name) => [`${name}.network`, `${name}.subject`]);
  expected.push("petition.case", "own_participation.account", "facility.account");
  assert.deepEqual(vectors.foreign.map((row) => `${row.name}.${row.identity}`).sort(), expected.sort());
  for (const { name, identity, frame_hex: hex } of vectors.foreign) {
    const [method, args] = reads[name];
    const bytes = Buffer.from(hex, "hex");
    const torii = client(async () => reply(bytes));
    const field = ["network", "account"].includes(identity) ? identity : "record";
    await assert.rejects(torii[method](...args, { canonicalAuth }), new RegExp(`another ${field}`, "u"));
    if (identity === "account") {
      const other = { accountId: "other@sora", privateKey: Buffer.alloc(32, 8) };
      assert.deepEqual(await torii[method](...args, { canonicalAuth: other }), bytes);
    }
  }
});

test("each economic read requires its own record type", async () => {
  for (const [name, [method, args]] of Object.entries(reads)) {
    for (const [other, frame] of Object.entries(frames)) {
      if (other !== name) {
        const torii = client(async () => reply(frame));
        await assert.rejects(torii[method](...args, { canonicalAuth }), /schema hash/u);
      }
    }
  }
});

test("economic reads check the exact header, checksum, alignment, height and field bounds", async () => {
  const changed = (index, value) => {
    const bytes = Buffer.from(frames.order);
    bytes[index] = value;
    return bytes;
  };
  const wrap = (payload, padding = 0) => frameNoritoPayload(payload, orderSchema, COMPACT_LEN_FLAG, padding);
  const wrongHeight = Buffer.from(orderPayload);
  wrongHeight[33] = 7;
  const longHeight = Buffer.concat([orderPayload.subarray(0, 33), Buffer.of(0x88, 0), orderPayload.subarray(34)]);
  for (const [bytes, reason] of [
    [changed(0, 0xce), /NRT0/u],
    [changed(4, 1), /version/u],
    [changed(5, 1), /layout/u],
    [changed(22, 1), /uncompressed/u],
    [changed(31, frames.order[31] ^ 1), /CRC64/u],
    [changed(39, 0), /compact/u],
    [changed(39, 3), /flags/u],
    [frames.order.subarray(0, 20), /shorter/u],
    [frames.order.subarray(0, -1), /exceeds/u],
    [Buffer.concat([frames.order, Buffer.of(0)]), /padding/u],
    [wrap(orderPayload, 8), /padding/u],
    [wrap(wrongHeight), /block height/u],
    [wrap(longHeight), /minimally encoded/u],
    [wrap(orderPayload.subarray(0, 39)), /height/u],
    [wrap(orderPayload.subarray(0, -1)), /overran/u],
    [wrap(Buffer.concat([orderPayload, Buffer.of(1, 0)])), /trailing/u],
  ]) {
    const torii = client(async () => reply(bytes));
    await assert.rejects(torii.getEconomicOrderWireV1(id, { canonicalAuth }), reason);
  }
  const facilitySchema = schemaHashForTypeName("iroha_data_model::governance::economics::reads::FacilityReadV1");
  const facilityPayload = frames.facility.subarray(NORITO_FRAME_HEADER_LENGTH + 8);
  assert.equal(facilityPayload.at(-9), 8);
  for (const count of [0, 7, 9]) {
    const payload = Buffer.concat([facilityPayload.subarray(0, -9), Buffer.of(count), Buffer.alloc(count)]);
    const altered = frameNoritoPayload(payload, facilitySchema, COMPACT_LEN_FLAG, 8);
    const endpoint = client(async () => reply(altered));
    await assert.rejects(endpoint.getEconomicFacilityWireV1(id, { canonicalAuth }), /claimable/u);
  }
  const unaligned = Buffer.from(frames.facility);
  unaligned[NORITO_FRAME_HEADER_LENGTH] = 1;
  const torii = client(async () => reply(unaligned));
  await assert.rejects(torii.getEconomicFacilityWireV1(id, { canonicalAuth }), /padding/u);
});

test("economic reads require signing and exact lowercase IDs without an account selector", async () => {
  let sent = 0;
  const fetchImpl = async () => { sent += 1; return reply(Buffer.of(1)); };
  const torii = client(fetchImpl);
  for (const [method, args] of Object.values(reads)) {
    for (const options of [undefined, {}, { canonicalAuth: null }]) {
      await assert.rejects(torii[method](...args, options), /canonicalAuth/u);
    }
    for (const bad of [id.toUpperCase(), "0x" + id, id + " ", id.slice(2), id + "/me", Buffer.alloc(32)]) {
      await assert.rejects(torii[method](bad, ...args.slice(1), { canonicalAuth }), TypeError);
    }
  }
  await assert.rejects(torii.getEconomicPetitionWireV1(id, caseId.toUpperCase(), { canonicalAuth }), TypeError);
  for (const extra of [{ accountId: "other@sora" }, { headers: {} }, { params: {} }]) {
    await assert.rejects(torii.getOwnEconomicParticipationWireV1(id, { canonicalAuth, ...extra }), /unsupported/u);
  }
  const unsigned = new ToriiClient(origin, { fetchImpl });
  await assert.rejects(unsigned.getEconomicFacilityWireV1(id, { canonicalAuth }), /LocalSigningContext/u);
  assert.equal(sent, 0);
});

test("economic reads preserve negotiated error envelopes without retry or absence guessing", async () => {
  const message = "signer cannot read this record";
  for (const [status, code, contentType, encode] of [
    [403, "query_validation_failed", norito, errorEnvelopeFrame],
    [404, "not_found", "application/json", jsonErrorEnvelope],
    [503, "service_unavailable", norito, errorEnvelopeFrame],
  ]) {
    let calls = 0;
    const torii = client(async () => {
      calls += 1;
      return new Response(encode(code, message), { status, headers: { "Content-Type": contentType } });
    });
    await assert.rejects(torii.getEconomicReceiptWireV1(id, { canonicalAuth }), (error) => {
      assert.ok(error instanceof ToriiHttpError);
      assert.deepEqual([error.status, error.envelopeCode, error.errorMessage], [status, code, message]);
      return true;
    });
    assert.equal(calls, 1);
  }
});

test("economic reads reject transformed, ambiguous, oversized and empty response bodies", async () => {
  const get = (response) => client(async () => response).getEconomicOrderWireV1(id, { canonicalAuth });
  const bytes = Buffer.of(0, 0xff);
  for (const [headers, expected] of [
    [{ "Content-Type": "application/json" }, /application\/x-norito/u],
    [{ "Content-Type": norito + "; version=1" }, /application\/x-norito/u],
    [{ "Content-Encoding": "gzip" }, /Content-Encoding/u],
    [{ "Content-Length": "3" }, /Content-Length/u],
    [{ "Content-Length": String(limit + 1) }, /32768-byte/u],
    [{ "X-Iroha-Reject-Code": "refused" }, /rejection code/u],
  ]) {
    await assert.rejects(get(reply(bytes, headers)), expected);
  }
  await assert.rejects(get(new Response(bytes)), /application\/x-norito/u);
  await assert.rejects(get(reply(new ReadableStream({ start(c) { c.close(); } }))), /empty/u);
  // The SDK bounds the frame and checks the outer field lengths without interpreting balances.
  const prefix = orderPayload.subarray(0, 33 + 9 + 65);
  const resultLength = limit - NORITO_FRAME_HEADER_LENGTH - prefix.length - 3; // three-byte compact length
  const result = withNoritoCompactLengths(() => encodeNoritoField(Buffer.alloc(resultLength, 7)));
  const maximum = frameNoritoPayload(Buffer.concat([prefix, result]), orderSchema, COMPACT_LEN_FLAG);
  assert.equal(maximum.length, limit);
  const stream = (extra) => new ReadableStream({
    start(c) {
      c.enqueue(maximum.subarray(0, -1));
      c.enqueue(Buffer.concat([maximum.subarray(-1), extra]));
      c.close();
    },
  });
  await assert.rejects(get(reply(stream(Buffer.of(7)))), /32768-byte/u);
  assert.deepEqual(await get(reply(stream(Buffer.alloc(0)), {
    "Content-Length": String(limit), "Content-Encoding": "identity",
  })), maximum);
});

test("economic reads can be cancelled during the bounded response", async () => {
  const controller = new AbortController();
  const torii = client(async () => reply(new ReadableStream({
    pull() { controller.abort(); },
  }, { highWaterMark: 0 })));
  await assert.rejects(
    torii.getEconomicParticipationWireV1(id, { canonicalAuth, signal: controller.signal }),
    { name: "AbortError" },
  );
});

test("economic wire declarations require exact arguments and return Buffer", () => {
  const result = spawnSync(process.execPath, [
    fileURLToPath(new URL("../node_modules/typescript/bin/tsc", import.meta.url)),
    "--ignoreConfig", "--noEmit", "--strict", "--target", "ES2022", "--module", "NodeNext",
    "--moduleResolution", "NodeNext", "--types", "node",
    fileURLToPath(new URL("./fixtures/typescript/economicReadsV1.types.ts", import.meta.url)),
  ], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stdout + result.stderr);
});
