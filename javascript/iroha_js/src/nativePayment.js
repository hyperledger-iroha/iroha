// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

/** Node payment operations delegated to the Rust SDK's durable workflow owner. */
import { Buffer } from "node:buffer";
import { snapshotBoundedBytes } from "./boundedByteSnapshot.js";
import { defaultNativeRuntime, resolveNativeRuntimeBinding } from "./nativeRuntime.js";
import { followAbortSignals } from "./pipelineTransactionStatus.js";

const SESSION = new WeakMap();
const OPERATION = new WeakMap();
const RECEIPT = new WeakMap();
const LINKED_RETURN = new WeakMap();
const INBOX = new WeakMap();
const VERIFIER = new WeakMap();
const OUTCOME = new WeakMap();
const VERIFICATION_FAILURE = new WeakMap();
const CONSTRUCT = Symbol("native payment capability");
const RUN_KEYS = new Set([
  "observationTimeoutMs", "pollIntervalMs", "maxFinalityProofReads",
  "retransmitIdenticalBytes", "retryRejectedStep", "signal",
]);

function positive(value, maximum, label) {
  if (!Number.isInteger(value) || value < 1 || value > maximum) {
    throw new RangeError(`${label} must be an integer in 1..=${maximum}`);
  }
  return value;
}

function text(value, label) {
  if (typeof value !== "string" || value.length === 0) {
    throw new TypeError(`${label} must be a nonempty string`);
  }
  return value;
}

function returnExpiry(value) {
  if (typeof value !== "string" || value.length > 20 || !/^[1-9][0-9]*$/.test(value) ||
      (value.length === 20 && value > "18446744073709551615")) {
    throw new TypeError("expiryHeight must be a canonical positive u64 decimal string");
  }
  return value;
}
function sameReceiptRuntime(state, receipt) {
  const selected = requireCapability(RECEIPT, receipt, "receipt");
  if (state.binding !== selected.binding) throw new TypeError("receipts must use the same immutable native runtime");
  return selected;
}

function jsonText(value, label) {
  text(value, label);
  if (Buffer.byteLength(value, "utf8") > 1024 * 1024) {
    throw new RangeError(`${label} exceeds 1048576 bytes`);
  }
  return value;
}

const typedArrayTag = Object.getOwnPropertyDescriptor(
  Object.getPrototypeOf(Uint8Array.prototype), Symbol.toStringTag,
).get;
function bytes(value, maximum, label) {
  if (Reflect.apply(typedArrayTag, value, []) !== "Uint8Array") {
    throw new TypeError(`${label} must be a Uint8Array`);
  }
  return snapshotBoundedBytes(value, label, maximum, RangeError);
}

function ownRecord(input, allowed, label) {
  if (input === null || typeof input !== "object" ||
      ![Object.prototype, null].includes(Object.getPrototypeOf(input))) {
    throw new TypeError(`${label} must be a plain object`);
  }
  const result = Object.create(null);
  for (const key of Reflect.ownKeys(input)) {
    const descriptor = Object.getOwnPropertyDescriptor(input, key);
    if (typeof key !== "string" || !allowed.has(key) || !descriptor || !("value" in descriptor)) {
      throw new TypeError(`${label} contains an unsupported property`);
    }
    result[key] = descriptor.value;
  }
  return result;
}

function runOptions(input, action) {
  const source = ownRecord(input ?? {}, RUN_KEYS, "payment run options");
  for (const key of ["retransmitIdenticalBytes", "retryRejectedStep"]) {
    if (source[key] !== undefined && typeof source[key] !== "boolean") {
      throw new TypeError(`${key} must be boolean`);
    }
  }
  if (action !== "submit" && source.retryRejectedStep === true) {
    throw new TypeError("only submit can authorize a replacement paid carrier");
  }
  if (action === "recover" && source.retransmitIdenticalBytes === true) {
    throw new TypeError("read-only recovery cannot authorize retransmission");
  }
  // A private follower checks the signal's native state before dispatch. It
  // also receives cancellation if a sibling listener stops event propagation,
  // and caller-owned listener methods cannot interfere with receipt cleanup.
  const signal = source.signal === undefined ? undefined : followAbortSignals([source.signal]);
  return {
    signal,
    native: {
      observationTimeoutMs: positive(source.observationTimeoutMs ?? 30_000, 0xffffffff, "observationTimeoutMs"),
      pollIntervalMs: positive(source.pollIntervalMs ?? 500, 0xffffffff, "pollIntervalMs"),
      maxFinalityProofReads: positive(source.maxFinalityProofReads ?? 64, 0xffff, "maxFinalityProofReads"),
      retransmitIdenticalBytes: source.retransmitIdenticalBytes ?? false,
      retryRejectedStep: source.retryRejectedStep ?? false,
    },
  };
}

function requireCapability(map, object, label) {
  const value = map.get(object);
  if (!value) throw new TypeError(`${label} must come from its native factory`);
  return value;
}

function capability(binding, handle) { return Object.freeze({ binding, handle }); }
function invoke(state, method, ...args) {
  const operation = state.binding[method];
  if (typeof operation !== "function") throw new Error(`native payment operation ${method} is unavailable`);
  return operation(state.handle, ...args);
}

/** Opaque successful receipt; exported projections never recreate this capability. */
export class VerifiedPaymentReceipt {
  constructor(token, state) {
    if (token !== CONSTRUCT) throw new TypeError("verified receipts require native execution verification");
    RECEIPT.set(this, state);
    Object.freeze(this);
  }
  get transactionHash() { return invoke(requireCapability(RECEIPT, this, "receipt"), "nativePaymentReceiptTransactionHashV1"); }
  get settlementJson() { return invoke(requireCapability(RECEIPT, this, "receipt"), "nativePaymentReceiptSettlementJsonV1"); }
  get feeJson() { return invoke(requireCapability(RECEIPT, this, "receipt"), "nativePaymentReceiptFeeJsonV1") ?? null; }
  evidenceNorito() { return Buffer.from(invoke(requireCapability(RECEIPT, this, "receipt"), "nativePaymentReceiptEvidenceNoritoV1")); }
}

/** Exact original and reverse success, linked only by the original Rust verification owner. */
export class VerifiedPaymentReturn {
  constructor(token, state) {
    if (token !== CONSTRUCT) throw new TypeError("linked returns require native return verification");
    LINKED_RETURN.set(this, state);
    Object.freeze(this);
  }
  static verify(original, reverse, expiryHeight, feePaymentJson) {
    const selected = requireCapability(RECEIPT, original, "original receipt");
    const reverseState = sameReceiptRuntime(selected, reverse);
    const outcome = capability(selected.binding, invoke(selected, "nativePaymentFullReturnVerifyV1", reverseState.handle,
      returnExpiry(expiryHeight), jsonText(feePaymentJson, "feePaymentJson")));
    const kind = invoke(outcome, "nativePaymentOutcomeFailureKindV1");
    if (kind != null) throw new NativePaymentReturnVerificationError(CONSTRUCT, outcome, kind,
      invoke(outcome, "nativePaymentOutcomeFailureReasonV1"));
    const handle = invoke(outcome, "nativePaymentOutcomeLinkedReturnV1");
    if (handle == null) throw new Error("native verification did not return a linked receipt");
    return new VerifiedPaymentReturn(CONSTRUCT, capability(selected.binding, handle));
  }
  get original() {
    const state = requireCapability(LINKED_RETURN, this, "linked return");
    return new VerifiedPaymentReceipt(CONSTRUCT, capability(state.binding, invoke(state, "nativePaymentLinkedReturnOriginalV1")));
  }
  get reverse() {
    const state = requireCapability(LINKED_RETURN, this, "linked return");
    return new VerifiedPaymentReceipt(CONSTRUCT, capability(state.binding, invoke(state, "nativePaymentLinkedReturnReverseV1")));
  }
  get linkJson() { return invoke(requireCapability(LINKED_RETURN, this, "linked return"), "nativePaymentLinkedReturnLinkJsonV1"); }
}
/** Original typed return failure retained without exposing raw causes or credentials. */
export class NativePaymentReturnVerificationError extends Error {
  constructor(token, outcome, kind, reason) {
    if (token !== CONSTRUCT) throw new TypeError("return errors require an original native attempt");
    super(`native payment return: ${kind}`);
    this.name = "NativePaymentReturnVerificationError";
    this.kind = kind;
    this.reason = reason;
    VERIFICATION_FAILURE.set(this, outcome);
    Object.freeze(this);
  }
}

async function advance(operation, action, input) {
  const { native: options, signal } = runOptions(input, action);
  if (signal?.aborted) throw signal.reason;
  const state = requireCapability(OPERATION, operation, "payment operation");
  const method = { submit: "nativePaymentSubmitV1", resume: "nativePaymentResumeV1", recover: "nativePaymentRecoverV1" }[action];
  const call = capability(state.binding, invoke(state, method, options));
  const cancel = () => invoke(call, "nativePaymentCallCancelV1");
  signal?.addEventListener("abort", cancel, { once: true });
  if (signal?.aborted) cancel();
  try {
    const outcome = capability(state.binding, await invoke(call, "nativePaymentCallWaitV1"));
    const nativeReceipt = invoke(outcome, "nativePaymentOutcomeReceiptV1");
    const nativeLinkedReturn = invoke(outcome, "nativePaymentOutcomeLinkedReturnV1");
    const result = Object.freeze({
      linkedReturn: nativeLinkedReturn == null ? null : new VerifiedPaymentReturn(CONSTRUCT, capability(state.binding, nativeLinkedReturn)),
      receipt: nativeReceipt == null ? null : new VerifiedPaymentReceipt(CONSTRUCT, capability(state.binding, nativeReceipt)),
      carrierJson: invoke(outcome, "nativePaymentOutcomeCarrierJsonV1") ?? null,
      failureKind: invoke(outcome, "nativePaymentOutcomeFailureKindV1") ?? null,
      failureReason: invoke(outcome, "nativePaymentOutcomeFailureReasonV1") ?? null,
    });
    OUTCOME.set(result, outcome);
    return result;
  } finally {
    signal?.removeEventListener("abort", cancel);
  }
}

/** Exact paid intent, journal identity and pending-payment trust continuity. */
export class NativePaymentOperation {
  constructor(token, state) {
    if (token !== CONSTRUCT) throw new TypeError("payment operations require a native session");
    OPERATION.set(this, state);
    Object.freeze(this);
  }
  get workflowId() { return invoke(requireCapability(OPERATION, this, "payment operation"), "nativePaymentWorkflowIdV1"); }
  get returnTermsJson() { return invoke(requireCapability(OPERATION, this, "payment operation"), "nativePaymentReturnTermsJsonV1") ?? null; }
  submit(options) { return advance(this, "submit", options); }
  resume(options) { return advance(this, "resume", options); }
  recover(options) { return advance(this, "recover", options); }
}

const SESSION_KEYS = new Set([
  "networkId", "chainId", "authority", "accountChainDiscriminant", "toriiUrl",
  "signingAlgorithm", "privateKey", "apiToken", "journals", "finalityCheckpoints",
  "finalityKey", "retainedDecisions",
]);

/** Explicit software signing authority and independently authenticated original genesis. */
export class NativePaymentSession {
  constructor(token, state) {
    if (token !== CONSTRUCT) throw new TypeError("use NativePaymentSession.open");
    SESSION.set(this, state);
    Object.freeze(this);
  }
  static open(options, signedGenesisWire, independentPinsJson) {
    if (arguments.length !== 3) throw new TypeError("session requires options, genesis and independent pins");
    const snapshot = ownRecord(options, SESSION_KEYS, "payment session options");
    for (const key of ["networkId", "chainId", "authority", "toriiUrl", "signingAlgorithm", "journals", "finalityCheckpoints"]) text(snapshot[key], key);
    positive(snapshot.accountChainDiscriminant, 0xffff, "accountChainDiscriminant");
    positive(snapshot.retainedDecisions, 0xffffffff, "retainedDecisions");
    if (snapshot.retainedDecisions < 3) throw new RangeError("retainedDecisions must be at least three");
    if (snapshot.apiToken !== undefined) text(snapshot.apiToken, "apiToken");
    const key = bytes(snapshot.privateKey, 16 * 1024, "privateKey");
    let finalityKey;
    try {
      finalityKey = bytes(snapshot.finalityKey, 32, "finalityKey");
      if (finalityKey.length !== 32 || finalityKey.every(byte => byte === 0) || finalityKey.equals(key)) {
        throw new TypeError("finalityKey must be a dedicated nonzero 32-byte custody key");
      }
      const genesis = bytes(signedGenesisWire, 8 * 1024 * 1024, "signedGenesisWire");
      const binding = resolveNativeRuntimeBinding(defaultNativeRuntime);
      if (typeof binding.openNativePaymentSessionV1 !== "function") throw new Error("native payment workflow binding is unavailable");
      const handle = binding.openNativePaymentSessionV1({ ...snapshot, privateKey: key, finalityKey }, genesis, jsonText(independentPinsJson, "independentPinsJson"));
      return new NativePaymentSession(CONSTRUCT, capability(binding, handle));
    } finally {
      key.fill(0);
      finalityKey?.fill(0);
    }
  }
  payment(intentJson, feePaymentJson, options = {}) {
    const { expectedWorkflowId } = ownRecord(options, new Set(["expectedWorkflowId"]), "payment options");
    const session = requireCapability(SESSION, this, "payment session");
    const state = capability(session.binding, invoke(session, "nativePaymentCreateV1", jsonText(intentJson, "intentJson"), jsonText(feePaymentJson, "feePaymentJson")));
    if (expectedWorkflowId !== undefined && invoke(state, "nativePaymentWorkflowIdV1") !== text(expectedWorkflowId, "expectedWorkflowId")) {
      throw new Error("reopened payment differs from the independently retained workflow identity");
    }
    return new NativePaymentOperation(CONSTRUCT, state);
  }
  fullReturn(original, expiryHeight, feePaymentJson, options = {}) {
    const { expectedWorkflowId } = ownRecord(options, new Set(["expectedWorkflowId"]), "return options");
    const session = requireCapability(SESSION, this, "payment session");
    const receipt = sameReceiptRuntime(session, original);
    const state = capability(session.binding, invoke(session, "nativePaymentFullReturnCreateV1", receipt.handle,
      returnExpiry(expiryHeight), jsonText(feePaymentJson, "feePaymentJson")));
    if (expectedWorkflowId !== undefined && invoke(state, "nativePaymentWorkflowIdV1") !== text(expectedWorkflowId, "expectedWorkflowId")) {
      throw new Error("reopened return differs from the independently retained workflow identity");
    }
    return new NativePaymentOperation(CONSTRUCT, state);
  }

}

function inboxReceipt(inbox, receipt) {
  const selected = requireCapability(RECEIPT, receipt, "receipt");
  if (inbox.binding !== selected.binding) throw new TypeError("receipt and inbox must use the same immutable native runtime");
  return selected.handle;
}

/** Receiver-owned uniqueness ledger; no separate non-idempotent balance increment follows credit. */
export class PaymentInbox {
  constructor(token, state) {
    if (token !== CONSTRUCT) throw new TypeError("use PaymentInbox.open");
    INBOX.set(this, state);
    Object.freeze(this);
  }
  static open(path, options) {
    const { accountChainDiscriminant } = ownRecord(options, new Set(["accountChainDiscriminant"]), "inbox options");
    const binding = resolveNativeRuntimeBinding(defaultNativeRuntime);
    if (typeof binding.openPaymentInboxV1 !== "function") throw new Error("native payment inbox binding is unavailable");
    const handle = binding.openPaymentInboxV1(text(path, "path"), positive(accountChainDiscriminant, 0xffff, "accountChainDiscriminant"));
    return new PaymentInbox(CONSTRUCT, capability(binding, handle));
  }
  credit(receipt, customer, destination) {
    const inbox = requireCapability(INBOX, this, "payment inbox");
    return invoke(inbox, "nativePaymentInboxCreditV1", inboxReceipt(inbox, receipt), text(customer, "customer"), text(destination, "destination"));
  }
  pendingNotificationNorito(receipt, customer, destination) {
    const inbox = requireCapability(INBOX, this, "payment inbox");
    const bytes = invoke(inbox, "nativePaymentInboxNotificationV1", inboxReceipt(inbox, receipt), text(customer, "customer"), text(destination, "destination"));
    return bytes == null ? null : Buffer.from(bytes);
  }
  acknowledgeNotification(receipt, customer, destination) {
    const inbox = requireCapability(INBOX, this, "payment inbox");
    invoke(inbox, "nativePaymentInboxAcknowledgeV1", inboxReceipt(inbox, receipt), text(customer, "customer"), text(destination, "destination"));
  }
}

/** Independently verify a received payment without payer credentials or a payment journal. */
export class NativePaymentReceiptVerifier {
  constructor(token, state) {
    if (token !== CONSTRUCT) throw new TypeError("use NativePaymentReceiptVerifier.open");
    VERIFIER.set(this, state);
    Object.freeze(this);
  }
  static open(signedGenesisWire, independentPinsJson, expectedIntentJson, options) {
    const { expectedTransactionHash, accountChainDiscriminant, allocationBudgetBytes } = ownRecord(
      options, new Set(["expectedTransactionHash", "accountChainDiscriminant", "allocationBudgetBytes"]),
      "payment verifier options",
    );
    const binding = resolveNativeRuntimeBinding(defaultNativeRuntime);
    if (typeof binding.openNativePaymentReceiptVerifierV1 !== "function") throw new Error("native payment receiver verification binding is unavailable");
    const handle = binding.openNativePaymentReceiptVerifierV1(bytes(signedGenesisWire, 8 * 1024 * 1024, "signedGenesisWire"),
      jsonText(independentPinsJson, "independentPinsJson"), jsonText(expectedIntentJson, "expectedIntentJson"),
      expectedTransactionHash === undefined ? undefined : text(expectedTransactionHash, "expectedTransactionHash"),
      positive(accountChainDiscriminant, 0xffff, "accountChainDiscriminant"),
      positive(allocationBudgetBytes, 0xffffffff, "allocationBudgetBytes"));
    return new NativePaymentReceiptVerifier(CONSTRUCT, capability(binding, handle));
  }
  async verifyNext(proofNorito) {
    const state = requireCapability(VERIFIER, this, "payment verifier");
    const outcome = capability(state.binding, await invoke(state, "nativePaymentReceiverVerifyNextV1", bytes(proofNorito, 36 * 1024 * 1024, "proofNorito")));
    requireReceiverSuccess(outcome);
  }
  async receipt(evidenceNorito) {
    const state = requireCapability(VERIFIER, this, "payment verifier");
    const outcome = capability(state.binding, await invoke(state, "nativePaymentReceiverReceiptV1", bytes(evidenceNorito, 36 * 1024 * 1024, "evidenceNorito")));
    requireReceiverSuccess(outcome);
    const handle = invoke(outcome, "nativePaymentReceiverOutcomeReceiptV1");
    if (handle == null) throw new Error("native receiver did not return a verified receipt");
    return new VerifiedPaymentReceipt(CONSTRUCT, capability(state.binding, handle));
  }
}

/** Closed receiver failure category; the original native cause stays owned until this error dies. */
export class NativePaymentVerificationError extends Error {
  constructor(token, outcome, kind) {
    if (token !== CONSTRUCT) throw new TypeError("verification errors require an original native attempt");
    super(`native payment receiver: ${kind}`);
    this.name = "NativePaymentVerificationError";
    this.kind = kind;
    this.localUnavailable = kind === "local_unavailable";
    VERIFICATION_FAILURE.set(this, outcome);
    Object.freeze(this);
  }
}
function requireReceiverSuccess(outcome) {
  const kind = invoke(outcome, "nativePaymentReceiverOutcomeFailureKindV1");
  if (kind != null) throw new NativePaymentVerificationError(CONSTRUCT, outcome, kind);
}
