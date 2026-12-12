"use strict";

import { Buffer } from "buffer";
import { AccountAddress } from "./address.js";
import { getCurveEntryByPublicKeyMulticodec } from "./curveRegistry.js";

// The data model's `MultisigSpec` (`iroha_executor_data_model::isi::multisig`):
// the account's `MultisigPolicy` and the proposal TTL cap. The policy is the
// account's controller; its account ID is the policy's commitment
// (`specs/account_id_commitment.md` section 7.3). Members are keys, never
// account IDs: a member's account is the single-key ID of its key.

const U16_MAX = 0xffff;
const POLICY_VERSION = 1;

function normalizePositiveInteger(value, context, { allowZero = false, max = Number.MAX_SAFE_INTEGER } = {}) {
  if (value === null || value === undefined) {
    throw new TypeError(`${context} is required`);
  }

  let numeric;
  if (typeof value === "bigint") {
    if (value > BigInt(Number.MAX_SAFE_INTEGER)) {
      throw new RangeError(`${context} exceeds JavaScript safe integer range`);
    }
    if (value > BigInt(max)) {
      throw new RangeError(`${context} exceeds the supported maximum (${max})`);
    }
    numeric = Number(value);
  } else if (typeof value === "number") {
    numeric = value;
  } else {
    throw new TypeError(`${context} must be a number or bigint`);
  }

  if (!Number.isFinite(numeric) || !Number.isInteger(numeric)) {
    throw new TypeError(`${context} must be a finite integer`);
  }
  if (!allowZero && numeric <= 0) {
    throw new RangeError(`${context} must be greater than zero`);
  }
  if (allowZero && numeric < 0) {
    throw new RangeError(`${context} must be non-negative`);
  }
  if (!Number.isSafeInteger(numeric)) {
    throw new RangeError(`${context} exceeds JavaScript safe integer range`);
  }
  if (numeric > max) {
    throw new RangeError(`${context} exceeds the supported maximum (${max})`);
  }
  return numeric;
}

function safeExpiry(nowMs, ttlMs) {
  const sum = nowMs + ttlMs;
  if (!Number.isFinite(sum) || sum > Number.MAX_SAFE_INTEGER) {
    return Number.MAX_SAFE_INTEGER;
  }
  return sum;
}

function readVarint(bytes, offset, context) {
  let value = 0;
  let shift = 0;
  for (let index = offset; index < bytes.length && shift < 35; index += 1) {
    value += (bytes[index] & 0x7f) * 2 ** shift;
    if ((bytes[index] & 0x80) === 0) {
      return { value, end: index + 1 };
    }
    shift += 7;
  }
  throw new TypeError(`${context} has a malformed multihash header`);
}

function writeVarint(value) {
  const out = [];
  let rest = value;
  do {
    const low = rest % 0x80;
    rest = Math.floor(rest / 0x80);
    out.push(rest > 0 ? low | 0x80 : low);
  } while (rest > 0);
  return Buffer.from(out).toString("hex");
}

/**
 * Read a member key's `PublicKey` text (multihash: varint multicodec, varint
 * length, key bytes). Returns the canonical spelling (lowercase header,
 * uppercase key bytes), the algorithm, the curve identifier and the key bytes.
 * The key bytes' structure is the node's check.
 *
 * @param {string} text
 * @param {string} context
 * @returns {{publicKey: string, algorithm: string, curve: number, payload: Buffer}}
 */
export function parseMultisigMemberPublicKey(text, context = "public key") {
  if (typeof text !== "string" || text.length === 0 || text.length % 2 !== 0
      || !/^[0-9A-Fa-f]+$/u.test(text)) {
    throw new TypeError(`${context} must be a public key multihash string`);
  }
  const bytes = Buffer.from(text, "hex");
  const code = readVarint(bytes, 0, context);
  const length = readVarint(bytes, code.end, context);
  const payload = bytes.subarray(length.end);
  if (payload.length === 0 || payload.length !== length.value) {
    throw new TypeError(`${context} declares ${length.value} key bytes but carries ${payload.length}`);
  }
  const entry = getCurveEntryByPublicKeyMulticodec(code.value);
  if (entry === null) {
    throw new TypeError(`${context} names an unknown key algorithm`);
  }
  const publicKey = `${writeVarint(code.value)}${writeVarint(length.value)}${payload.toString("hex").toUpperCase()}`;
  if (publicKey.toLowerCase() !== text.toLowerCase()) {
    throw new TypeError(`${context} has a non-minimal multihash header`);
  }
  return { publicKey, algorithm: entry.algorithm, curve: entry.id, payload };
}

// Rust `MultisigPolicy` member order: algorithm name, then key bytes.
function compareMembers(left, right) {
  if (left.algorithm !== right.algorithm) {
    return left.algorithm < right.algorithm ? -1 : 1;
  }
  return Buffer.compare(left.payload, right.payload);
}

class MultisigSpec {
  /**
   * @param {{version: 1, threshold: number, members: {public_key: string, weight: number}[]}} policy
   * @param {number} transactionTtlMs
   */
  constructor(policy, transactionTtlMs) {
    this.policy = Object.freeze({
      version: POLICY_VERSION,
      threshold: policy.threshold,
      members: Object.freeze(policy.members.map((member) => Object.freeze({ ...member }))),
    });
    this.transactionTtlMs = transactionTtlMs;
    Object.freeze(this);
  }

  previewProposalExpiry({ requestedTtlMs = null, nowMs = Date.now() } = {}) {
    const normalizedNow = normalizePositiveInteger(nowMs, "nowMs", { allowZero: true });
    const cap = this.transactionTtlMs;
    const requested =
      requestedTtlMs === null || requestedTtlMs === undefined
        ? null
        : normalizePositiveInteger(requestedTtlMs, "requestedTtlMs");

    const wasCapped = requested !== null && requested > cap;
    const effectiveTtlMs = requested !== null ? Math.min(requested, cap) : cap;
    const expiresAtMs = safeExpiry(normalizedNow, effectiveTtlMs);

    return {
      effectiveTtlMs,
      policyCapMs: cap,
      expiresAtMs,
      wasCapped,
    };
  }

  enforceProposalTtl({ requestedTtlMs = null, nowMs = Date.now() } = {}) {
    const preview = this.previewProposalExpiry({ requestedTtlMs, nowMs });
    if (preview.wasCapped && requestedTtlMs !== null && requestedTtlMs !== undefined) {
      throw new RangeError(
        `Requested multisig TTL ${requestedTtlMs} ms exceeds the policy cap ${preview.policyCapMs} ms; choose a value at or below the cap.`,
      );
    }
    return preview;
  }

  /**
   * The account the policy controls: its ID is the policy's commitment (Rust
   * `MultisigSpec::account_id`). Write it with `toI105(prefix)`.
   * @returns {AccountAddress}
   */
  accountAddress() {
    return AccountAddress.fromMultisigPolicy({
      version: POLICY_VERSION,
      threshold: this.policy.threshold,
      members: this.policy.members.map(({ public_key: publicKey, weight }) => {
        const member = parseMultisigMemberPublicKey(publicKey, "multisig member public key");
        return { curve: member.curve, weight, publicKey: member.payload };
      }),
    });
  }

  /** The data model's `MultisigSpec` JSON: members in the policy's canonical order. */
  toPayload() {
    return {
      policy: {
        version: POLICY_VERSION,
        threshold: this.policy.threshold,
        members: this.policy.members.map(({ public_key, weight }) => ({ public_key, weight })),
      },
      transaction_ttl_ms: this.transactionTtlMs,
    };
  }

  toJSON(prettyPrinted = false) {
    const payload = this.toPayload();
    return JSON.stringify(payload, null, prettyPrinted ? 2 : undefined);
  }
}

export class MultisigSpecBuilder {
  constructor() {
    this._members = new Map();
    this._threshold = null;
    this._transactionTtlMs = null;
  }

  /** The policy threshold: a u16 of at least 1, at most the members' total weight. */
  setThreshold(threshold) {
    this._threshold = normalizePositiveInteger(threshold, "threshold", { max: U16_MAX });
    return this;
  }

  setTransactionTtlMs(ttlMs) {
    const normalized = normalizePositiveInteger(ttlMs, "transactionTtlMs");
    this._transactionTtlMs = normalized;
    return this;
  }

  /**
   * Add a member key (its `PublicKey` multihash text) with a u16 weight of at
   * least 1. Adding the same key again replaces its weight.
   */
  addMember(publicKey, weight) {
    const member = parseMultisigMemberPublicKey(publicKey, "publicKey");
    const normalizedWeight = normalizePositiveInteger(weight, "weight", { max: U16_MAX });
    this._members.set(member.publicKey, { ...member, weight: normalizedWeight });
    return this;
  }

  removeMember(publicKey) {
    this._members.delete(parseMultisigMemberPublicKey(publicKey, "publicKey").publicKey);
    return this;
  }

  /** Whether `publicKey` is already a member. */
  hasMember(publicKey) {
    return this._members.has(parseMultisigMemberPublicKey(publicKey, "publicKey").publicKey);
  }

  build() {
    if (this._threshold === null) {
      throw new Error("threshold must be set before building a multisig spec");
    }
    if (this._transactionTtlMs === null) {
      throw new Error("transactionTtlMs must be set before building a multisig spec");
    }
    if (this._members.size === 0) {
      throw new Error("multisig specs require at least one member");
    }
    if (this._members.size > U16_MAX) {
      throw new Error(`multisig specs support at most ${U16_MAX} members`);
    }

    let totalWeight = 0;
    for (const { weight } of this._members.values()) {
      totalWeight += weight;
    }
    if (totalWeight < this._threshold) {
      throw new RangeError(
        `threshold ${this._threshold} exceeds total member weight ${totalWeight}`,
      );
    }

    const members = [...this._members.values()]
      .sort(compareMembers)
      .map(({ publicKey, weight }) => ({ public_key: publicKey, weight }));
    return new MultisigSpec(
      { version: POLICY_VERSION, threshold: this._threshold, members },
      this._transactionTtlMs,
    );
  }

  toJSON(prettyPrinted = false) {
    return this.build().toJSON(prettyPrinted);
  }
}

export { MultisigSpec };
