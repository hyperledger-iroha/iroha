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

function historyFixture() {
  const { pins } = fixture();
  const policyBytes = Buffer.of(1);
  const previous = { height: "3", digestHex: "a3".repeat(48) };
  const input = { ...pins, previous, policyBytes };
  const row = { sessionId: pins.sessionId, observationBytes: Buffer.of(5) };
  const payment = { ...row, opening: false, transactionHashHex: "ab".repeat(32) };
  const response = {
    network_id: pins.networkId.toString(), session_id: pins.sessionId, height: "3",
    digest_hex: previous.digestHex, creation_time_ms: "123", record_hex: "0123",
  };
  const binding = {
    createStockHistoryV1(policy, network, prefix, height, digest) {
      assert.notStrictEqual(policy, policyBytes);
      assert.deepEqual(policy, policyBytes);
      assert.deepEqual(network, pins.networkId.toBytes());
      assert.equal(prefix, pins.networkPrefix);
      assert.equal(height, previous.height);
      assert.equal(digest.toString("hex"), previous.digestHex);
      return { handle: { approved: false }, firstHeight: "2", lastHeight: "18446744073709551615" };
    },
    forkStockHistoryV1(handle) { return { ...handle }; },
    clearStockHistoryReviewV1(handle) { handle.approved = false; },
    advanceStockHistoryV1(handle, bytes, through) {
      assert.equal(typeof through, "string");
      assert.equal(typeof handle.approved, "boolean");
      if (!bytes[0]) throw new Error("invalid decision");
      return String(bytes[0]);
    },
    reviewStockHistoryV1(handle, observation, session) {
      assert.equal(session, pins.sessionId);
      assert.notStrictEqual(observation, row.observationBytes);
      assert.deepEqual(observation, row.observationBytes);
      handle.approved = true;
      return JSON.stringify(response);
    },
    receiptStockHistoryV1(handle, observation, session, tx, opening) {
      assert.deepEqual(observation, row.observationBytes);
      assert.equal(session, pins.sessionId);
      assert.equal(tx.toString("hex"), payment.transactionHashHex);
      if (opening === handle.approved) throw new Error("approval state");
      handle.approved = false;
      return JSON.stringify(response);
    },
  };
  return { binding, input, response, row, payment };
}

test("incremental history binds the prior, preserves u64 targets and hides native state", () => {
  const { binding, input, row, response } = historyFixture();
  const history = bridge(binding).createNativeStockHistoryV1(input);
  assert.ok(Object.isFrozen(history));
  assert.deepEqual(Object.keys(history).sort(), ["advance", "clearReview", "firstHeight", "fork", "height", "lastHeight", "receipt", "review"]);
  input.previous.digestHex = "ff".repeat(48);
  const advance = (n, through = "18446744073709551615") =>
    history.advance({ pageBytes: Buffer.of(n), through });
  assert.equal(history.height, "0");
  for (const through of ["1", "03", "18446744073709551616", 3]) {
    assert.throws(() => advance(1, through), /target/);
  }
  for (const height of [1, 2]) {
    assert.equal(advance(height), String(height));
    assert.throws(() => history.review(row), /required position/);
  }
  assert.throws(() => advance(0), /invalid decision/);
  assert.throws(() => advance(2), /progress/);
  assert.throws(() => advance(4, "3"), /progress/);
  assert.equal(history.height, "2");
  advance(3);
  const review = history.review(row);
  assert.equal(review.position.digestHex, response.digest_hex);
  assert.throws(() => history.review({ ...row, sessionId: "other" }), /session selection/);
  for (const change of [{ digest_hex: "ff".repeat(48) }, { height: "4" }, { session_id: "other" }]) {
    const prior = { ...response };
    Object.assign(response, change);
    assert.throws(() => history.review(row), /finality position|verified history/);
    Object.assign(response, prior);
  }
  assert.throws(() => bridge({}).createNativeStockHistoryV1(input), /unavailable/);
  assert.throws(() => bridge({ ...binding, createStockHistoryV1: () => null })
    .createNativeStockHistoryV1(input));
  assert.throws(() => bridge({ ...binding, advanceStockHistoryV1: () => "257" })
    .createNativeStockHistoryV1(input).advance({ pageBytes: Buffer.of(1), through: "257" }), /progress/);
});

test("native witness bounds survive forks and permit historical reads through the last height", () => {
  const { binding, input, row } = historyFixture();
  const open = fields => bridge({
    ...binding,
    createStockHistoryV1: () => ({ handle: { approved: false }, firstHeight: "3", lastHeight: "3", ...fields }),
  }).createNativeStockHistoryV1(input);
  for (const bad of [
    { firstHeight: "1" }, { lastHeight: "03" }, { firstHeight: "4" }, { lastHeight: 3 },
    { lastHeight: "18446744073709551616" }, { firstHeight: "2", lastHeight: "2" },
    { handle: null }, { extra: true },
  ]) assert.throws(() => open(bad));
  const history = open({});
  assert.equal(history.firstHeight, "3");
  assert.equal(history.fork().lastHeight, "3");
  assert.throws(() => history.advance({ pageBytes: Buffer.of(4), through: "4" }), /target/);
  history.advance({ pageBytes: Buffer.of(3), through: "3" });
  assert.equal(history.review(row).position.height, "3");
});

test("forked history isolates a review and requires a later exact transaction receipt", () => {
  const { binding, input, row, payment, response } = historyFixture();
  const history = bridge(binding).createNativeStockHistoryV1(input);
  history.advance({ pageBytes: Buffer.of(3), through: "3" });
  history.review(row);
  assert.throws(() => history.fork().receipt(payment), /finality position/);
  const branch = history.fork();
  branch.advance({ pageBytes: Buffer.of(4), through: "4" });
  response.height = "4";
  for (const change of [
    { opening: 0 }, { transactionHashHex: "aa".repeat(32) }, { transactionHashHex: "AB".repeat(32) },
  ]) assert.throws(() => branch.receipt({ ...payment, ...change }), /receipt selection/);
  history.clearReview();
  assert.throws(() => history.receipt(payment), /approval state/);
  assert.equal(history.height, "3");
  assert.equal(branch.receipt(payment).position.height, "4");
  assert.throws(() => branch.receipt(payment), /approval state/);
  assert.throws(() => branch.receipt({ ...payment, opening: true }), /finality position/);
  history.advance({ pageBytes: Buffer.of(4), through: "4" });
  assert.equal(history.receipt({ ...payment, opening: true }).position.height, "4");
});

test("archive partition is bounded, copied and conveys no verified position", () => {
  const archive = Buffer.of(4);
  const parts = { height: "2", pages: [Buffer.of(1), Buffer.of(2)], observationBytes: Buffer.of(3) };
  const split = bridge({
    splitStockEvidenceV1(evidence, limit) {
      assert.notStrictEqual(evidence, archive);
      assert.deepEqual(evidence, archive);
      assert.equal(limit, 1);
      return parts;
    },
  }).splitNativeStockEvidenceV1;
  const copy = split(archive, 1);
  assert.deepEqual(copy, parts);
  assert.ok(Object.isFrozen(copy) && Object.isFrozen(copy.pages));
  parts.pages[0][0] = 7;
  parts.observationBytes[0] = 9;
  assert.equal(copy.pages[0][0], 1);
  assert.equal(copy.observationBytes[0], 3);
  for (const bound of [0, 1.5, 257, "1", NaN]) assert.throws(() => split(archive, bound), /page limit/);
  for (const change of [
    { pages: [] }, { pages: [Buffer.of(1)] }, { height: "1" }, { height: "02" },
    { pages: [Buffer.of(1), Buffer.alloc(0)] }, { observationBytes: "" }, { verified: true },
  ]) {
    assert.throws(() => bridge({ splitStockEvidenceV1: () => ({ ...parts, ...change }) })
      .splitNativeStockEvidenceV1(archive, 1));
  }
  assert.throws(() => bridge({}).splitNativeStockEvidenceV1(archive, 1), /unavailable/);
});
