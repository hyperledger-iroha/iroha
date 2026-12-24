import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { NetworkId } from "../src/index.js";
import { _createCryptoApi, kaigiStaleStateV1 } from "../src/crypto.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import * as browserCrypto from "../src/crypto.browser.js";
import { makeNativeTest } from "./helpers/native.js";

/**
 * Public Kaigi verification over the fixture that every SDK shares. The verifier is a
 * recorder here; only account text goes to native code.
 */
const nativeTest = makeNativeTest(test, { require: ["accountAddressParseEncoded"] });
const fixture = JSON.parse(readFileSync(new URL(
  "../../../fixtures/kaigi/private_proofs_v1.json", import.meta.url,
), "utf8"));
const hex = (value) => Buffer.from(value, "hex");
const cases = new Map(fixture.cases.map((item) => [item.name, item]));
const ACTIONS = { create: "hostCreate", join: "join", leave: "leave", end: "hostEnd", usage: "usage" };

function options(name) {
  const item = cases.get(name);
  const member = name === "join" || name === "leave";
  const usage = name === "usage";
  return {
    networkId: NetworkId.fromBytes(hex(fixture.network_id)),
    callId: { domainId: fixture.domain_id, callName: fixture.call_name },
    hostId: fixture.host_id,
    action: ACTIONS[name],
    preRosterRoot: hex(item.pre_roster_root),
    proof: Buffer.from(item.proof, "base64"),
    verifyingKeyHash: hex(usage ? fixture.usage_key_hash : fixture.authorization_key_hash),
    ...(usage
      ? {
          segmentIndex: fixture.segment_index,
          durationMs: BigInt(fixture.duration_ms),
          billedGas: BigInt(fixture.billed_gas),
          hostCommitment: hex(item.commitment),
          usageCommitment: hex(item.nullifier),
        }
      : {
          subjectId: member ? fixture.participant_id : fixture.host_id,
          participationSequence: member ? BigInt(fixture.participation_sequence) : 0n,
          commitment: hex(item.commitment),
          nullifier: hex(item.nullifier),
        }),
  };
}

function capture(outcome = () => {}) {
  const calls = [];
  const api = _createCryptoApi(createNativeRuntime({
    verifyKaigiProofV1: (...args) => { calls.push(args.map((value) => Buffer.from(value))); outcome(); },
  }));
  return { api, calls };
}

nativeTest("Kaigi verification hands the native verifier the exact Rust statement of every action", () => {
  assert.equal(cases.size, 5);
  for (const [name, item] of cases) {
    const { api, calls } = capture();
    const input = options(name);
    assert.equal(api.verifyKaigiProofV1(input), undefined);
    assert.equal(calls.length, 1);
    const [statement, artifacts, keyHash] = calls[0];
    assert.deepEqual(statement, Buffer.from(item.statement, "base64"), name);
    assert.deepEqual(artifacts, Buffer.concat([
      hex(item.commitment), hex(item.nullifier), hex(item.pre_roster_root), input.proof,
    ]), name);
    assert.deepEqual(keyHash, Buffer.from(input.verifyingKeyHash), name);
  }
});

nativeTest("Kaigi verification passes a native refusal on", () => {
  const { api } = capture(() => { throw new Error("envelope proves a different statement"); });
  assert.throws(() => api.verifyKaigiProofV1(options("join")), /different statement/u);
  assert.throws(() => api.verifyKaigiProofV1({ ...options("join"), hostId: "not an account" }), /hostId/u);
});

test("Kaigi verification refuses malformed input before native code", () => {
  const { api, calls } = capture();
  const callId = { domainId: fixture.domain_id, callName: fixture.call_name };
  for (const [name, change, message] of [
    ["join", { action: "Join" }, /unknown Kaigi proof action/u],
    ["join", { authorization: Buffer.alloc(32) }, /unknown Kaigi verification option: authorization/u],
    ["join", { participationSequence: 1 }, /participationSequence/u],
    ["join", { participationSequence: 1n << 64n }, /participationSequence/u],
    ["join", { commitment: Buffer.alloc(32, 0xff) }, /commitment must be canonical/u],
    ["join", { nullifier: Buffer.alloc(31) }, /nullifier/u],
    ["join", { preRosterRoot: "00".repeat(32) }, /preRosterRoot/u],
    ["join", { proof: Buffer.alloc(0) }, /proof must be/u],
    ["join", { verifyingKeyHash: Buffer.alloc(31) }, /verifyingKeyHash/u],
    ["join", { networkId: Buffer.alloc(32) }, /NetworkId/u],
    ["join", { callId: { ...callId, callName: "two words" } }, /callId.callName/u],
    ["join", { callId: { ...callId, domainId: "no-data-space" } }, /callId.domainId/u],
    ["join", { callId: { ...callId, extra: 1 } }, /exactly domainId and callName/u],
    ["create", { subjectId: fixture.participant_id }, /host as its subject/u],
    ["end", { participationSequence: 1n }, /sequence zero/u],
    ["usage", { segmentIndex: -1 }, /segmentIndex/u],
    ["usage", { segmentIndex: 0x1_0000_0000 }, /segmentIndex/u],
    ["usage", { durationMs: 1 }, /durationMs/u],
    ["usage", { commitment: Buffer.alloc(32) }, /unknown Kaigi verification option: commitment/u],
  ]) {
    assert.throws(
      () => api.verifyKaigiProofV1({ ...options(name), ...change }),
      (error) => error instanceof TypeError && message.test(error.message),
      `${name} ${Object.keys(change)}`,
    );
  }
  assert.throws(() => api.verifyKaigiProofV1(null), TypeError);
  assert.equal(calls.length, 0);
});

test("a stale Kaigi rejection names the state to read again", () => {
  const root = "roster root differs from authenticated call state";
  const usage = "Kaigi usage differs from authenticated call, host, root, segment or billed tuple";
  for (const stale of [kaigiStaleStateV1, browserCrypto.kaigiStaleStateV1]) {
    assert.equal(stale(`Validation failed: ${root}`), "rosterRoot");
    assert.equal(stale(new Error(usage)), "usageContext");
    assert.equal(stale(new Error("submission failed", { cause: new Error(root) })), "rosterRoot");
    const loop = new Error("loop");
    loop.cause = loop;
    for (const other of [loop, "nullifier already used", "", null, undefined, 7, {}]) {
      assert.equal(stale(other), null);
    }
  }
  assert.throws(() => browserCrypto.verifyKaigiProofV1(options("join")), /unavailable/u);
});
