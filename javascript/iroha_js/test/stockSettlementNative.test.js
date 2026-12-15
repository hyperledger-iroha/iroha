// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import test from "node:test";
import { encodeGameValueV1 } from "../src/game.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { createStockNativeBridgeV1 } from "../src/stockSettlementNative.js";
import { reviewStockSettlementV1 } from "../src/stockSettlement.js";
import { fixture, identity } from "./helpers/stockWallet.js";

function bridge(binding) {
  return createStockNativeBridgeV1(createNativeRuntime(binding));
}

function inputFor(f) {
  return {
    sessionRecordBytes: f.record,
    proofEnvelopeBytes: encodeGameValueV1("ExecutionProofEnvelopeV1", f.settlement.proof),
    outcomeBytes: encodeGameValueV1("GameOutcomeV1", f.settlement.outcome),
    networkPrefix: identity.networkPrefix,
  };
}

test("the Stock native bridge exchanges only the three bare canonical archives and deployment prefix", async () => {
  const f = fixture();
  const input = inputFor(f);
  const proposal = {
    proof_envelope_hex: Buffer.from(input.proofEnvelopeBytes).toString("hex"),
    outcome_hex: Buffer.from(input.outcomeBytes).toString("hex"),
  };
  const sdk = bridge({
    deriveStockSettlementV1(record, prefix) {
      assert.equal(prefix, input.networkPrefix);
      assert.deepEqual(Uint8Array.from(record), f.record);
      return JSON.stringify(proposal);
    },
    verifyStockSettlementV1(record, proof, outcome, prefix) {
      assert.equal(prefix, input.networkPrefix);
      assert.deepEqual(Uint8Array.from(record), f.record);
      assert.equal(Buffer.from(proof).toString("hex"), proposal.proof_envelope_hex);
      assert.equal(Buffer.from(outcome).toString("hex"), proposal.outcome_hex);
      return JSON.stringify(f.receipt);
    },
  });
  assert.deepEqual(sdk.deriveStockSettlementV1(f.record, input.networkPrefix), f.settlement);
  const review = await reviewStockSettlementV1(f.payload(), f.pins, {
    ...f.wallet, verifySettlement: sdk.verifyNativeStockSettlementV1,
  });
  assert.equal(review.revision, f.receipt.revision);
  assert.equal(review.sourceDigestHex, f.receipt.source_digest_hex);
  proposal.outcome_hex += "00";
  assert.throws(() => sdk.deriveStockSettlementV1(f.record, input.networkPrefix));
});

test("native Stock bridge rejects missing methods, malformed output and unbound proposals", () => {
  const f = fixture();
  const input = inputFor(f);
  const missing = bridge({});
  assert.throws(() => missing.deriveStockSettlementV1(f.record, input.networkPrefix), /unavailable/);
  assert.throws(() => missing.verifyNativeStockSettlementV1(input), /unavailable/);
  for (const changed of [
    { networkPrefix: -1 }, { networkPrefix: "753" }, { sessionRecordBytes: new Uint8Array() },
    { proofEnvelopeBytes: Buffer.alloc(1025) }, { outcomeBytes: Buffer.alloc(65_537) },
  ]) assert.throws(() => missing.verifyNativeStockSettlementV1({ ...input, ...changed }), /prefix|requires bounded/);
  for (const reply of ["", "true", "{}", JSON.stringify({ ...f.receipt, verified: false })]) {
    const sdk = bridge({ verifyStockSettlementV1: () => reply });
    assert.throws(() => sdk.verifyNativeStockSettlementV1(input));
  }
  const proposal = {
    proof_envelope_hex: Buffer.from(input.proofEnvelopeBytes).toString("hex"),
    outcome_hex: Buffer.from(input.outcomeBytes).toString("hex"),
  };
  const sdk = bridge({ deriveStockSettlementV1: () => JSON.stringify(proposal) });
  assert.throws(() => sdk.deriveStockSettlementV1(Buffer.of(2), input.networkPrefix), /inconsistent/);
  proposal.proof_envelope_hex = proposal.proof_envelope_hex.toUpperCase();
  assert.throws(() => sdk.deriveStockSettlementV1(f.record, input.networkPrefix), /invalid hex/);
});

test("the native finality bridge requires a selected session and preserves exact prior height and digest", () => {
  const { pins } = fixture();
  const previous = Object.freeze({ height: "9007199254740993", digestHex: "a3".repeat(48) });
  const options = {
    ...pins, previous, policyBytes: Buffer.of(1), evidenceBytes: Buffer.of(2),
  };
  const response = {
    network_id: pins.networkId.toString(), session_id: pins.sessionId, height: previous.height,
    digest_hex: previous.digestHex, creation_time_ms: "18446744073709551614", record_hex: "0123",
  };
  const sdk = bridge({
    verifyStockFinalityV1(policy, evidence, network, session, prefix, height, digest) {
      assert.deepEqual(policy, Buffer.of(1));
      assert.deepEqual(evidence, Buffer.of(2));
      assert.deepEqual(network, pins.networkId.toBytes());
      assert.equal(session, pins.sessionId);
      assert.equal(prefix, pins.networkPrefix);
      assert.equal(height, previous.height);
      assert.equal(digest.toString("hex"), previous.digestHex);
      return JSON.stringify(response);
    },
  });
  const read = sdk.verifyNativeStockFinalityV1(options);
  assert.deepEqual(read.position, previous);
  assert.equal(read.creationTimeMs, response.creation_time_ms);
  assert.deepEqual(read.sessionRecordBytes, Buffer.of(1, 35));
  for (const change of [
    { height: "9007199254740992" }, { height: "01" }, { digest_hex: "aa".repeat(48) },
    { height: "18446744073709551616" }, { record_hex: "ab1" }, { record_hex: "AB" },
    { creation_time_ms: 12 }, { network_id: "other" }, { session_id: "other" }, { extra: 1 },
  ]) {
    assert.throws(() => bridge({
      verifyStockFinalityV1() { return JSON.stringify({ ...response, ...change }); },
    }).verifyNativeStockFinalityV1(options));
  }
  for (const change of [
    { sessionId: "other" }, { previous: { height: "2" } },
    { previous: { ...previous, height: "1" } }, { previous: null },
    { evidenceBytes: new Uint8Array() }, { policyBytes: "pins" },
  ]) {
    assert.throws(() => sdk.verifyNativeStockFinalityV1({ ...options, ...change }));
  }
  assert.throws(() => bridge({}).verifyNativeStockFinalityV1(options), /unavailable/u);
});
