// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0
// Mandatory actual-addon positive controls. Genuine fixture QCs certify synthetic
// execution; these tests do not establish node execution or network qualification.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { lstatSync, readFileSync, realpathSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { isAbsolute, join } from "node:path";
import test from "node:test";
import { getNativeBinding } from "../src/native.js";
import { NativePaymentReceiptVerifier, NativePaymentVerificationError, PaymentInbox,
  VerifiedPaymentReceipt, VerifiedPaymentReturn, NativePaymentReturnVerificationError } from "../src/nativePayment.js";

assert.ok(getNativeBinding(), "an authenticated current native artifact is mandatory");
const path = process.env.IROHA_PAYMENT_SDK_FIXTURE_OUTPUT;
const digest = process.env.IROHA_PAYMENT_SDK_FIXTURE_SHA256;
assert.ok(path && isAbsolute(path) && realpathSync(path) === path,
  "the current Rust boundary fixture must be an explicit canonical file");
assert.match(digest ?? "", /^[0-9a-f]{64}$/, "an exact current fixture digest is mandatory");
const metadata = lstatSync(path);
assert.ok(metadata.isFile() && metadata.nlink === 1 && metadata.size > 0 && metadata.size <= 128 * 1024 * 1024);
const encoded = readFileSync(path);
assert.equal(createHash("sha256").update(encoded).digest("hex"), digest);
const fixture = JSON.parse(encoded);
assert.equal(fixture.schema, "iroha.payment-sdk-boundary.v1");
assert.equal(fixture.scope, "genuine QCs over synthetic execution; no network qualification");
assert.equal(fixture.discriminant, 753);
const capacity = { accountChainDiscriminant: fixture.discriminant, allocationBudgetBytes: 128 * 1024 * 1024 };
function wire(hex) {
  assert.match(hex, /^(?:[0-9a-f]{2})+$/);
  return Buffer.from(hex, "hex");
}
function open(row, expectedIntent = row.intent_json, expectedTransactionHash) {
  return NativePaymentReceiptVerifier.open(wire(row.genesis_hex), row.pins_json, expectedIntent,
    { ...capacity, expectedTransactionHash });
}
async function advance(receiver, row) {
  for (const proof of row.proofs_hex) await receiver.verifyNext(wire(proof));
}
async function receipt(row) {
  const receiver = open(row);
  await advance(receiver, row);
  return receiver.receipt(wire(row.evidence_hex));
}

test("actual addon authenticates success and reopens exactly one customer credit", async () => {
  const row = fixture.applied;
  const verified = await receipt(row);
  assert.ok(verified instanceof VerifiedPaymentReceipt);
  assert.equal(verified.transactionHash, fixture.original_transaction);
  assert.deepEqual(verified.evidenceNorito(), wire(row.evidence_hex));
  assert.equal(verified.feeJson, null);
  const root = mkdtempSync(join(tmpdir(), "iroha-native-positive-inbox-"));
  try {
    const location = join(root, "inbox");
    let inbox = PaymentInbox.open(location, { accountChainDiscriminant: capacity.accountChainDiscriminant });
    assert.equal(inbox.credit(verified, "customer", row.destination), "recorded");
    const notification = inbox.pendingNotificationNorito(verified, "customer", row.destination);
    assert.ok(notification.length > 0);
    inbox = PaymentInbox.open(location, { accountChainDiscriminant: capacity.accountChainDiscriminant });
    assert.equal(inbox.credit(verified, "customer", row.destination), "already_recorded_notification_pending");
    assert.deepEqual(inbox.pendingNotificationNorito(verified, "customer", row.destination), notification);
    assert.throws(() => inbox.credit(verified, "different-customer", row.destination));
    inbox.acknowledgeNotification(verified, "customer", row.destination);
    const reopened = PaymentInbox.open(location, { accountChainDiscriminant: capacity.accountChainDiscriminant });
    assert.equal(reopened.credit(verified, "customer", row.destination), "already_recorded_notification_acknowledged");
    assert.equal(reopened.pendingNotificationNorito(verified, "customer", row.destination), null);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test("actual addon rejects included rejection, substituted terms, transaction and finality", async () => {
  for (const [row, expected, transaction] of [
    [fixture.rejected, fixture.rejected.intent_json, undefined],
    [fixture.applied, fixture.reverse.intent_json, undefined],
    [fixture.applied, fixture.applied.intent_json, fixture.reverse_transaction],
  ]) {
    const receiver = open(row, expected, transaction);
    await advance(receiver, row);
    await assert.rejects(receiver.receipt(wire(row.evidence_hex)), NativePaymentVerificationError);
  }
  const receiver = open(fixture.applied);
  const proof = wire(fixture.applied.proofs_hex[0]);
  proof[proof.length - 1] ^= 1;
  await assert.rejects(receiver.verifyNext(proof), NativePaymentVerificationError);
  // A refused input does not advance the verifier; the original prefix still authenticates.
  await advance(receiver, fixture.applied);
  assert.equal((await receiver.receipt(wire(fixture.applied.evidence_hex))).transactionHash, fixture.original_transaction);
});

test("actual addon links separately verified reverse success without changing the original", async () => {
  const original = await receipt(fixture.applied);
  const reverse = await receipt(fixture.reverse);
  const before = original.settlementJson;
  const linked = VerifiedPaymentReturn.verify(original, reverse, fixture.expiry, fixture.fee_json);
  assert.equal(linked.original.transactionHash, fixture.original_transaction);
  assert.equal(linked.reverse.transactionHash, fixture.reverse_transaction);
  assert.equal(linked.original.settlementJson, before);
  assert.equal(linked.linkJson, fixture.link_json);
  assert.throws(() => VerifiedPaymentReturn.verify(original, reverse, "101", fixture.fee_json), NativePaymentReturnVerificationError);
  assert.equal(original.settlementJson, before);
});
