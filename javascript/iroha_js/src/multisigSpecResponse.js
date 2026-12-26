"use strict";

/**
 * The `spec` of a `POST /v1/multisig/spec` answer: the data model's
 * `MultisigSpec`, assembled from the account's controller record
 * (`specs/account_id_commitment.md` section 7.3). Fields come in this order;
 * `version` is 1, `threshold` and each member `weight` are u16 values of at
 * least 1, members carry the multihash `public_key` (a member's account is the
 * single-key ID of that key), and `transaction_ttl_ms` is a u64 of at least 1.
 */

const U16_MAX = 0xffff;
const U64_MAX = 0xffff_ffff_ffff_ffffn;

function exactRecord(value, keys, label) {
  if (!value || typeof value !== "object" || Array.isArray(value)
      || ![Object.prototype, null].includes(Object.getPrototypeOf(value))) {
    throw new TypeError(`${label} must be an object`);
  }
  const own = Object.keys(value);
  if (own.length !== keys.length || keys.some((key) => !Object.hasOwn(value, key))) {
    throw new TypeError(`${label} must have exactly the fields ${keys.join(", ")}`);
  }
  return value;
}

function positiveInteger(value, maximum, label) {
  const integer = typeof value === "number" && Number.isSafeInteger(value) ? BigInt(value)
    : typeof value === "bigint" ? value : undefined;
  if (integer === undefined || integer < 1n || integer > BigInt(maximum)) {
    throw new TypeError(`${label} must be an integer from 1 to ${maximum}`);
  }
  return integer <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(integer) : integer;
}

/**
 * Validate and copy a multisig spec answer's `spec`.
 *
 * @param {unknown} value
 * @param {string} [label]
 * @returns {{policy: {version: 1, threshold: number, members: {public_key: string, weight: number}[]},
 *   transaction_ttl_ms: number | bigint}}
 */
export function normalizeMultisigSpecPayload(value, label = "multisig spec") {
  const spec = exactRecord(value, ["policy", "transaction_ttl_ms"], label);
  const policy = exactRecord(spec.policy, ["version", "threshold", "members"], `${label}.policy`);
  if (policy.version !== 1) {
    throw new TypeError(`${label}.policy.version must be 1`);
  }
  const threshold = positiveInteger(policy.threshold, U16_MAX, `${label}.policy.threshold`);
  if (!Array.isArray(policy.members) || policy.members.length === 0) {
    throw new TypeError(`${label}.policy.members must be a non-empty array`);
  }
  let totalWeight = 0;
  const members = policy.members.map((member, index) => {
    const context = `${label}.policy.members[${index}]`;
    const entry = exactRecord(member, ["public_key", "weight"], context);
    if (typeof entry.public_key !== "string" || !/^[0-9a-f]+(?:[A-F][0-9A-F]*)?$/.test(entry.public_key)) {
      throw new TypeError(`${context}.public_key must be a public key multihash`);
    }
    const weight = positiveInteger(entry.weight, U16_MAX, `${context}.weight`);
    totalWeight += weight;
    return { public_key: entry.public_key, weight };
  });
  if (totalWeight < threshold) {
    throw new TypeError(`${label}.policy.threshold exceeds the members' total weight`);
  }
  return {
    policy: { version: 1, threshold, members },
    transaction_ttl_ms: positiveInteger(spec.transaction_ttl_ms, U64_MAX, `${label}.transaction_ttl_ms`),
  };
}
