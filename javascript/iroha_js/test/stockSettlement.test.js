// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import test from "node:test";
import { verify } from "../src/crypto.browser.js";
import { buildGameInstructionV1 } from "../src/game.js";
import { inspectToriiAccountIdentityViaNativeTransport } from "../src/nativeAccountInspection.js";
import { browserSignedTransactionHashHex, browserTransactionPayloadHashHex } from "../src/transactionCodec.js";
import {
  approveStockSettlementInWalletV1, approveStockSettlementV1, reviewStockSettlementV1,
} from "../src/stockSettlement.js";
import { accounts, addresses, fixture, hash, identity, publicKey, sessionId, sponsorProgram } from "./helpers/stockWallet.js";

const { networkId, networkPrefix, baseUrl } = identity;

test("the renderer entrypoint refuses a missing trusted UI and ignores caller-supplied confirmation", async () => {
  const f = fixture();
  await assert.rejects(approveStockSettlementInWalletV1(f.payload(), f.pins, f.wallet), /not approved/);
  assert.deepEqual(f.calls, ["read", "verify"]);
  const controller = new AbortController();
  controller.abort();
  await assert.rejects(approveStockSettlementInWalletV1(f.payload(), f.pins, {
    ...f.wallet, signal: controller.signal,
  }), /changed/);
  assert.deepEqual(f.calls, ["read", "verify"]);
});

test("an ML-DSA-65 account outside the roster can approve the exact result and fee", async () => {
  const f = fixture();
  const payload = f.payload();
  const { review, signature, signedTransaction, hashHex } = await approveStockSettlementV1(payload, f.pins, f.wallet);
  assert.deepEqual(f.calls, ["read", "verify", "confirm", "read", "sign", "read"]);
  assert.equal(review.payloadHashHex, browserTransactionPayloadHashHex(payload, networkPrefix));
  assert.equal(review.revision, f.receipt.revision);
  assert.equal(review.pool, "0.03");
  assert.equal(review.terminalTick, 4);
  assert.equal(review.acceptedThroughTick, 8100);
  assert.ok(!review.entrants.some(row => row.account === identity.authority));
  assert.deepEqual(review.entrants.map(row => [row.slot, row.winner, row.amount]),
    [[0, true, "0.02"], [1, false, "0"], [2, true, "0.01"]]);
  assert.ok(verify(Buffer.from(review.payloadHashHex, "hex"), signature, publicKey, { algorithm: "ml-dsa" }));
  assert.equal(hashHex, browserSignedTransactionHashHex(signedTransaction, networkPrefix));
});

test("review without approval handles refunds and no-payout games without signing", async () => {
  const f = fixture({ winners: [], amounts: ["0.01", "0.01", "0.01"] });
  const refund = await reviewStockSettlementV1(f.payload(), f.pins, f.wallet);
  assert.ok(refund.refund);
  assert.equal(refund.payoutPolicy, "equal_winners_or_refund");
  assert.deepEqual(refund.entrants.map(e => e.amount), ["0.01", "0.01", "0.01"]);
  f.receipt.payout_policy = "no_payout";
  f.receipt.payout_scale = 0;
  f.receipt.liability = f.receipt.stake = "0";
  for (const entry of f.receipt.entrants) entry.amount = "0";
  const free = await reviewStockSettlementV1(f.payload(), f.pins, f.wallet);
  assert.equal(free.refund, false);
  assert.equal(free.pool, "0");
  assert.ok(!f.calls.includes("confirm") && !f.calls.includes("sign"));
});

test("rejects a valid classical account, altered signing key or unpinned identity", async () => {
  const ed = addresses[0];
  const authority = ed.encodings.i105.string;
  const nativeIdentity = await inspectToriiAccountIdentityViaNativeTransport(
    { accountId: authority, networkId, baseUrl }, async ({ body }) => ({
      ...JSON.parse(body), account_id_hex: ed.encodings.canonical_hex,
      kind: "single_key", curve_id: 1, algorithm: "ed25519", controller: { status: "absent" },
    }),
  );
  const classical = fixture({ signer: { ...identity, authority, nativeIdentity } });
  classical.pins.signingPublicKey = Buffer.from(ed.controller.public_key_hex, "hex");
  await assert.rejects(approveStockSettlementV1(classical.payload(), classical.pins, classical.wallet), /ML-DSA-65/);
  assert.deepEqual(classical.calls, []);
  const f = fixture();
  const payload = f.payload();
  for (const overrides of [
    { signingPublicKey: Buffer.alloc(1952, 10) }, { authority }, { baseUrl: "https://wrong.example" },
    { nativeIdentity: { ...identity.nativeIdentity } }, { sessionId: hash(15) },
    { xorAssetDefinition: "6TEAJqbb8oEPmLncoNiMRbLEK6tw" }, { maxFee: "0.1" },
  ]) await assert.rejects(approveStockSettlementV1(payload, { ...f.pins, ...overrides }, f.wallet));
  assert.deepEqual(f.calls, []);
});

test("a sponsor pays for settlement only when the wallet selected that exact program", async () => {
  const f = fixture();
  const { sponsorIdentity, programId } = sponsorProgram;
  const feeSponsor = { programId, programRevision: "2" };
  const feePayment = { ...f.feePayment, payer: "sponsor", ...feeSponsor };
  const review = await reviewStockSettlementV1(f.payload({ feePayment, sponsorIdentity }), { ...f.pins, sponsorIdentity, feeSponsor }, f.wallet);
  assert.deepEqual(review.feeSponsor, feeSponsor);
  assert.equal(review.maxFee, f.pins.maxFee);
  assert.equal(Object.hasOwn(await reviewStockSettlementV1(f.payload(), f.pins, f.wallet), "feeSponsor"), false);

  const refused = fixture();
  for (const [payment, selected] of [
    [feePayment, undefined], [f.feePayment, feeSponsor],
    [feePayment, { ...feeSponsor, programRevision: "3" }],
    [{ ...feePayment, chargeLimits: [{ ...feePayment.chargeLimits[0], maxAmount: "0.26" }] }, feeSponsor],
  ]) {
    await assert.rejects(approveStockSettlementV1(refused.payload({ feePayment: payment, sponsorIdentity }),
      { ...refused.pins, sponsorIdentity, ...(selected && { feeSponsor: selected }) }, refused.wallet));
  }
  // An uninspected sponsor cannot be encoded in a browser.
  assert.throws(() => refused.payload({ feePayment }), /sponsor is not a/);
  assert.throws(() => refused.payload({ feePayment, sponsorIdentity: { ...sponsorIdentity } }), /native inspection failed/);
  assert.deepEqual(refused.calls, []);
});

test("rejects mixed instructions, fee changes, extra fields, oversized, invalid and stale transactions", async () => {
  const f = fixture();
  const [first] = f.feePayment.chargeLimits;
  const drafts = [
    { instructions: [f.instruction(), f.instruction()] },
    { instructions: [buildGameInstructionV1("SettleGameSessionV1", f.settlement)] },
    { instructions: [buildGameInstructionV1("StartGameSessionV1", { session_id: sessionId })] },
    { feePayment: { ...f.feePayment, gasLimit: 100 } },
    { feePayment: { ...f.feePayment, chargeLimits: [first, { ...first, kind: "pipelineGas" }] } },
    { feePayment: { ...f.feePayment, chargeLimits: [{ ...first, maxAmount: "0.26" }] } },
    { metadata: { extra: "1" } }, { nonce: 1 }, { ttlMs: 120_001 },
    { creationTimeMs: Date.now() + 600_000 }, { creationTimeMs: 1 },
  ];
  for (const overrides of drafts) {
    const payload = f.payload(overrides);
    await assert.rejects(approveStockSettlementV1(payload, f.pins, f.wallet));
  }
  const payload = f.payload();
  for (const malformed of [Buffer.concat([payload, Buffer.of(0)]), payload.subarray(1), Buffer.alloc(523_817)]) {
    await assert.rejects(approveStockSettlementV1(malformed, f.pins, f.wallet));
  }
  assert.deepEqual(f.calls, []);
});

test("pins every Stock statement, the source and exact terminal result before consent", async () => {
  for (const change of [
    settlement => { settlement.proof.profile_id = hash(15); },
    settlement => { settlement.proof.statement.session_id = hash(17); },
    settlement => { settlement.proof.statement.network_id = hash(21); },
    settlement => { settlement.proof.proof_bytes[5] ^= 1; },
    settlement => { settlement.outcome.result.push(12); },
  ]) {
    const f = fixture();
    change(f.settlement);
    await assert.rejects(approveStockSettlementV1(f.payload(), f.pins, f.wallet));
    assert.ok(!f.calls.includes("verify") && !f.calls.includes("confirm"));
  }
  const f = fixture();
  const payload = f.payload();
  for (const changed of [
    { verified: false }, { application_id: hash(13) }, { source_digest_hex: "a".repeat(96) },
    { profile_id: hash(17) }, { transcript_root: hash(19) }, { manifest_hash: hash(21) },
    { roster_hash: hash(23) }, { dispute_root: hash(25) }, { outcome_hash: hash(27) },
    { winner_slots: [2] }, { next_tick: 3 }, { next_tick: 8099 }, { revision: 9 }, { revision: "0" },
    { asset_definition: "other" },
    { liability: "0.04" }, { payout_policy: "no_payout" }, { payout_scale: 1 },
    { entrants: [] }, { entrants: [f.receipt.entrants[0]] }, { unexpected: 1 },
    { entrants: f.receipt.entrants.map(row => ({ ...row, amount: "0.01" })) },
    { entrants: f.receipt.entrants.map(row => ({ ...row, account: accounts[0] })) },
  ]) {
    const wallet = { ...f.wallet, verifySettlement: () => ({ ...f.receipt, ...changed }) };
    await assert.rejects(approveStockSettlementV1(payload, f.pins, wallet));
  }
  for (const failure of [
    { verifySettlement: () => true }, { verifySettlement: undefined },
    { verifySettlement: () => { throw new Error("native proof failed"); } },
    { readFinalizedSession: undefined }, { readFinalizedSession: () => Buffer.alloc(0) },
  ]) await assert.rejects(approveStockSettlementV1(payload, f.pins, { ...f.wallet, ...failure }));
  assert.ok(!f.calls.includes("confirm") && !f.calls.includes("sign"));
});

test("an explicit prompt is mandatory and state changes invalidate the reviewed request", async () => {
  for (const change of ["cancel", "nonboolean", "payload", "record", "account", "expired"]) {
    const f = fixture();
    const payload = f.payload();
    let current = true;
    f.wallet.isCurrent = () => current;
    f.wallet.confirm = async () => {
      if (change === "cancel") return false;
      if (change === "nonboolean") return "yes";
      if (change === "payload") payload[0] ^= 1;
      if (change === "record") f.record[0] ^= 1;
      if (change === "account") current = false;
      if (change === "expired") Date.now = () => f.creationTimeMs + 120_000;
      return true;
    };
    const now = Date.now;
    try {
      await assert.rejects(approveStockSettlementV1(payload, f.pins, f.wallet));
    } finally {
      Date.now = now;
    }
    assert.ok(!f.calls.includes("sign"));
  }
});

test("withholds invalid signatures and responses after signer or source changes", async () => {
  for (const change of ["hash", "signature", "source", "account"]) {
    const f = fixture();
    let current = true;
    const signTransactionHash = f.wallet.signTransactionHash;
    f.wallet.isCurrent = () => current;
    f.wallet.signTransactionHash = async request => {
      if (change === "hash") request.payloadHash[0] ^= 1;
      const signature = await signTransactionHash(request);
      if (change === "signature") signature[0] ^= 1;
      if (change === "source") f.record[0] ^= 1;
      if (change === "account") current = false;
      return signature;
    };
    await assert.rejects(approveStockSettlementV1(f.payload(), f.pins, f.wallet));
    assert.equal(f.calls.filter(name => name === "sign").length, 1);
  }
});
