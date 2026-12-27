// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0
// Facade delegation/capability tests. Native cryptographic and custody tests live in Rust.
import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import * as production from "../src/nativePayment.js";
import { followAbortSignal, followAbortSignals } from "../src/pipelineTransactionStatus.js";

// Only the isolated test copy imports this mock loader. Production always resolves
// the verified addon. No caller-supplied binding can issue a receipt capability.
const source = await readFile(new URL("../src/nativePayment.js", import.meta.url), "utf8");
const moduleURL = value => `data:text/javascript;base64,${Buffer.from(value).toString("base64")}`;
const loader = moduleURL(`
  export const defaultNativeRuntime = Object.freeze({});
  let binding;
  export function select(selected) { binding = Object.freeze(selected); }
  export function resolveNativeRuntimeBinding(runtime) {
    if (runtime !== defaultNativeRuntime) throw new Error("unexpected runtime");
    return binding;
  }
`);
const { select } = await import(loader);
const {
  NativePaymentSession, NativePaymentOperation, NativePaymentReceiptVerifier,
  NativePaymentVerificationError, VerifiedPaymentReceipt, VerifiedPaymentReturn,
  NativePaymentReturnVerificationError, PaymentInbox,
} = await import(moduleURL(source
  .replace('"./nativeRuntime.js"', JSON.stringify(loader))
  .replace('"./pipelineTransactionStatus.js"', JSON.stringify(new URL("../src/pipelineTransactionStatus.js", import.meta.url).href))
  .replace('"./boundedByteSnapshot.js"', JSON.stringify(new URL("../src/boundedByteSnapshot.js", import.meta.url).href))));

const OPTIONS = {
  networkId: "independent-network", chainId: "payment-test", authority: "independent-authority",
  accountChainDiscriminant: 753, toriiUrl: "http://127.0.0.1:1/", signingAlgorithm: "ed25519",
  privateKey: new Uint8Array(32).fill(41), journals: "/owned/journals", finalityCheckpoints: "/owned/pending",
  finalityKey: new Uint8Array(32).fill(79), retainedDecisions: 3,
};
function fixture({ failure = false, pending = false, receiverFailure = null, linked = false, returnFailure = false } = {}) {
  const calls = [];
  const receipt = Object.freeze({ transactionHash: "original-signed-carrier", settlementJson: '{"principal":"3"}', feeJson: null, evidenceNorito: () => new Uint8Array([7]) });
  const output = { receipt: failure ? null : receipt, carrierJson: '{"status":"completed"}', failureKind: failure ? "observation" : null, failureReason: failure ? "proof_read_budget_exhausted" : null };
  const original = Object.freeze({ ...receipt, transactionHash: "original-before-return" });
  const linkedReceipt = Object.freeze({ original, reverse: receipt, linkJson: '{"original_transaction":"original-before-return"}' });
  output.linkedReturn = linked && !failure ? linkedReceipt : null;
  let reject;
  const operation = {
    workflowId: "a".repeat(64),
    submit(options) { return call("submit", options); },
    resume(options) { return call("resume", options); },
    recover(options) { return call("recover", options); },
  };
  function call(action, options) {
    calls.push({ action, options });
    return {
      cancel() { calls.push({ action: "cancel" }); reject?.(new Error("native observation cancelled")); },
      wait() { calls.push({ action: "wait" }); return pending ? new Promise((_, rejected) => { reject = rejected; }) : Promise.resolve(output); },
    };
  }
  const binding = {
    nativePaymentFullReturnCreateV1(session, value, expiry, fee) { calls.push({ action: "fullReturn", original: value, expiry, fee }); return operation; },
    nativePaymentReturnTermsJsonV1() { return linked ? '{"intent":{},"fee_payment":{},"link":{}}' : null; },
    nativePaymentOutcomeLinkedReturnV1(value) { return value.linkedReturn; },
    nativePaymentFullReturnVerifyV1(value, reverse, expiry, fee) { calls.push({ action: "verifyReturn", original: value, reverse, expiry, fee }); return { linkedReturn: returnFailure ? null : linkedReceipt, failureKind: returnFailure ? "invalid_request" : null, failureReason: returnFailure ? "invalid_request" : null }; },
    nativePaymentLinkedReturnOriginalV1(value) { return value.original; },
    nativePaymentLinkedReturnReverseV1(value) { return value.reverse; },
    nativePaymentLinkedReturnLinkJsonV1(value) { return value.linkJson; },
    nativePaymentCreateV1(session, ...args) { return session.payment(...args); },
    nativePaymentWorkflowIdV1(operation) { return operation.workflowId; },
    nativePaymentSubmitV1(operation, options) { return operation.submit(options); },
    nativePaymentResumeV1(operation, options) { return operation.resume(options); },
    nativePaymentRecoverV1(operation, options) { return operation.recover(options); },
    nativePaymentCallWaitV1(call) { return call.wait(); },
    nativePaymentCallCancelV1(call) { return call.cancel(); },
    nativePaymentOutcomeReceiptV1(outcome) { return outcome.receipt; },
    nativePaymentOutcomeCarrierJsonV1(outcome) { return outcome.carrierJson; },
    nativePaymentOutcomeFailureKindV1(outcome) { return outcome.failureKind; },
    nativePaymentOutcomeFailureReasonV1(outcome) { return outcome.failureReason; },
    nativePaymentReceiptTransactionHashV1(value) { return value.transactionHash; },
    nativePaymentReceiptSettlementJsonV1(value) { return value.settlementJson; },
    nativePaymentReceiptFeeJsonV1(value) { return value.feeJson; },
    nativePaymentReceiptEvidenceNoritoV1(value) { return value.evidenceNorito(); },
    async nativePaymentReceiverVerifyNextV1(verifier, value) { await verifier.verifyNext(value); return { failureKind: receiverFailure, receipt: null }; },
    async nativePaymentReceiverReceiptV1(verifier, value) { const receipt = await verifier.receipt(value); return { failureKind: receiverFailure, receipt: receiverFailure ? null : receipt }; },
    nativePaymentReceiverOutcomeFailureKindV1(outcome) { return outcome.failureKind; },
    nativePaymentReceiverOutcomeReceiptV1(outcome) { return outcome.receipt; },
    nativePaymentInboxCreditV1(inbox, ...args) { return inbox.credit(...args); },
    nativePaymentInboxNotificationV1(inbox, ...args) { return inbox.pendingNotificationNorito(...args); },
    nativePaymentInboxAcknowledgeV1(inbox, ...args) { return inbox.acknowledgeNotification(...args); },
    openNativePaymentSessionV1(options, genesis, pins) {
      calls.push({ action: "open", options, keyAtCall: Buffer.from(options.privateKey), finalityKeyAtCall: Buffer.from(options.finalityKey), genesis: Buffer.from(genesis), pins });
      return { payment(intent, fee) { calls.push({ action: "payment", intent, fee }); return operation; } };
    },
    openNativePaymentReceiptVerifierV1(...args) {
      calls.push({ action: "receiver", args });
      return { async verifyNext(proof) { calls.push({ action: "proof", proof: Buffer.from(proof) }); }, async receipt(evidence) { calls.push({ action: "evidence", evidence: Buffer.from(evidence) }); return receipt; } };
    },
    openPaymentInboxV1(...args) {
      calls.push({ action: "inbox", args });
      return {
        credit(value, customer, destination) { assert.equal(value, receipt); calls.push({ action: "credit", customer, destination }); return "recorded"; },
        pendingNotificationNorito(value) { assert.equal(value, receipt); return new Uint8Array([8]); },
        acknowledgeNotification(value) { assert.equal(value, receipt); calls.push({ action: "acknowledge" }); },
      };
    },
  };
  select(binding);
  return { calls, session: () => NativePaymentSession.open(OPTIONS, new Uint8Array([1]), "{}") };
}

test("the production API never accepts a replacement native runtime", () => {
  const injected = { nativeRuntime: {} };
  assert.throws(() => production.NativePaymentSession.open(OPTIONS, new Uint8Array([1]), "{}", injected), /requires options/);
  assert.throws(() => production.NativePaymentReceiptVerifier.open(new Uint8Array([1]), "{}", "{}", injected), /unsupported property/);
  assert.throws(() => production.PaymentInbox.open("unused", injected), /unsupported property/);
  assert.throws(() => new production.VerifiedPaymentReceipt(), /native execution verification/);
});

test("session clears both runtime key copies and keeps exact request identity", async () => {
  const f = fixture();
  const session = f.session();
  const opened = f.calls[0];
  assert.deepEqual(opened.keyAtCall, Buffer.alloc(32, 41));
  assert.deepEqual(opened.options.privateKey, Buffer.alloc(32, 0));
  assert.deepEqual(OPTIONS.privateKey, new Uint8Array(32).fill(41));
  assert.deepEqual(opened.finalityKeyAtCall, Buffer.alloc(32, 79));
  assert.deepEqual(opened.options.finalityKey, Buffer.alloc(32, 0));
  assert.deepEqual(OPTIONS.finalityKey, new Uint8Array(32).fill(79));
  const operation = session.payment('{"exact":"intent"}', '{"exact":"fees"}', { expectedWorkflowId: "a".repeat(64) });
  assert.equal(operation.workflowId, "a".repeat(64));
  assert.throws(() => session.payment("{}", "{}", { expectedWorkflowId: "b".repeat(64) }), /retained workflow identity/);
  assert.equal(f.calls.some(({ action }) => action === "submit"), false);
  const result = await operation.submit({ retryRejectedStep: true, maxFinalityProofReads: 7 });
  const submitted = f.calls.find(({ action }) => action === "submit");
  assert.deepEqual(submitted.options, { observationTimeoutMs: 30000, pollIntervalMs: 500, maxFinalityProofReads: 7, retransmitIdenticalBytes: false, retryRejectedStep: true });
  assert.ok(result.receipt instanceof VerifiedPaymentReceipt);
  assert.equal(result.receipt.transactionHash, "original-signed-carrier");
  assert.equal(result.receipt.feeJson, null);
  assert.deepEqual(result.receipt.evidenceNorito(), Buffer.from([7]));
  assert.ok(Object.isFrozen(result) && Object.isFrozen(operation) && Object.isFrozen(result.receipt));
});

test("session requires a dedicated pending-finality key and wipes snapshots on open failure", () => {
  const f = fixture();
  for (const finalityKey of [undefined, new Uint8Array(31), new Uint8Array(33), new Uint8Array(32),
    OPTIONS.privateKey.slice(), new Uint8Array(new SharedArrayBuffer(32))]) {
    assert.throws(() => NativePaymentSession.open({ ...OPTIONS, finalityKey },
      new Uint8Array([1]), "{}"), /finalityKey/);
  }
  assert.equal(f.calls.length, 0);
  let captured;
  select({ openNativePaymentSessionV1(input) {
    captured = input;
    throw new Error("local refusal");
  } });
  assert.throws(() => NativePaymentSession.open(OPTIONS, new Uint8Array([1]), "{}"), /local refusal/);
  assert.deepEqual(captured.privateKey, Buffer.alloc(32));
  assert.deepEqual(captured.finalityKey, Buffer.alloc(32));
  assert.deepEqual(OPTIONS.privateKey, new Uint8Array(32).fill(41));
  assert.deepEqual(OPTIONS.finalityKey, new Uint8Array(32).fill(79));
});

test("resume and read-only recovery never upgrade authorization", async () => {
  const f = fixture();
  const operation = f.session().payment("{}", "{}");
  await assert.rejects(operation.resume({ retryRejectedStep: true }), /only submit/);
  await assert.rejects(operation.recover({ retransmitIdenticalBytes: true }), /read-only/);
  assert.equal(f.calls.some(({ action }) => ["resume", "recover"].includes(action)), false);
  await operation.resume({ retransmitIdenticalBytes: true });
  await operation.recover();
  assert.equal(f.calls.find(({ action }) => action === "resume").options.retryRejectedStep, false);
  assert.equal(f.calls.find(({ action }) => action === "recover").options.retransmitIdenticalBytes, false);
});

test("local refusal is preserved without a verified receipt or customer credit", async () => {
  const f = fixture({ failure: true });
  const result = await f.session().payment("{}", "{}").recover();
  assert.equal(result.receipt, null);
  assert.equal(result.failureKind, "observation");
  assert.equal(result.failureReason, "proof_read_budget_exhausted");
  const inbox = PaymentInbox.open("/owned/inbox", { accountChainDiscriminant: 753 });
  for (const fake of [null, {}, { settlementJson: "{}" }, JSON.parse(JSON.stringify(result))]) {
    assert.throws(() => inbox.credit(fake, "customer", "destination"), /native factory/);
  }
  assert.equal(f.calls.some(({ action }) => action === "credit"), false);
  assert.throws(() => new VerifiedPaymentReceipt(), /native execution verification/);
  assert.throws(() => new NativePaymentOperation(), /native session/);
});

test("abort stops only the native observation call and permits later original recovery", async () => {
  const f = fixture({ pending: true });
  const operation = f.session().payment("{}", "{}");
  const before = new AbortController(); before.abort(new Error("before invocation"));
  await assert.rejects(operation.submit({ signal: before.signal }), /before invocation/);
  assert.equal(f.calls.some(({ action }) => action === "submit"), false);
  const during = new AbortController();
  const pending = operation.resume({ signal: during.signal });
  during.abort();
  await assert.rejects(pending, /native observation cancelled/);
  assert.equal(f.calls.filter(({ action }) => action === "cancel").length, 1);
  assert.equal(operation.workflowId, "a".repeat(64));
});

test("a cancelled payment cannot start through shadowed signal state", async () => {
  const f = fixture();
  const operation = f.session().payment("{}", "{}");
  for (const reason of [new Error("cancelled before signing"), null]) {
    const controller = new AbortController();
    controller.abort(reason);
    Object.defineProperties(controller.signal, {
      aborted: { value: false },
      reason: { value: undefined },
    });
    await assert.rejects(operation.submit({ signal: controller.signal }), error => error === reason);
  }
  await assert.rejects(operation.submit({ signal: Object.create(AbortSignal.prototype) }), TypeError);
  assert.equal(f.calls.some(({ action }) => action === "submit"), false);
});

test("another consumer cannot suppress cancellation of a native observation", async () => {
  const f = fixture({ pending: true });
  const operation = f.session().payment("{}", "{}");
  const controller = new AbortController();
  controller.signal.addEventListener("abort", event => event.stopImmediatePropagation());
  const cancelled = assert.rejects(operation.resume({ signal: controller.signal }), /native observation cancelled/);
  controller.abort();
  assert.equal(f.calls.filter(({ action }) => action === "cancel").length, 1);
  await cancelled;
});

test("shadowed state and a propagation stop together cannot hide a payment cancellation", async () => {
  const f = fixture({ pending: true });
  const operation = f.session().payment("{}", "{}");
  const controller = new AbortController();
  controller.signal.addEventListener("abort", event => event.stopImmediatePropagation());
  Object.defineProperties(controller.signal, {
    aborted: { value: false },
    reason: { value: undefined },
    addEventListener: { value() {} },
    removeEventListener: { value() {} },
  });
  const cancelled = assert.rejects(operation.resume({ signal: controller.signal }), /native observation cancelled/);
  controller.abort();
  assert.equal(f.calls.filter(({ action }) => action === "cancel").length, 1);
  await cancelled;
  await assert.rejects(operation.submit({ signal: controller.signal }), { name: "AbortError" });
  assert.equal(f.calls.some(({ action }) => action === "submit"), false);
});

test("an abort listener cannot start a payment before the cancellation is forwarded", async () => {
  const f = fixture();
  const operation = f.session().payment("{}", "{}");
  const controller = new AbortController();
  const reason = new Error("cancelled");
  let started;
  controller.signal.addEventListener("abort", () => { started = operation.submit({ signal: controller.signal }); });
  await operation.recover({ signal: controller.signal });
  controller.abort(reason);
  await assert.rejects(started, error => error === reason);
  assert.equal(f.calls.some(({ action }) => action === "submit"), false);
});

test("signal followers stay private from the signals and followers a caller can change", () => {
  const caller = new AbortController();
  const deadline = new AbortController();
  const exposed = followAbortSignal(caller.signal);
  const combined = followAbortSignals([caller.signal, deadline.signal]);
  for (const signal of [caller.signal, exposed, combined]) {
    Object.defineProperty(signal, "aborted", { get() { throw new Error("unexpected signal accessor"); } });
  }
  const aborted = signal => Reflect.apply(
    Object.getOwnPropertyDescriptor(AbortSignal.prototype, "aborted").get, signal, [],
  );
  const first = followAbortSignal(exposed);
  const second = followAbortSignal(combined);
  assert.deepEqual([first, second].map(aborted), [false, false]);
  deadline.abort();
  assert.deepEqual([first, second].map(aborted), [false, true]);
  const reason = new Error("caller");
  caller.abort(reason);
  assert.equal(first.reason, reason);
  assert.equal(followAbortSignal(exposed).reason, reason);
  assert.equal(followAbortSignal(null), null);
  assert.equal(followAbortSignal(undefined), undefined);
  for (const invalid of [{}, { aborted: false }, Object.create(AbortSignal.prototype)]) {
    assert.throws(() => followAbortSignal(invalid), TypeError);
  }
});

test("payment observation ignores signal accessors and detaches after receipt recovery", async () => {
  const f = fixture();
  const operation = f.session().payment("{}", "{}");
  const controller = new AbortController();
  const accesses = [];
  for (const key of ["aborted", "reason", "addEventListener", "removeEventListener"]) {
    Object.defineProperty(controller.signal, key, { get() {
      accesses.push(key);
      throw new Error("unexpected signal accessor");
    } });
  }
  const result = await operation.recover({ signal: controller.signal });
  assert.equal(result.receipt.transactionHash, "original-signed-carrier");
  controller.abort();
  assert.deepEqual(accesses, []);
  assert.equal(f.calls.some(({ action }) => action === "cancel"), false);
});

test("receiver verification and inbox accept only their native receipt capability", async () => {
  const f = fixture();
  const verifier = NativePaymentReceiptVerifier.open(new Uint8Array([1]), "{}", '{"original":"intent"}', { accountChainDiscriminant: 753, allocationBudgetBytes: 128 * 1024 * 1024, expectedTransactionHash: "selected-original" });
  await verifier.verifyNext(new Uint8Array([2]));
  const receipt = await verifier.receipt(new Uint8Array([3]));
  assert.equal(receipt.settlementJson, '{"principal":"3"}');
  const inbox = PaymentInbox.open("/owned/inbox", { accountChainDiscriminant: 753 });
  assert.equal(inbox.credit(receipt, "customer", "destination"), "recorded");
  assert.deepEqual(inbox.pendingNotificationNorito(receipt, "customer", "destination"), Buffer.from([8]));
  inbox.acknowledgeNotification(receipt, "customer", "destination");
  assert.deepEqual(f.calls.filter(({ action }) => ["receiver", "proof", "evidence", "credit", "acknowledge"].includes(action)).map(({ action }) => action), ["receiver", "proof", "evidence", "credit", "acknowledge"]);
});

test("bounds, unsupported fields and inherited accessors are rejected before native work", async () => {
  const f = fixture();
  const options = { ...OPTIONS, extra: true };
  assert.throws(() => NativePaymentSession.open(options, new Uint8Array([1]), "{}"), /unsupported property/);
  const accessor = { ...OPTIONS };
  Object.defineProperty(accessor, "privateKey", { get() { throw new Error("must not be evaluated"); } });
  assert.throws(() => NativePaymentSession.open(accessor, new Uint8Array([1]), "{}"), /unsupported property/);
  assert.equal(f.calls.length, 0);
  const operation = f.session().payment("{}", "{}");
  for (const bad of [{ maxFinalityProofReads: 0 }, { pollIntervalMs: 1.5 }, { retryRejectedStep: "yes" }, { signal: {} }, { unknown: true }]) {
    await assert.rejects(operation.submit(bad));
  }
  assert.equal(f.calls.some(({ action }) => action === "submit"), false);
});


test("byte snapshots ignore user getters and reject hidden shared backing before native work", () => {
  const f = fixture();
  const guarded = new Uint8Array(32).fill(41);
  let reads = 0;
  Object.defineProperty(guarded, "length", { get() { reads += 1; return reads <= 2 ? 1 : 32; } });
  Object.defineProperty(guarded, "buffer", { get() { throw new Error("overridden getter must not execute"); } });
  NativePaymentSession.open({ ...OPTIONS, privateKey: guarded }, new Uint8Array([1]), "{}");
  assert.equal(reads, 0);
  assert.deepEqual(f.calls[0].keyAtCall, Buffer.alloc(32, 41));
  const shared = new Uint8Array(new SharedArrayBuffer(32));
  Object.defineProperty(shared, "buffer", { value: new ArrayBuffer(32) });
  assert.throws(() => NativePaymentSession.open({ ...OPTIONS, privateKey: shared }, new Uint8Array([1]), "{}"), /ordinary ArrayBuffer/);
  const oversized = new Uint8Array(16 * 1024 + 1);
  Object.defineProperty(oversized, "length", { get() { return 1; } });
  assert.throws(() => NativePaymentSession.open({ ...OPTIONS, privateKey: oversized }, new Uint8Array([1]), "{}"), /16384/);
  assert.equal(f.calls.filter(({ action }) => action === "open").length, 1);
});


test("receiver local refusal remains unavailable and cannot become a receipt", async () => {
  fixture({ receiverFailure: "local_unavailable" });
  const verifier = NativePaymentReceiptVerifier.open(new Uint8Array([1]), "{}", "{}", { accountChainDiscriminant: 753, allocationBudgetBytes: 4096 });
  for (const promise of [verifier.verifyNext(new Uint8Array([2])), verifier.receipt(new Uint8Array([3]))]) {
    await assert.rejects(promise, error => {
      assert.ok(error instanceof NativePaymentVerificationError);
      assert.equal(error.kind, "local_unavailable");
      assert.equal(error.localUnavailable, true);
      assert.ok(Object.isFrozen(error));
      return true;
    });
  }
  assert.throws(() => new NativePaymentVerificationError(), /original native attempt/);
});

test("each receiver invocation accepts one proof while preserving the original native prefix", async () => {
  const f = fixture();
  const verifier = NativePaymentReceiptVerifier.open(new Uint8Array([1]), "{}", "{}", { accountChainDiscriminant: 753, allocationBudgetBytes: 4096 });
  for (let height = 1; height <= 65; height += 1) await verifier.verifyNext(new Uint8Array([height]));
  assert.equal(f.calls.filter(({ action }) => action === "receiver").length, 1);
  assert.equal(f.calls.filter(({ action }) => action === "proof").length, 65);
  assert.equal(f.calls[0].args.length, 6, "receiver has no lifetime proof allowance");
});


test("full return delegates exact expiry and fees and preserves both native success capabilities", async () => {
  const f = fixture({ linked: true });
  const session = f.session();
  const original = (await session.payment("{}", "{}").recover()).receipt;
  const operation = session.fullReturn(original, "18446744073709551615", '{"exact":"reverse-fees"}', { expectedWorkflowId: "a".repeat(64) });
  assert.equal(operation.returnTermsJson, '{"intent":{},"fee_payment":{},"link":{}}');
  assert.deepEqual(f.calls.find(({ action }) => action === "fullReturn").expiry, "18446744073709551615");
  assert.equal(f.calls.some(({ action }) => action === "submit"), false);
  const result = await operation.resume();
  assert.ok(result.linkedReturn instanceof VerifiedPaymentReturn);
  assert.equal(result.linkedReturn.original.transactionHash, "original-before-return");
  assert.equal(result.linkedReturn.reverse.transactionHash, result.receipt.transactionHash);
  assert.equal(result.linkedReturn.linkJson, '{"original_transaction":"original-before-return"}');
  const independently = VerifiedPaymentReturn.verify(original, result.receipt, "100", '{"exact":"reverse-fees"}');
  assert.equal(independently.original.transactionHash, "original-before-return");
  assert.equal(f.calls.find(({ action }) => action === "verifyReturn").fee, '{"exact":"reverse-fees"}');
  assert.throws(() => new VerifiedPaymentReturn(), /native return verification/);
  assert.throws(() => new NativePaymentReturnVerificationError(), /original native attempt/);
  assert.throws(() => session.fullReturn(original, "100", "{}", { expectedWorkflowId: "b".repeat(64) }), /retained workflow identity/);
});

test("full return refuses cross-runtime or forged capabilities and noncanonical expiry before native action", async () => {
  const f = fixture(); const session = f.session();
  const original = (await session.payment("{}", "{}").recover()).receipt;
  assert.equal(session.payment("{}", "{}").returnTermsJson, null);
  const other = fixture(); const foreign = (await other.session().payment("{}", "{}").recover()).receipt;
  for (const expiry of [100, "0", "01", "-1", "+1", "1.0", "1 ", "18446744073709551616", "9".repeat(100)]) {
    assert.throws(() => session.fullReturn(original, expiry, "{}"), /canonical positive u64/);
  }
  for (const forged of [{}, JSON.parse(JSON.stringify(original)), foreign]) {
    assert.throws(() => session.fullReturn(forged, "100", "{}"), /native factory|immutable native runtime/);
    assert.throws(() => VerifiedPaymentReturn.verify(original, forged, "100", "{}"), /native factory|immutable native runtime/);
  }
  assert.equal(f.calls.some(({ action }) => ["fullReturn", "verifyReturn"].includes(action)), false);
});

test("independent return refusal keeps the native typed attempt without creating a link", async () => {
  const f = fixture({ returnFailure: true });
  const original = (await f.session().payment("{}", "{}").recover()).receipt;
  assert.throws(() => VerifiedPaymentReturn.verify(original, original, "100", "{}"), error => {
    assert.ok(error instanceof NativePaymentReturnVerificationError);
    assert.equal(error.kind, "invalid_request");
    assert.equal(error.reason, "invalid_request");
    return true;
  });
  assert.equal(original.transactionHash, "original-signed-carrier");
});
