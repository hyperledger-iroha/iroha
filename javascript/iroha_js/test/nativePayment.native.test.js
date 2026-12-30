// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0
// Mandatory raw N-API boundary controls. This suite never substitutes a mock binding
// or skips unavailable artifacts. Cryptographic/network payment qualification is separate.
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { getNativeBinding } from "../src/native.js";
import { NativePaymentOperation, PaymentInbox, VerifiedPaymentReceipt, VerifiedPaymentReturn, NativePaymentVerificationError, NativePaymentReturnVerificationError } from "../src/nativePayment.js";

const binding = getNativeBinding();
assert.ok(binding, "an authenticated same-revision native artifact is mandatory");
for (const name of ["openPaymentInboxV1", "nativePaymentWorkflowIdV1", "nativePaymentCreateV1",
  "nativePaymentCallWaitV1", "nativePaymentCallCancelV1", "nativePaymentOutcomeReceiptV1",
  "nativePaymentReceiptEvidenceNoritoV1", "nativePaymentInboxCreditV1", "openNativePaymentSessionV1",
  "openNativePaymentReceiptVerifierV1", "nativePaymentReceiverVerifyNextV1",
  "nativePaymentReceiverReceiptV1", "nativePaymentReceiverOutcomeReceiptV1",
  "nativePaymentFullReturnCreateV1", "nativePaymentReturnTermsJsonV1", "nativePaymentOutcomeLinkedReturnV1",
  "nativePaymentFullReturnVerifyV1", "nativePaymentLinkedReturnOriginalV1", "nativePaymentLinkedReturnReverseV1", "nativePaymentLinkedReturnLinkJsonV1"]) {
  assert.equal(typeof binding[name], "function", `missing native workflow export: ${name}`);
}

function withInbox(run) {
  const root = mkdtempSync(join(tmpdir(), "iroha-native-payment-boundary-"));
  try {
    return run(
      binding.openPaymentInboxV1(join(root, "inbox"), 753),
      PaymentInbox.open(join(root, "wrapped"), { accountChainDiscriminant: 753 }),
    );
  }
  finally { rmSync(root, { recursive: true, force: true }); }
}

test("raw native handles reject other owner types, ordinary objects, and forged prototypes", () => {
  withInbox((inbox, wrapped) => {
    // Installing an opaque N-API External as a prototype crashes V8 on Node 26.
    // A proxy can report it safely. Use real inheritance for the JS objects.
    const spoofed = new Proxy({}, { getPrototypeOf: () => inbox });
    assert.equal(Object.getPrototypeOf(spoofed), inbox);
    const forged = Object.create(wrapped);
    assert.throws(() => forged.credit(null, "customer", "destination"), /payment inbox must come from its native factory/);
    const inheritedHandle = Object.create(Object.freeze({ handle: inbox }));
    for (const wrong of [inbox, {}, Object.create(null), spoofed, wrapped, forged, inheritedHandle, new Uint8Array([1])]) {
      for (const operation of [
        () => binding.nativePaymentFullReturnCreateV1(wrong, wrong, "100", "{}"),
        () => binding.nativePaymentReturnTermsJsonV1(wrong),
        () => binding.nativePaymentOutcomeLinkedReturnV1(wrong),
        () => binding.nativePaymentFullReturnVerifyV1(wrong, wrong, "100", "{}"),
        () => binding.nativePaymentLinkedReturnOriginalV1(wrong),
        () => binding.nativePaymentLinkedReturnReverseV1(wrong),
        () => binding.nativePaymentLinkedReturnLinkJsonV1(wrong),
        () => binding.nativePaymentWorkflowIdV1(wrong),
        () => binding.nativePaymentCreateV1(wrong, "{}", "{}"),
        () => binding.nativePaymentCallCancelV1(wrong),
        () => binding.nativePaymentCallWaitV1(wrong),
        () => binding.nativePaymentOutcomeReceiptV1(wrong),
        () => binding.nativePaymentReceiptEvidenceNoritoV1(wrong),
        () => binding.nativePaymentReceiverVerifyNextV1(wrong, new Uint8Array([1])),
        () => binding.nativePaymentReceiverReceiptV1(wrong, new Uint8Array([1])),
        () => binding.nativePaymentReceiverOutcomeReceiptV1(wrong),
        () => binding.nativePaymentInboxCreditV1(inbox, wrong, "customer", "destination"),
      ]) assert.throws(operation, /external|wrapped object|argument|object/i);
    }
    // An inbox remains an inbox after all failed extractions; failure never grants
    // a receipt or invokes a method against a cast pointer of the wrong owner type.
    assert.throws(() => binding.nativePaymentInboxCreditV1(inbox, inbox, "customer", "destination"), /external|wrapped object/i);
  });
});

test("constructors and function rebinding cannot mint payment capabilities", () => {
  for (const name of ["JsNativePaymentSessionV1", "JsNativePaymentOperationV1", "JsNativePaymentCallV1",
    "JsNativePaymentOutcomeV1", "JsVerifiedPaymentReceiptV1", "JsPaymentInboxV1", "JsNativePaymentReceiptVerifierV1",
    "JsNativePaymentReceiverOutcomeV1", "JsVerifiedPaymentReturnV1"]) assert.equal(binding[name], undefined);
  assert.throws(() => new VerifiedPaymentReturn(), /native return verification/);
  assert.throws(() => new NativePaymentReturnVerificationError(), /original native attempt/);
  assert.throws(() => new VerifiedPaymentReceipt(), /native execution verification/);
  assert.throws(() => new NativePaymentOperation(), /native session/);
  assert.throws(() => new NativePaymentVerificationError(), /original native attempt/);
  assert.throws(() => Reflect.construct(binding.nativePaymentReceiptEvidenceNoritoV1, [{}]));
  assert.throws(() => binding.nativePaymentReceiptEvidenceNoritoV1.call({}, {}));
});

function options(privateKey) {
  return { networkId: "independent-network", chainId: "test", authority: "independent-authority",
    accountChainDiscriminant: 753, toriiUrl: "http://127.0.0.1:1/", signingAlgorithm: "ed25519",
    privateKey, apiToken: "runtime-only-api-sentinel", journals: "/unused/journals",
    finalityCheckpoints: "/unused/checkpoints", finalityKey: new Uint8Array(32).fill(79), retainedDecisions: 3 };
}

test("raw byte extraction rejects actual shared backing before any native slice", () => {
  const shared = new Uint8Array(new SharedArrayBuffer(32));
  Object.defineProperty(shared, "buffer", { value: new ArrayBuffer(32) });
  Object.defineProperty(shared, "length", { value: 1 });
  for (const run of [
    () => binding.openNativePaymentSessionV1({ ...options(new Uint8Array(32)), finalityKey: shared }, new Uint8Array([1]), "{}"),
    () => binding.openNativePaymentSessionV1(options(shared), new Uint8Array([1]), "{}"),
    () => binding.openNativePaymentSessionV1(options(new Uint8Array(32)), shared, "{}"),
    () => binding.openNativePaymentReceiptVerifierV1(shared, "{}", "{}", undefined, 753, 4096),
  ]) assert.throws(run, error => {
    assert.match(error.message, /SharedArrayBuffer/);
    assert.equal(error.message.includes("runtime-only-api-sentinel"), false);
    return true;
  });
  // All proof/evidence inputs use the same PaymentInputBytes extraction owner.
  // Positive receiver handles and worker/GC coverage additionally need the genuine
  // signed-genesis/receipt integration fixture; no fake handle is accepted here.
});

test("raw snapshot length and backing checks ignore overridden JavaScript properties", () => {
  let reads = 0;
  const input = new Uint8Array(8 * 1024 * 1024 + 1);
  Object.defineProperty(input, "length", { get() { reads += 1; return 1; } });
  Object.defineProperty(input, "buffer", { get() { reads += 1; return new ArrayBuffer(1); } });
  assert.throws(() => binding.openNativePaymentReceiptVerifierV1(input, "{}", "{}", undefined, 753, 4096), /bounded byte snapshot/);
  assert.equal(reads, 0);
  const detached = new Uint8Array(8);
  structuredClone(detached.buffer, { transfer: [detached.buffer] });
  assert.throws(() => binding.openNativePaymentReceiptVerifierV1(detached, "{}", "{}", undefined, 753, 4096));
});
