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

/** Raised when bytes are not a well-formed account ID of the current layout. */
export class AccountIdLayoutError extends Error {
  constructor(message) {
    super(message);
    this.name = "AccountIdLayoutError";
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

function u16(bytes, offset) {
  return (bytes[offset] << 8) | bytes[offset + 1];
}

/**
 * Read the key or multisig policy out of admitted canonical account-ID bytes.
 * Controller tag 0 is a key with a u8 length, 2 a key longer than 255 bytes with a
 * big-endian u16 length, 1 a multisig policy. The whole input must be consumed.
 * @returns {{kind: "single", curve: number, publicKey: Uint8Array}
 *   | {kind: "multisig", version: number, threshold: number,
 *      members: {curve: number, weight: number, publicKey: Uint8Array}[]}}
 */
export function readAccountController(canonical) {
  const bytes = Uint8Array.from(canonical);
  if (bytes.length < 4) {
    throw new AccountIdLayoutError("invalid account address payload");
  }
  const tag = bytes[1];
  if (tag === 0 || tag === 2) {
    let length;
    let cursor;
    if (tag === 0) {
      length = bytes[3];
      cursor = 4;
    } else {
      if (bytes.length < 5) {
        throw new AccountIdLayoutError("invalid account address payload");
      }
      length = u16(bytes, 3);
      cursor = 5;
      if (length <= 0xff) {
        throw new AccountIdLayoutError(
          "invalid single-key controller: short public keys must use the compact controller tag",
        );
      }
    }
    if (bytes.length - cursor !== length) {
      throw new AccountIdLayoutError("invalid single-key controller");
    }
    return { kind: "single", curve: bytes[2], publicKey: bytes.subarray(cursor) };
  }
  if (tag !== 1) {
    throw new AccountIdLayoutError("invalid account address payload");
  }
  if (bytes.length < 7) {
    throw new AccountIdLayoutError("invalid multisig account width");
  }
  const count = u16(bytes, 5);
  let cursor = 7;
  const members = [];
  for (let index = 0; index < count; index += 1) {
    if (cursor + 5 > bytes.length) {
      throw new AccountIdLayoutError("invalid multisig account width");
    }
    const length = u16(bytes, cursor + 3);
    const start = cursor + 5;
    if (start + length > bytes.length) {
      throw new AccountIdLayoutError("invalid multisig account width");
    }
    members.push({
      curve: bytes[cursor],
      weight: u16(bytes, cursor + 1),
      publicKey: bytes.subarray(start, start + length),
    });
    cursor = start + length;
  }
  if (cursor !== bytes.length) {
    throw new AccountIdLayoutError("invalid multisig account width");
  }
  return { kind: "multisig", version: bytes[2], threshold: u16(bytes, 3), members };
}
