// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { _parseCanonicalAccountAddress } from "../../src/address.js";
import { sign } from "../../src/crypto.browser.js";
import { buildGameInstructionV1, encodeGameValueV1 } from "../../src/game.js";
import { inspectToriiAccountIdentityViaNativeTransport } from "../../src/nativeAccountInspection.js";
import { createNativeRuntime } from "../../src/nativeRuntime.js";
import { NetworkId } from "../../src/networkId.js";
import { createStockSessionEncoderV1 } from "../../src/stockSession.js";
import { approveStockClaimV1, approveStockSettlementV1, stockCheckpointDigestV1 } from "../../src/stockSettlement.js";
import { createStockNativeBridgeV1 } from "../../src/stockSettlementNative.js";
import {
  browserSignedTransactionHashHex, buildBrowserInstructionTransactionPayload,
} from "../../src/transactionCodec.js";
import { stockAuthority } from "./stockAuthority.js";

// Keep the original Norito JSON tokens, including any u64s that cannot
// round-trip through JavaScript numbers. Verify the native boundary itself.
function checkRejectedInputs(binding, canonical, vector, verification, settled) {
  const { sessionRecordBytes: record, networkPrefix, proofEnvelopeBytes, outcomeBytes } = verification;
  const edited = (text, from, to) => {
    assert.ok(text.includes(from));
    return canonical(text.replace(from, to), networkPrefix);
  };
  const trailing = bytes => Buffer.concat([bytes, Buffer.of(0)]);
  const changed = bytes => {
    const copy = Buffer.from(bytes);
    copy[copy.length - 1] ^= 2;
    return copy;
  };
  for (const delta of [
    { sessionRecordBytes: settled },
    { sessionRecordBytes: trailing(record) },
    { sessionRecordBytes: edited(vector.session, '"revision":3', '"revision":5') },
    { sessionRecordBytes: edited(vector.session, '"liability":"6"', '"liability":"4"') },
    { proofEnvelopeBytes: changed(proofEnvelopeBytes) },
    { proofEnvelopeBytes: trailing(proofEnvelopeBytes) },
    { outcomeBytes: changed(outcomeBytes) },
    { outcomeBytes: trailing(outcomeBytes) },
  ]) {
    const bytes = { ...verification, ...delta };
    assert.throws(() => binding.verifyStockSettlementV1(
      bytes.sessionRecordBytes, bytes.proofEnvelopeBytes, bytes.outcomeBytes, networkPrefix,
    ));
  }
  for (const slot of [-1, 1.5, 1, 8, NaN]) {
    assert.throws(() => binding.verifyStockClaimV1(settled, slot, networkPrefix));
  }
  for (const bytes of [
    record, trailing(settled),
    edited(vector.settled, '"liability":"2"', '"liability":"3"'),
    edited(vector.settled, '"remaining":"2"', '"remaining":"3"'),
    edited(vector.settled, '"amount":"6"', '"amount":"5"'),
  ]) {
    assert.throws(() => binding.verifyStockClaimV1(bytes, 0, networkPrefix));
  }
  assert.throws(() => binding.deriveStockSettlementV1(settled, networkPrefix));
  assert.throws(() => binding.deriveStockSettlementV1(trailing(record), networkPrefix));
}

function stockRuntime(binding) {
  return createNativeRuntime({
    accountAddressParseEncoded: binding.accountAddressParseEncoded,
    accountAddressRender: binding.accountAddressRender,
    canonicalStockSessionV1: binding.canonicalStockSessionV1,
    deriveStockSettlementV1: binding.deriveStockSettlementV1,
    createStockHistoryV1: binding.createStockHistoryV1,
    advanceStockHistoryV1: binding.advanceStockHistoryV1,
    forkStockHistoryV1: binding.forkStockHistoryV1,
    clearStockHistoryReviewV1: binding.clearStockHistoryReviewV1,
    reviewStockHistoryV1: binding.reviewStockHistoryV1,
    receiptStockHistoryV1: binding.receiptStockHistoryV1,
    splitStockEvidenceV1: binding.splitStockEvidenceV1,
    verifyStockFinalityV1: binding.verifyStockFinalityV1,
    verifyStockReceiptV1: binding.verifyStockReceiptV1,
    verifyStockSettlementV1: binding.verifyStockSettlementV1,
    verifyStockClaimV1: binding.verifyStockClaimV1,
  });
}

/**
 * Exercise a fresh test NAPI build and the Rust-generated public Stock vector.
 * The caller selects the test artifact. Nothing here alters the production
 * loader, contacts a network, or reads an external wallet.
 */
export async function checkStockNativeIntegration(binding, rawJsonText) {
  const vector = JSON.parse(rawJsonText);
  const runtime = stockRuntime(binding);
  const canonical = createStockSessionEncoderV1(runtime);
  const native = createStockNativeBridgeV1(runtime);
  const { publicKey, privateKey, ...identity } = await stockAuthority();
  const { networkId, networkPrefix, authority, baseUrl } = identity;
  const record = canonical(vector.session, networkPrefix);
  const settled = canonical(vector.settled, networkPrefix);
  const checkHex = (archive, expected) => {
    assert.equal(typeof expected, "string");
    assert.equal(Buffer.from(archive).toString("hex"), expected.toLowerCase());
  };
  checkHex(record, vector.record_hex);
  checkHex(settled, vector.settled_hex);
  checkHex(networkId.toBytes(), vector.network_hex);
  const digest = stockCheckpointDigestV1({
    networkIdBytes: networkId.toBytes(),
    manifestBytes: Buffer.from(vector.manifest_hex, "hex"),
    admissionBytes: Buffer.from(vector.admission_hex, "hex"),
    checkpointBytes: Buffer.from(vector.checkpoint_hex, "hex"),
    replay: Buffer.from(vector.replay_hex, "hex"),
  });
  checkHex(digest, vector.checkpoint_message_hex);

  const value = native.deriveStockSettlementV1(record, networkPrefix);
  const proofEnvelopeBytes = encodeGameValueV1("ExecutionProofEnvelopeV1", value.proof);
  const outcomeBytes = encodeGameValueV1("GameOutcomeV1", value.outcome);
  checkHex(proofEnvelopeBytes, vector.proof_hex);
  checkHex(outcomeBytes, vector.outcome_hex);
  const verification = { sessionRecordBytes: record, proofEnvelopeBytes, outcomeBytes, networkPrefix };
  const receipt = native.verifyNativeStockSettlementV1(verification);
  assert.equal(receipt.network_id, networkId.toString());
  assert.equal(receipt.revision, "3");
  assert.equal(receipt.stake, "3");
  assert.deepEqual(receipt.entrants.map(entrant => entrant.amount), ["6", "0"]);
  assert.deepEqual(receipt.winner_slots, [0]);
  assert.ok(receipt.entrants.every(entrant => entrant.account !== authority));
  for (const [key, field] of Object.entries(value.proof.statement)) assert.equal(receipt[key], field, key);
  assert.equal(receipt.next_tick, 12);
  assert.equal(receipt.terminal_tick, 6);
  checkRejectedInputs(binding, canonical, vector, verification, settled);

  const pins = {
    ...identity, sessionId: value.session_id, signingPublicKey: publicKey,
    xorAssetDefinition: receipt.asset_definition, maxFee: "0.25",
  };
  const feePayment = {
    payer: "authority",
    chargeLimits: [{ kind: "nexus", assetDefinitionId: receipt.asset_definition, maxAmount: pins.maxFee }],
  };
  const confirmations = [];
  function wallet(selected, operation, payloadBytes) {
    return {
      isCurrent: () => true,
      readFinalizedSession: lookup => {
        assert.deepEqual(lookup, { sessionId: pins.sessionId, networkId: networkId.toString() });
        return selected;
      },
      async confirm(review) {
        assert.equal(review.operation, operation);
        assert.equal(review.authority, authority);
        assert.equal(review.signatureAlgorithm, "ml-dsa");
        assert.equal(review.payloadHashHex, Buffer.from(binding.transactionPayloadSigningHash(payloadBytes)).toString("hex"));
        confirmations.push(operation);
        return true;
      },
      signTransactionHash: ({ payloadHash }) => sign(payloadHash, privateKey, { algorithm: "ml-dsa" }),
    };
  }
  function checkSigned(payloadBytes, result) {
    const actual = binding.finalizeSignedTransaction({
      networkId: Buffer.from(networkId.toBytes()), authority, publicKey, payloadBytes,
      payloadHashHex: result.review.payloadHashHex, signature: result.signature,
    });
    assert.deepEqual(Buffer.from(result.signedTransaction), Buffer.from(actual.signedTransaction));
    assert.equal(result.hashHex, Buffer.from(actual.hash).toString("hex"));
    assert.equal(result.hashHex, Buffer.from(binding.hashSignedTransaction(result.signedTransaction)).toString("hex"));
    assert.equal(result.hashHex, browserSignedTransactionHashHex(result.signedTransaction, networkPrefix));
  }
  const settlementPayload = buildBrowserInstructionTransactionPayload({
    ...identity, instructions: [buildGameInstructionV1("SettleStockSessionV1", value)],
    feePayment, creationTimeMs: Date.now(), ttlMs: 120_000,
  });
  const settlement = await approveStockSettlementV1(settlementPayload, pins, {
    ...wallet(record, "SettleStockSessionV1", settlementPayload),
    verifySettlement: native.verifyNativeStockSettlementV1,
  });
  assert.equal(settlement.review.pool, "6");
  assert.equal(settlement.review.entrants[0].amount, "6");
  checkSigned(settlementPayload, settlement);

  const slot = 0;
  const claimInput = { sessionRecordBytes: settled, slot, networkPrefix };
  const claim = native.verifyNativeStockClaimV1(claimInput);
  assert.equal(claim.owner, receipt.entrants[slot].account);
  assert.equal(claim.award, "6");
  assert.equal(claim.remaining, "2");
  assert.equal(claim.revision, "4");
  assert.throws(() => native.verifyNativeStockClaimV1({ ...claimInput, slot: 1 }));
  const [, canonicalOwner] = _parseCanonicalAccountAddress(claim.owner, networkPrefix, runtime);
  const payoutIdentity = await inspectToriiAccountIdentityViaNativeTransport({
    accountId: claim.owner, networkId, baseUrl,
  }, async ({ body }) => ({
    ...JSON.parse(body), account_id_hex: "0x" + Buffer.from(canonicalOwner).toString("hex"),
    kind: "single_key", curve_id: 2, algorithm: "ml-dsa", controller: { status: "absent" },
  }));
  const claimPayload = buildBrowserInstructionTransactionPayload({
    ...identity, payoutIdentity, feePayment, creationTimeMs: Date.now(), ttlMs: 120_000,
    instructions: [{ ClaimGamePayoutV1: {
      session_id: pins.sessionId, slot, destination: claim.owner, amount: claim.remaining,
    } }],
  });
  const payout = await approveStockClaimV1(claimPayload, {
    ...pins, owner: claim.owner, slot, payoutIdentity, amount: claim.remaining, revision: claim.revision,
  }, {
    ...wallet(settled, "ClaimGamePayoutV1", claimPayload),
    verifyClaim: native.verifyNativeStockClaimV1,
  });
  assert.equal(payout.review.amount, "2");
  checkSigned(claimPayload, payout);
  assert.deepEqual(confirmations, ["SettleStockSessionV1", "ClaimGamePayoutV1"]);
  return {
    settlementHashHex: settlement.hashHex, claimHashHex: payout.hashHex,
    settlementBytes: settlement.signedTransaction.length, claimBytes: payout.signedTransaction.length,
    pool: settlement.review.pool, claimAmount: payout.review.amount,
  };
}

/** The Rust wallet has already checked both signed transactions on one fixture
 * chain. Repeat the reviews without access to its temporary signing key. */
export async function checkStockWalletIntegration(binding, rawJsonText) {
  const { settlement, claim, execution_hex: executionHex } = JSON.parse(rawJsonText);
  const runtime = stockRuntime(binding);
  const native = createStockNativeBridgeV1(runtime);
  const networkPrefix = 753;
  const baseUrl = "https://torii.example";
  const networkId = NetworkId.fromBytes(Buffer.from(settlement.network_hex, "hex"));
  const authority = settlement.authority;
  assert.equal(claim.network_hex, settlement.network_hex);
  assert.equal(claim.authority, authority);
  assert.equal(claim.public_key_hex, settlement.public_key_hex);
  const inspect = accountId => {
    const [, bytes] = _parseCanonicalAccountAddress(accountId, networkPrefix, runtime);
    return inspectToriiAccountIdentityViaNativeTransport({ accountId, networkId, baseUrl },
      async ({ body }) => ({
        ...JSON.parse(body), account_id_hex: "0x" + Buffer.from(bytes).toString("hex"),
        kind: "single_key", curve_id: 2, algorithm: "ml-dsa", controller: { status: "absent" },
      }));
  };
  assert.equal(claim.policy_hex, settlement.policy_hex);
  assert.equal(claim.session_id, settlement.session_id);
  const policyBytes = Buffer.from(settlement.policy_hex, "hex");
  const read = (entry, previous, changes) => native.verifyNativeStockFinalityV1({
    networkId, networkPrefix, sessionId: settlement.session_id, policyBytes,
    evidenceBytes: Buffer.from(entry.evidence_hex, "hex"), previous, ...changes,
  });
  const initial = read(settlement);
  assert.equal(initial.position.digestHex, settlement.digest_hex);
  assert.equal(initial.position.height, "2");
  const paid = read(claim, initial.position);
  assert.equal(paid.position.digestHex, claim.digest_hex);
  assert.equal(paid.position.height, "3");
  assert.throws(() => read(settlement, paid.position));
  assert.throws(() => read(claim, { height: "2", digestHex: "00".repeat(48) }));
  assert.throws(() => read(claim, initial.position, { evidenceBytes: Buffer.from(claim.record_hex, "hex") }));
  assert.throws(() => read(claim, initial.position, { policyBytes: policyBytes.subarray(1) }));
  assert.throws(() => read(claim, initial.position, { evidenceBytes: Buffer.from(claim.evidence_hex + "00", "hex") }));
  let tip = initial.position;
  const unpaid = native.verifyNativeStockClaimV1({
    sessionRecordBytes: paid.sessionRecordBytes, networkPrefix, slot: 0,
  });
  assert.equal(unpaid.award, "6");
  assert.equal(unpaid.remaining, unpaid.award);
  const pins = {
    networkId, networkPrefix, authority, baseUrl, sessionId: unpaid.session_id, maxFee: "1",
    signingPublicKey: Buffer.from(settlement.public_key_hex, "hex"),
    nativeIdentity: await inspect(authority), xorAssetDefinition: unpaid.asset_definition,
  };
  const reviewed = [];
  for (const entry of [settlement, claim]) {
    const bytes = Buffer.from(entry.payload_hex, "hex");
    const wallet = {
      isCurrent: () => true,
      readFinalizedSession: () => {
        const source = read(entry, tip);
        assert.equal(Buffer.from(source.sessionRecordBytes).toString("hex"), entry.record_hex);
        tip = source.position;
        return source.sessionRecordBytes;
      },
      verifyClaim: native.verifyNativeStockClaimV1,
      verifySettlement: native.verifyNativeStockSettlementV1,
      confirm(review) {
        reviewed.push(review);
        assert.equal(review.payloadHashHex, Buffer.from(binding.transactionPayloadSigningHash(bytes)).toString("hex"));
        return true;
      },
      // Reuse only the public fixture signature on this exact prehash.
      signTransactionHash: () => Buffer.from(entry.signature_hex, "hex"),
    };
    const approved = entry === settlement
      ? await approveStockSettlementV1(bytes, pins, wallet)
      : await approveStockClaimV1(bytes, {
        ...pins, amount: unpaid.remaining, owner: unpaid.owner, slot: 0, revision: unpaid.revision,
        payoutIdentity: await inspect(unpaid.owner),
      }, wallet);
    assert.equal(Buffer.from(approved.signedTransaction).toString("hex"), entry.signed_hex);
    assert.equal(approved.hashHex, entry.hash_hex);
    assert.equal(browserSignedTransactionHashHex(approved.signedTransaction, networkPrefix), entry.hash_hex);
    assert.equal(Buffer.from(binding.hashSignedTransaction(approved.signedTransaction)).toString("hex"), entry.hash_hex);
  }
  // Cross the durable position inside a single page. The same valid prefix
  // presented against a conflicting digest must fail without advancing.
  const createHistory = previous => native.createNativeStockHistoryV1({
    networkId, networkPrefix, policyBytes, previous,
  });
  const whole = native.splitNativeStockEvidenceV1(Buffer.from(executionHex, "hex"), 256);
  assert.equal(whole.pages.length, 1);
  const complete = { pageBytes: whole.pages[0], through: "4" };
  const divergent = createHistory({ ...initial.position, digestHex: "00".repeat(48) });
  assert.throws(() => divergent.advance(complete));
  assert.equal(divergent.height, "0");
  const restored = createHistory(initial.position);
  assert.throws(() => restored.advance({ ...complete, through: "3" }));
  assert.equal(restored.height, "0");
  assert.equal(restored.advance(complete), "4");
  const reader = createHistory(initial.position);
  for (const [entry, previous, resultHex, height] of [
    [settlement, initial.position, claim.evidence_hex, "3"],
    [claim, paid.position, executionHex, "4"],
  ]) {
    const receipt = {
      networkId, networkPrefix, policyBytes, sessionId: entry.session_id,
      approvedEvidenceBytes: Buffer.from(entry.evidence_hex, "hex"), previous,
      evidenceBytes: Buffer.from(resultHex, "hex"), transactionHashHex: entry.hash_hex,
    };
    const expected = native.verifyNativeStockReceiptV1(receipt);
    assert.equal(expected.position.height, height);
    const before = native.splitNativeStockEvidenceV1(receipt.approvedEvidenceBytes, 1);
    const after = native.splitNativeStockEvidenceV1(receipt.evidenceBytes, 1);
    const sessionId = entry.session_id;
    const row = { observationBytes: before.observationBytes, sessionId };
    const payment = {
      observationBytes: after.observationBytes, sessionId,
      transactionHashHex: entry.hash_hex, opening: false,
    };
    while (reader.height !== before.height) {
      const pageBytes = before.pages[Number(reader.height)];
      reader.advance({ pageBytes, through: before.height });
      if (reader.height === "1") assert.throws(() => reader.review(row));
    }
    assert.deepEqual(reader.review(row).position, previous);
    const next = { pageBytes: after.pages.at(-1), through: height };
    const cleared = reader.fork();
    cleared.clearReview();
    cleared.advance(next);
    assert.throws(() => cleared.receipt(payment));
    assert.equal(reader.height, previous.height);
    assert.throws(() => reader.advance({ ...next, pageBytes: before.pages.at(-1) }));
    assert.equal(reader.advance(next), height);
    assert.throws(() => reader.receipt({ ...payment, observationBytes: before.observationBytes }));
    assert.throws(() => reader.receipt({
      ...payment, transactionHashHex: entry === claim ? settlement.hash_hex : claim.hash_hex,
    }));
    assert.deepEqual(reader.receipt(payment), expected);
    assert.throws(() => reader.receipt(payment));
    if (entry === claim) {
      assert.deepEqual(restored.review({ observationBytes: whole.observationBytes, sessionId }), expected);
    }
    assert.throws(() => native.verifyNativeStockReceiptV1({
      ...receipt, transactionHashHex: entry === claim ? settlement.hash_hex : claim.hash_hex,
    }));
  }
  assert.deepEqual(reviewed.map(item => item.operation), ["SettleStockSessionV1", "ClaimGamePayoutV1"]);
  assert.equal(reviewed[0].entrants[0].account, reviewed[1].owner);
  assert.equal(reviewed[0].entrants[0].amount, reviewed[1].amount);
  assert.ok(reviewed[0].entrants.every(item => item.account !== authority));
  return { settlement: settlement.hash_hex, claim: claim.hash_hex };
}
