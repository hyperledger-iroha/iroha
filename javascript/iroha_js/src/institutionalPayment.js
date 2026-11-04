import { Buffer } from "buffer";
import { defaultNativeRuntime, resolveNativeRuntimeBinding } from "./nativeRuntime.js";
import { requireNetworkPrefix } from "./networkPrefix.js";

/** Exact new native instruction names. No retail assessment or generic multisig alias is used. */
export const INSTITUTIONAL_PAYMENT_INSTRUCTION_NAMES_V1 = Object.freeze([
  "ProposeInstitutionalPaymentV1",
  "ApproveInstitutionalPaymentV1",
  "CancelInstitutionalPaymentV1",
]);
export const INSTITUTIONAL_PAYMENT_INSTRUCTION_WIRE_IDS_V1 = Object.freeze([
  "iroha.institutional_fee.propose_payment.v1",
  "iroha.institutional_fee.approve_payment.v1",
  "iroha.institutional_fee.cancel_payment.v1",
]);

// Preserve the caller's exact JSON data before Rust admission. JSON.stringify must never
// silently drop an accessor, symbol, sparse element, non-data property or unsupported value.
function exactJson(value, depth = 0, budget = { remaining: 32768, bytes: 1024 * 1024 }) {
  if (--budget.remaining < 0 || depth > 32) throw new TypeError("institutional instruction JSON exceeds its bounded shape");
  if (typeof value === "string") {
    budget.bytes -= Buffer.byteLength(value, "utf8");
    if (budget.bytes < 0) throw new TypeError("institutional instruction JSON exceeds its bounded byte size");
    return;
  }
  if (value === null || typeof value === "boolean") return;
  if (typeof value === "number") {
    if (!Number.isSafeInteger(value)) throw new TypeError("institutional instruction numbers must be exact safe integers; u64 fields use decimal strings");
    return;
  }
  if (typeof value !== "object") throw new TypeError("institutional instruction must contain only exact JSON data");
  const array = Array.isArray(value);
  const prototype = Object.getPrototypeOf(value);
  if (!array && prototype !== Object.prototype && prototype !== null) throw new TypeError("institutional instruction objects must be plain data");
  const keys = Reflect.ownKeys(value);
  if (array && keys.length !== value.length + 1) throw new TypeError("institutional instruction arrays must be dense without extra properties");
  for (const key of keys) {
    if (array && key === "length") continue;
    if (typeof key !== "string" || (array && !/^(0|[1-9][0-9]*)$/u.test(key))) throw new TypeError("institutional instruction cannot contain symbol or array-property fields");
    budget.bytes -= Buffer.byteLength(key, "utf8");
    if (budget.bytes < 0) throw new TypeError("institutional instruction JSON exceeds its bounded byte size");
    const descriptor = Object.getOwnPropertyDescriptor(value, key);
    if (!descriptor?.enumerable || !("value" in descriptor)) throw new TypeError("institutional instruction fields must be enumerable data properties");
    exactJson(descriptor.value, depth + 1, budget);
  }
}
function sameJson(a, b) {
  if (a === b) return true;
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object" || Array.isArray(a) !== Array.isArray(b)) return false;
  const keys = Object.keys(a).sort();
  const other = Object.keys(b).sort();
  return keys.length === other.length && keys.every((key, i) => key === other[i] && sameJson(a[key], b[key]));
}
function deepFreeze(value) {
  if (value !== null && typeof value === "object") {
    for (const child of Object.values(value)) deepFreeze(child);
    Object.freeze(value);
  }
  return value;
}

/**
 * Canonical low-level native wire construction only. This does not verify a quote, authorize
 * signing, qualify a policy selection or produce finality evidence. A financial review must
 * first use the same-cut native quote verifier and retain its exact terms. Browser signing
 * uses native-generated originals and its separately qualified reader, never this Node bridge.
 * Cancel is executed under the native payer's quorum authority inside its multisig corridor.
 */
export function buildInstitutionalPaymentInstructionV1(name, payload, networkPrefix) {
  if (!INSTITUTIONAL_PAYMENT_INSTRUCTION_NAMES_V1.includes(name)) throw new TypeError("unknown institutional payment instruction");
  requireNetworkPrefix(networkPrefix);
  exactJson(payload);
  const instruction = { [name]: payload };
  const binding = resolveNativeRuntimeBinding(defaultNativeRuntime);
  if (typeof binding.noritoEncodeInstruction !== "function" || typeof binding.noritoDecodeInstruction !== "function") throw new Error("verified native institutional instruction codec is unavailable");
  const frame = Buffer.from(binding.noritoEncodeInstruction(JSON.stringify(instruction), networkPrefix));
  const canonical = JSON.parse(binding.noritoDecodeInstruction(frame, networkPrefix));
  if (!sameJson(instruction, canonical)) throw new TypeError("institutional instruction differs from its exact canonical native JSON");
  return deepFreeze(canonical);
}

/** Wire-only maker instruction; quote verification is a separate mandatory financial boundary. */
export function buildProposeInstitutionalPaymentV1InstructionJson(payload, networkPrefix) {
  return buildInstitutionalPaymentInstructionV1("ProposeInstitutionalPaymentV1", payload, networkPrefix);
}
/** Wire-only checker instruction binding the exact retained occurrence and original terms hash. */
export function buildApproveInstitutionalPaymentV1InstructionJson(payload, networkPrefix) {
  return buildInstitutionalPaymentInstructionV1("ApproveInstitutionalPaymentV1", payload, networkPrefix);
}
/** Wire-only cancellation to place inside the payer's native quorum proposal; cannot sign as one member. */
export function buildCancelInstitutionalPaymentV1InstructionJson(payload, networkPrefix) {
  return buildInstitutionalPaymentInstructionV1("CancelInstitutionalPaymentV1", payload, networkPrefix);
}
