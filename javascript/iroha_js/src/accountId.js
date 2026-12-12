"use strict";

// The JavaScript SDK's one owner of reads out of an account ID: class, curve,
// key and multisig policy, and the account curve to `Algorithm` wire-tag
// table every hand-written Norito `AccountId` writer uses
// (specs/account_id_commitment.md section 6.7). The Rust native owner admits,
// parses and renders identities; these readers work on canonical bytes it
// already admitted and load no native code.
//
// TODO(account-id flip): until the flip an ID embeds its controller (header
// 0x02 single key, 0x0A multisig). At the flip the class accessor tests header
// 0x04 (accountIdCommitment.js), the key and policy readers are deleted, and
// the Norito writers emit the 50 bytes as one byte-string field.

import { CurveId } from "./curveRegistry.js";

export const AccountIdClass = Object.freeze({ SINGLE_KEY: 0, MULTISIG: 1 });

const HEADER_CLASSES = new Map([
  [0x02, AccountIdClass.SINGLE_KEY],
  [0x0a, AccountIdClass.MULTISIG],
]);

// Account curve identifier -> `iroha_crypto::Algorithm` wire tag, the first byte
// of a Norito `PublicKey`. The numberings differ (spec section 3.2).
export const ACCOUNT_CURVE_WIRE_TAGS = Object.freeze(
  new Map([
    [CurveId.ED25519, 0],
    [CurveId.SECP256K1, 1],
    [CurveId.BLS_NORMAL, 2],
    [CurveId.BLS_SMALL, 3],
    [CurveId.MLDSA, 4],
    [CurveId.GOST_256_A, 5],
    [CurveId.GOST_256_B, 6],
    [CurveId.GOST_256_C, 7],
    [CurveId.GOST_512_A, 8],
    [CurveId.GOST_512_B, 9],
    [CurveId.SM2, 10],
    [CurveId.MLDSA87, 11],
    [CurveId.AIGIS_SIG2_SM3, 12],
  ]),
);

const CURVE_BY_WIRE_TAG = new Map([...ACCOUNT_CURVE_WIRE_TAGS].map(([curve, tag]) => [tag, curve]));

/**
 * Raised when bytes are not a well-formed account ID of the current layout.
 * `reason` is "truncated", "trailing", "short-extended", "unknown-tag",
 * "key-too-long", "too-many-members" or "header", so callers can report the same
 * fault codes they always have.
 */
export class AccountIdLayoutError extends Error {
  constructor(message, reason = "header") {
    super(message);
    this.name = "AccountIdLayoutError";
    this.reason = reason;
  }
}

/** The `Algorithm` wire tag of an account curve identifier, or `undefined`. */
export function accountCurveWireTag(curve) {
  return ACCOUNT_CURVE_WIRE_TAGS.get(Number(curve));
}

/** The account curve identifier of an `Algorithm` wire tag, or `undefined`. */
export function accountCurveForWireTag(tag) {
  return CURVE_BY_WIRE_TAG.get(Number(tag));
}

/**
 * `AccountIdClass.SINGLE_KEY` or `AccountIdClass.MULTISIG`, read from the header.
 * A single-key account is single-key whatever its curve or key width; the compact
 * and extended controller tags are a width detail, not a class.
 */
export function accountIdClass(canonical) {
  const accountClass = canonical?.length ? HEADER_CLASSES.get(canonical[0]) : undefined;
  if (accountClass === undefined) {
    throw new AccountIdLayoutError("unsupported account id header");
  }
  return accountClass;
}

/** Whether the account is controlled by one key (Rust `AccountClass::SingleKey`). */
export function isSingleKeyAccountId(canonical) {
  return accountIdClass(canonical) === AccountIdClass.SINGLE_KEY;
}

/**
 * The curve of a single-key account, read from admitted canonical ID bytes.
 * Throws `AccountIdLayoutError` for any other account.
 *
 * TODO(account-id flip): the curve is the ID's clear curve byte (byte 1).
 * @param {ArrayLike<number>} canonical
 * @returns {number}
 */
export function singleKeyAccountCurve(canonical) {
  if (!isSingleKeyAccountId(canonical)) {
    throw new AccountIdLayoutError("account id is not single-key");
  }
  return readAccountController(canonical).curve;
}

/**
 * Whether one key of `curve` controls the account: Rust
 * `AccountId::new(key) == account`, the binding step W4 and every carried key
 * check use (specs/account_id_commitment.md sections 5.3 and 6.2). Any input
 * that is not a single-key account bound to exactly these key bytes is
 * `false`; key admission is the caller's.
 *
 * TODO(account-id flip): compare with the commitment
 * `AccountIdBytes.singleKey(curve, key)`.
 * @param {ArrayLike<number>} canonical
 * @param {number} curve
 * @param {ArrayLike<number>} publicKey
 * @returns {boolean}
 */
export function accountIdBindsSingleKey(canonical, curve, publicKey) {
  let controller;
  try {
    if (!isSingleKeyAccountId(canonical)) return false;
    controller = readAccountController(canonical);
  } catch (error) {
    if (error instanceof AccountIdLayoutError) return false;
    throw error;
  }
  const key = Uint8Array.from(publicKey);
  return (
    controller.curve === Number(curve) &&
    controller.publicKey.length === key.length &&
    controller.publicKey.every((byte, index) => byte === key[index])
  );
}

function u16(bytes, offset) {
  return (bytes[offset] << 8) | bytes[offset + 1];
}

const PAYLOAD_FAULT = "invalid account address payload";
const SINGLE_KEY_FAULT = "invalid single-key controller";
const MULTISIG_FAULT = "invalid multisig account width";

/**
 * Read the key or multisig policy that follows the header, in the order Rust's
 * `decode::controller` reads it: a missing byte or an unknown tag where the walk
 * meets it, and `checkCurve(curve)` as each curve byte is read, before anything
 * after that byte is checked. Bytes after the controller are not a fault here;
 * `end` is where the controller ends, so a caller can check keys and the policy
 * before trailing bytes, as Rust does.
 * Controller tag 0 is a key with a u8 length, 2 a key longer than 255 bytes with a
 * big-endian u16 length, 1 a multisig policy.
 * @param {ArrayLike<number>} canonical
 * @param {{checkCurve?: (curve: number) => void}} [options]
 * @returns {{controller: {kind: "single", curve: number, publicKey: Uint8Array}
 *   | {kind: "multisig", version: number, threshold: number,
 *      members: {curve: number, weight: number, publicKey: Uint8Array}[]}, end: number}}
 */
export function readAccountControllerPrefix(canonical, { checkCurve } = {}) {
  const bytes = Uint8Array.from(canonical);
  if (bytes.length < 2) {
    throw new AccountIdLayoutError(PAYLOAD_FAULT, "truncated");
  }
  const tag = bytes[1];
  if (tag !== 0 && tag !== 1 && tag !== 2) {
    throw new AccountIdLayoutError(PAYLOAD_FAULT, "unknown-tag");
  }
  if (tag === 1) {
    return readMultisigController(bytes, checkCurve);
  }
  if (bytes.length < 3) {
    throw new AccountIdLayoutError(PAYLOAD_FAULT, "truncated");
  }
  checkCurve?.(bytes[2]);
  let length;
  let cursor;
  if (tag === 0) {
    if (bytes.length < 4) {
      throw new AccountIdLayoutError(PAYLOAD_FAULT, "truncated");
    }
    length = bytes[3];
    cursor = 4;
  } else {
    if (bytes.length < 5) {
      throw new AccountIdLayoutError(PAYLOAD_FAULT, "truncated");
    }
    length = u16(bytes, 3);
    cursor = 5;
    if (length <= 0xff) {
      throw new AccountIdLayoutError(
        "invalid single-key controller: short public keys must use the compact controller tag",
        "short-extended",
      );
    }
  }
  if (bytes.length - cursor < length) {
    throw new AccountIdLayoutError(SINGLE_KEY_FAULT, "truncated");
  }
  return {
    controller: { kind: "single", curve: bytes[2], publicKey: bytes.subarray(cursor, cursor + length) },
    end: cursor + length,
  };
}

function readMultisigController(bytes, checkCurve) {
  if (bytes.length < 4) {
    throw new AccountIdLayoutError(PAYLOAD_FAULT, "truncated");
  }
  if (bytes.length < 7) {
    throw new AccountIdLayoutError(MULTISIG_FAULT, "truncated");
  }
  const count = u16(bytes, 5);
  let cursor = 7;
  const members = [];
  for (let index = 0; index < count; index += 1) {
    if (cursor >= bytes.length) {
      throw new AccountIdLayoutError(MULTISIG_FAULT, "truncated");
    }
    checkCurve?.(bytes[cursor]);
    if (cursor + 5 > bytes.length) {
      throw new AccountIdLayoutError(MULTISIG_FAULT, "truncated");
    }
    const length = u16(bytes, cursor + 3);
    const start = cursor + 5;
    if (start + length > bytes.length) {
      throw new AccountIdLayoutError(MULTISIG_FAULT, "truncated");
    }
    members.push({
      curve: bytes[cursor],
      weight: u16(bytes, cursor + 1),
      publicKey: bytes.subarray(start, start + length),
    });
    cursor = start + length;
  }
  return {
    controller: { kind: "multisig", version: bytes[2], threshold: u16(bytes, 3), members },
    end: cursor,
  };
}

/**
 * Read the key or multisig policy out of admitted canonical account-ID bytes; the
 * whole input must be the controller.
 * @returns {{kind: "single", curve: number, publicKey: Uint8Array}
 *   | {kind: "multisig", version: number, threshold: number,
 *      members: {curve: number, weight: number, publicKey: Uint8Array}[]}}
 */
export function readAccountController(canonical) {
  const { controller, end } = readAccountControllerPrefix(canonical);
  if (end !== canonical.length) {
    throw new AccountIdLayoutError(
      controller.kind === "single" ? SINGLE_KEY_FAULT : MULTISIG_FAULT,
      "trailing",
    );
  }
  return controller;
}

function pushU16(out, value) {
  out.push((value >> 8) & 0xff, value & 0xff);
}

/**
 * Write the controller bytes that follow the header: the inverse of
 * `readAccountController`. A key longer than 255 bytes takes the extended tag 2.
 * Callers validate curves, keys, weights and thresholds; this only lays them out.
 * @param {{kind: "single", curve: number, publicKey: Uint8Array}
 *   | {kind: "multisig", version: number, threshold: number,
 *      members: {curve: number, weight: number, publicKey: Uint8Array}[]}} controller
 * @returns {Uint8Array}
 */
export function encodeAccountController(controller) {
  if (controller.kind === "single") {
    const key = Uint8Array.from(controller.publicKey);
    if (key.length > 0xffff) {
      throw new AccountIdLayoutError("single-key controller key exceeds 65535 bytes", "key-too-long");
    }
    const extended = key.length > 0xff;
    const out = [extended ? 2 : 0, controller.curve];
    if (extended) {
      pushU16(out, key.length);
    } else {
      out.push(key.length);
    }
    const prefix = Uint8Array.from(out);
    const result = new Uint8Array(prefix.length + key.length);
    result.set(prefix, 0);
    result.set(key, prefix.length);
    return result;
  }
  if (controller.members.length > 0xffff) {
    throw new AccountIdLayoutError("multisig policy exceeds 65535 members", "too-many-members");
  }
  const out = [1, controller.version];
  pushU16(out, controller.threshold);
  pushU16(out, controller.members.length);
  for (const member of controller.members) {
    const key = Uint8Array.from(member.publicKey);
    if (key.length > 0xffff) {
      throw new AccountIdLayoutError("multisig member key exceeds 65535 bytes", "key-too-long");
    }
    out.push(member.curve);
    pushU16(out, member.weight);
    pushU16(out, key.length);
    for (const byte of key) out.push(byte);
  }
  return Uint8Array.from(out);
}
