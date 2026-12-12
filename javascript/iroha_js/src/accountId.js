"use strict";

// The JavaScript SDK's one owner of reads out of an account ID and of the
// Norito `AccountId` value (specs/account_id_commitment.md section 6.7), plus
// the account curve to `Algorithm` wire-tag table every hand-written Norito
// `PublicKey` writer uses. An ID is the 50-byte commitment of section 2.3
// (accountIdCommitment.js): a header byte, a curve byte and a 48-byte digest.
// It carries no key or policy, so a carried key is bound by recomputing the ID
// from it. Nothing here loads native code.

import {
  AccountIdBytes,
  AccountIdClass as CommitmentClass,
  AccountIdCommitmentError,
  AccountIdCommitmentInputError,
  algorithmOfAccountCurveId,
} from "./accountIdCommitment.js";
import { CurveId } from "./curveRegistry.js";

export const AccountIdClass = Object.freeze({ SINGLE_KEY: 0, MULTISIG: 1, PROTOCOL: 2 });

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
 * Raised when bytes are not exactly one account ID (section 2.3). `code` is the
 * parser's stable `ERR_*` code.
 */
export class AccountIdLayoutError extends Error {
  constructor(message, code = "ERR_INVALID_LENGTH") {
    super(message);
    this.name = "AccountIdLayoutError";
    this.code = code;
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

function parsed(canonical) {
  if (canonical == null || typeof canonical === "string") {
    throw new TypeError("canonical account-ID bytes must be binary data");
  }
  try {
    return AccountIdBytes.parse(Uint8Array.from(canonical));
  } catch (error) {
    if (error instanceof AccountIdCommitmentError) {
      throw new AccountIdLayoutError(error.message, error.code);
    }
    throw error;
  }
}

/**
 * The canonical 50 ID bytes, parsed (section 2.3), as a fresh copy.
 * @param {ArrayLike<number>} canonical
 * @returns {Uint8Array}
 */
export function accountIdBytes(canonical) {
  return parsed(canonical).bytes;
}

/**
 * `AccountIdClass.SINGLE_KEY`, `MULTISIG` or `PROTOCOL`. The whole ID is parsed,
 * so any malformed input is refused.
 */
export function accountIdClass(canonical) {
  return parsed(canonical).accountClass.bits;
}

/** Whether the account is controlled by one key (Rust `AccountClass::SingleKey`). */
export function isSingleKeyAccountId(canonical) {
  return accountIdClass(canonical) === AccountIdClass.SINGLE_KEY;
}

/**
 * The clear curve byte of a single-key account ID. Throws `AccountIdLayoutError`
 * for any other account.
 * @param {ArrayLike<number>} canonical
 * @returns {number}
 */
export function singleKeyAccountCurve(canonical) {
  const id = parsed(canonical);
  if (id.accountClass !== CommitmentClass.SINGLE_KEY) {
    throw new AccountIdLayoutError("account id is not single-key", "ERR_UNEXPECTED_ACCOUNT_CLASS");
  }
  return id.curveId;
}

/**
 * Whether one key of `curve` controls the account: Rust
 * `AccountId::new(key) == account`, the ID recomputed from the key equals the
 * given bytes. Step W4 and every carried-key check use it
 * (specs/account_id_commitment.md sections 5.3 and 6.2). Any input that is not
 * exactly that ID is `false`; key admission is the caller's.
 * @param {ArrayLike<number>} canonical
 * @param {number} curve
 * @param {ArrayLike<number>} publicKey
 * @returns {boolean}
 */
export function accountIdBindsSingleKey(canonical, curve, publicKey) {
  const algorithm = Number.isInteger(curve) ? algorithmOfAccountCurveId(curve) : undefined;
  if (algorithm === undefined || canonical == null || typeof canonical === "string") {
    return false;
  }
  let bound;
  try {
    bound = AccountIdBytes.singleKey(algorithm, Uint8Array.from(publicKey)).bytes;
  } catch (error) {
    if (error instanceof AccountIdCommitmentInputError || error instanceof TypeError) return false;
    throw error;
  }
  const given = Uint8Array.from(canonical);
  return given.length === bound.length && given.every((byte, index) => byte === bound[index]);
}

/**
 * The Norito `AccountId` payload in the default layout: the `Vec<u8>` of the
 * 50 ID bytes, an 8-byte little-endian count then the bytes (section 2.3). A
 * dense writer uses its varint count instead; the bytes are the same.
 * @param {ArrayLike<number>} canonical
 * @returns {Uint8Array}
 */
export function encodeAccountIdNorito(canonical) {
  const id = parsed(canonical).bytes;
  const out = new Uint8Array(8 + id.length);
  new DataView(out.buffer).setBigUint64(0, BigInt(id.length), true);
  out.set(id, 8);
  return out;
}

/**
 * The canonical ID bytes of a default-layout Norito `AccountId`; the whole
 * input is read. The counted bytes go to the section 2.3 parser, so any count
 * other than 50 gets the parser's error for those bytes.
 * @param {ArrayLike<number>} payload
 * @returns {Uint8Array}
 */
export function decodeAccountIdNorito(payload) {
  const data = Uint8Array.from(payload);
  if (data.length < 8) {
    throw new AccountIdLayoutError("Norito AccountId count is truncated");
  }
  const count = new DataView(data.buffer).getBigUint64(0, true);
  if (count !== BigInt(data.length - 8)) {
    throw new AccountIdLayoutError("Norito AccountId count does not match its bytes");
  }
  return parsed(data.subarray(8)).bytes;
}
