// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import test from "node:test";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { browserSignedTransactionHashHex, browserTransactionPayloadHashHex } from "../src/transactionCodec.js";
import { createStockNativeBridgeV1 } from "../src/stockSettlementNative.js";
import {
  approveStockClaimV1, approveStockSettlementV1, reviewStockClaimV1,
} from "../src/stockSettlement.js";
import { claimFixture, fixture, hash, identity } from "./helpers/stockWallet.js";

test("any ML-DSA-65 payer can send a verified remaining claim only to its owner", async () => {
  const f = await claimFixture();
  const bytes = f.payload();
  const { review, signedTransaction, hashHex } = await approveStockClaimV1(bytes, f.pins, f.wallet);
  assert.equal(review.operation, "ClaimGamePayoutV1");
  assert.notEqual(review.authority, review.owner);
  assert.equal(review.owner, f.receipt.owner);
  assert.equal(review.terminalHeight, "12345");
  assert.equal(review.award, "0.05");
  assert.equal(review.amount, "0.03");
  assert.equal(review.slot, 1);
  assert.equal(review.revision, "18446744073709551600");
  assert.equal(review.payloadHashHex, browserTransactionPayloadHashHex(bytes, identity.networkPrefix));
  assert.equal(hashHex, browserSignedTransactionHashHex(signedTransaction, identity.networkPrefix));
  assert.deepEqual(f.calls, ["read", "claim", "confirm", "read", "sign", "read"]);
});

test("claim review and settlement review cannot authorize one another", async () => {
  const f = await claimFixture();
  const other = fixture();
  await assert.rejects(approveStockClaimV1(other.payload(), f.pins, f.wallet));
  await assert.rejects(approveStockSettlementV1(f.payload(), other.pins, other.wallet));
  await assert.rejects(approveStockClaimV1(f.payload(), f.pins, other.wallet), /verifier/);
  assert.deepEqual(f.calls, []);
  assert.deepEqual(other.calls, []);
});

test("claim pins the owner, amount, session, fee, slot and precise unpaid revision", async () => {
  const f = await claimFixture();
  const bytes = f.payload();
  for (const changed of [
    { payoutIdentity: undefined }, { owner: identity.authority }, { slot: 0 }, { amount: "0.02" },
    { sessionId: hash(13) }, { maxFee: "1" }, { revision: "18446744073709551601" }, { revision: 1 },
  ]) await assert.rejects(approveStockClaimV1(bytes, { ...f.pins, ...changed }, f.wallet));
  for (const changes of [{ slot: 0 }, { amount: "0.02" }, { session_id: hash(19) }]) {
    await assert.rejects(approveStockClaimV1(f.payload(changes), f.pins, f.wallet));
  }
  // Even an internally consistent lower amount is not the full unpaid claim.
  await assert.rejects(approveStockClaimV1(
    f.payload({ amount: "0.02" }), { ...f.pins, amount: "0.02" }, f.wallet,
  ), /balance/);
  for (const changed of [
    { verified: false }, { session_id: hash(29) }, { application_id: hash(31) },
    { network_id: hash(33) }, { profile_id: hash(35) }, { source_digest_hex: "a".repeat(96) },
    { terminal_height: "0" }, { slot: 0 }, { remaining: "0" }, { owner: identity.authority },
    { award: "0.02" }, { liability: "0.02" }, { payout_scale: 1 }, { payout_scale: 29 },
    { asset_definition: "other" }, { remaining: "0.030" }, { extra: true },
  ]) {
    await assert.rejects(approveStockClaimV1(bytes, f.pins, {
      ...f.wallet, verifyClaim: () => ({ ...f.receipt, ...changed }),
    }));
  }
  assert.ok(!f.calls.includes("confirm") && !f.calls.includes("sign"));
});

test("an updated settled source or a refusal prevents any claim signature", async () => {
  const f = await claimFixture();
  const bytes = f.payload();
  await assert.rejects(approveStockClaimV1(bytes, f.pins, {
    ...f.wallet, confirm: () => false,
  }), /not approved/);
  await assert.rejects(approveStockClaimV1(bytes, f.pins, {
    ...f.wallet, confirm: () => { f.record[0] ^= 1; return true; },
  }), /changed/);
  assert.ok(!f.calls.includes("sign"));
});

test("claim native adapter passes original session bytes and exact slot to the bound host", async () => {
  const f = await claimFixture();
  const sdk = createStockNativeBridgeV1(createNativeRuntime({
    verifyStockClaimV1(bytes, slot, networkPrefix) {
      assert.deepEqual(Uint8Array.from(bytes), f.record);
      assert.equal(slot, f.pins.slot);
      assert.equal(networkPrefix, identity.networkPrefix);
      return JSON.stringify(f.receipt);
    },
  }));
  const review = await reviewStockClaimV1(f.payload(), f.pins, {
    ...f.wallet, verifyClaim: sdk.verifyNativeStockClaimV1,
  });
  assert.equal(review.owner, f.receipt.owner);
  for (const slot of [undefined, "1", -1, 8, 0.5]) {
    assert.throws(() => sdk.verifyNativeStockClaimV1({
      sessionRecordBytes: f.record, slot, networkPrefix: identity.networkPrefix,
    }), /slot/);
  }
});
