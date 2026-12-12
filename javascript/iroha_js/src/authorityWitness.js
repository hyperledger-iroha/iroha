"use strict";

// The transaction authority witness (specs/account_id_commitment.md section
// 5.2): the controller as algorithm-tagged key bytes, carried as the fourth and
// last field of a `SignedTransaction`. This module is the JavaScript SDK's one
// codec for it. It loads no native code and decodes no key: decoding checks the
// framing and the `Algorithm` wire tag only, as Rust's derived decoder does, and
// `checkAuthorityWitnessStructure` is step W3 (section 5.3). Binding a witness to
// an account (step W4) is the account-ID owner's (`accountIdBindsSingleKey`).
//
// Layouts (`norito.md` "Derived Record Layout", "Dense layout"): `Single` is
// variant 0 and `Multisig` variant 1; the variant tag is a little-endian `u32`
// in the current layout and a varint in the dense layout; every record field is
// framed with a compact length; `algorithm` is the `iroha_crypto::Algorithm`
// wire tag in its field, encoded as the variant tag is; `key` is a `Vec<u8>`,
// a `u64` count (a varint when dense) then the raw bytes; the member count is a
// `u64` (a varint when dense); `version` is one byte and `threshold` and
// `weight` are little-endian `u16`.

import { Buffer } from "buffer";

import { accountCurveForWireTag, accountCurveWireTag } from "./accountId.js";
import {
  AccountIdCommitmentInputError,
  multisigIdPreimage,
} from "./accountIdCommitment.js";
import {
  canonicalCurveAlgorithm,
  getCurveEntryByAlgorithm,
  getCurveEntryByPublicKeyMulticodec,
} from "./curveRegistry.js";

/** Largest structurally valid public-key payload (Rust `MAX_PUBLIC_KEY_PAYLOAD_BYTES`). */
export const MAX_WITNESS_PUBLIC_KEY_BYTES = 2 + Math.floor(0xffff / 8) + 65;

/**
 * Largest current-layout encoding of a single-key witness that passes step W3,
 * with the compact length that frames it as a record field: field prefix (3),
 * variant tag (4), framed algorithm (1 + 4), key field prefix (3), key count (8)
 * and the key.
 */
export const MAX_SINGLE_AUTHORITY_WITNESS_FIELD_BYTES = 3 + 4 + 5 + 3 + 8 + MAX_WITNESS_PUBLIC_KEY_BYTES;

export const AuthorityWitnessErrorCode = Object.freeze({
  /** Framing, variant tag, algorithm tag or a trailing byte. */
  MALFORMED: "malformed_witness",
  /** A key outside its algorithm's structural envelope (`MalformedKey`). */
  MALFORMED_KEY: "malformed_key",
  /** A multisig shape rule (`Policy`). */
  POLICY: "policy",
});

export class AuthorityWitnessError extends TypeError {
  constructor(code, message) {
    super(message);
    this.name = "AuthorityWitnessError";
    this.code = code;
  }
}

const LAYOUTS = new Set(["current", "dense"]);

function fail(code, message) {
  throw new AuthorityWitnessError(code, message);
}

function requireLayout(layout) {
  if (!LAYOUTS.has(layout)) {
    throw new TypeError("authority witness layout must be current or dense");
  }
  return layout;
}

function varint(value) {
  let remaining = BigInt(value);
  const out = [];
  do {
    let byte = Number(remaining & 0x7fn);
    remaining >>= 7n;
    if (remaining !== 0n) byte |= 0x80;
    out.push(byte);
  } while (remaining !== 0n);
  return Buffer.from(out);
}

function u16le(value) {
  const out = Buffer.alloc(2);
  out.writeUInt16LE(value, 0);
  return out;
}

function u32le(value) {
  const out = Buffer.alloc(4);
  out.writeUInt32LE(value, 0);
  return out;
}

function u64le(value) {
  const out = Buffer.alloc(8);
  out.writeBigUInt64LE(BigInt(value), 0);
  return out;
}

function field(payload) {
  return Buffer.concat([varint(payload.length), payload]);
}

function tag(value, layout) {
  return layout === "dense" ? varint(value) : u32le(value);
}

function count(value, layout) {
  return layout === "dense" ? varint(value) : u64le(value);
}

function bytesOf(value, context) {
  if (Buffer.isBuffer(value)) return Buffer.from(value);
  if (value instanceof Uint8Array) return Buffer.from(value.buffer, value.byteOffset, value.byteLength);
  if (Array.isArray(value)) return Buffer.from(value);
  throw new TypeError(`${context} must be bytes`);
}

/** The `Algorithm` wire tag of a canonical algorithm name; throws for any other name. */
function wireTagOf(algorithm, context) {
  const curve = getCurveEntryByAlgorithm(algorithm)?.id;
  const wireTag = curve === undefined ? undefined : accountCurveWireTag(curve);
  if (wireTag === undefined) {
    throw new TypeError(`${context} is not a supported algorithm`);
  }
  return wireTag;
}

/** The canonical algorithm name of an `Algorithm` wire tag, or `undefined`. */
function algorithmOfWireTag(wireTag) {
  const curve = accountCurveForWireTag(wireTag);
  return curve === undefined ? undefined : canonicalCurveAlgorithm(curve) ?? undefined;
}

function single(algorithm, publicKey) {
  return Object.freeze({ kind: "single", algorithm, publicKey: Uint8Array.from(publicKey) });
}

function member(algorithm, publicKey, weight) {
  return Object.freeze({ algorithm, publicKey: Uint8Array.from(publicKey), weight });
}

/** A single-key witness: `{ kind: "single", algorithm, publicKey }`. */
export function singleAuthorityWitness(algorithm, publicKey) {
  wireTagOf(algorithm, "algorithm");
  return single(algorithm, bytesOf(publicKey, "publicKey"));
}

/**
 * A multisig witness: `{ kind: "multisig", version, threshold, members }`, each
 * member `{ algorithm, publicKey, weight }`, members in the order given.
 */
export function multisigAuthorityWitness({ version, threshold, members }) {
  if (!Array.isArray(members)) throw new TypeError("members must be an array");
  for (const [name, value, max] of [["version", version, 0xff], ["threshold", threshold, 0xffff]]) {
    if (!Number.isInteger(value) || value < 0 || value > max) {
      throw new TypeError(`${name} must be an integer from 0 to ${max}`);
    }
  }
  const normalized = members.map((entry, index) => {
    if (!Number.isInteger(entry?.weight) || entry.weight < 0 || entry.weight > 0xffff) {
      throw new TypeError(`members[${index}].weight must be an integer from 0 to 65535`);
    }
    wireTagOf(entry.algorithm, `members[${index}].algorithm`);
    return member(entry.algorithm, bytesOf(entry.publicKey, `members[${index}].publicKey`), entry.weight);
  });
  return Object.freeze({ kind: "multisig", version, threshold, members: Object.freeze(normalized) });
}

function encodeKey(publicKey, layout) {
  return field(Buffer.concat([count(publicKey.length, layout), Buffer.from(publicKey)]));
}

function encodeMember(entry, layout) {
  return Buffer.concat([
    field(tag(wireTagOf(entry.algorithm, "member.algorithm"), layout)),
    encodeKey(entry.publicKey, layout),
    field(u16le(entry.weight)),
  ]);
}

/**
 * The bare Norito payload of a witness that passes step W3. A witness that does
 * not is refused: an SDK writes no witness that admission would refuse.
 * @param {{kind: "single", algorithm: string, publicKey: Uint8Array}
 *   | {kind: "multisig", version: number, threshold: number,
 *      members: {algorithm: string, publicKey: Uint8Array, weight: number}[]}} witness
 * @param {{layout?: "current" | "dense"}} [options]
 * @returns {Buffer}
 */
export function encodeAuthorityWitness(witness, { layout = "current" } = {}) {
  requireLayout(layout);
  checkAuthorityWitnessStructure(witness);
  if (witness.kind === "single") {
    return Buffer.concat([
      tag(0, layout),
      field(tag(wireTagOf(witness.algorithm, "algorithm"), layout)),
      encodeKey(witness.publicKey, layout),
    ]);
  }
  const members = Buffer.concat([
    count(witness.members.length, layout),
    ...witness.members.map((entry) => field(encodeMember(entry, layout))),
  ]);
  const record = Buffer.concat([
    field(Buffer.of(witness.version)),
    field(u16le(witness.threshold)),
    field(members),
  ]);
  return Buffer.concat([tag(1, layout), field(record)]);
}

class Reader {
  constructor(bytes, context, layout) {
    this.bytes = bytes;
    this.context = context;
    this.layout = layout;
    this.offset = 0;
  }

  take(length, what) {
    if (!Number.isSafeInteger(length) || length < 0 || this.offset + length > this.bytes.length) {
      fail(AuthorityWitnessErrorCode.MALFORMED, `${this.context}.${what} is truncated`);
    }
    const out = this.bytes.subarray(this.offset, this.offset + length);
    this.offset += length;
    return out;
  }

  varint(what) {
    const start = this.offset;
    let value = 0n;
    let shift = 0n;
    for (let index = 0; index < 10; index += 1) {
      const byte = this.take(1, what)[0];
      value |= BigInt(byte & 0x7f) << shift;
      if ((byte & 0x80) === 0) {
        if (!varint(value).equals(this.bytes.subarray(start, this.offset))) {
          fail(AuthorityWitnessErrorCode.MALFORMED, `${this.context}.${what} is not a shortest varint`);
        }
        if (value > BigInt(Number.MAX_SAFE_INTEGER)) {
          fail(AuthorityWitnessErrorCode.MALFORMED, `${this.context}.${what} is too large`);
        }
        return Number(value);
      }
      shift += 7n;
    }
    fail(AuthorityWitnessErrorCode.MALFORMED, `${this.context}.${what} is not a varint`);
  }

  tag(what) {
    if (this.layout === "dense") {
      const value = this.varint(what);
      if (value > 0xffff_ffff) fail(AuthorityWitnessErrorCode.MALFORMED, `${this.context}.${what} exceeds u32`);
      return value;
    }
    return this.take(4, what).readUInt32LE(0);
  }

  count(what) {
    if (this.layout === "dense") return this.varint(what);
    const value = this.take(8, what).readBigUInt64LE(0);
    if (value > BigInt(Number.MAX_SAFE_INTEGER)) {
      fail(AuthorityWitnessErrorCode.MALFORMED, `${this.context}.${what} is too large`);
    }
    return Number(value);
  }

  field(what) {
    return new Reader(this.take(this.varint(`${what}.length`), what), `${this.context}.${what}`, this.layout);
  }

  end() {
    if (this.offset !== this.bytes.length) {
      fail(AuthorityWitnessErrorCode.MALFORMED, `${this.context} has ${this.bytes.length - this.offset} trailing bytes`);
    }
  }
}

function readAlgorithm(reader) {
  const inner = reader.field("algorithm");
  const wireTag = inner.tag("tag");
  inner.end();
  const algorithm = algorithmOfWireTag(wireTag);
  if (algorithm === undefined) {
    fail(AuthorityWitnessErrorCode.MALFORMED, `${reader.context}.algorithm has unknown wire tag ${wireTag}`);
  }
  return algorithm;
}

function readKey(reader) {
  const inner = reader.field("key");
  const length = inner.count("count");
  const key = inner.take(length, "bytes");
  inner.end();
  return key;
}

function readFixed(reader, what, width) {
  const inner = reader.field(what);
  const value = inner.take(width, "value");
  inner.end();
  return width === 1 ? value[0] : value.readUInt16LE(0);
}

/**
 * Decode one complete bare witness payload. Like Rust's derived decoder it
 * checks the framing and the algorithm wire tag and validates no key and no
 * policy shape; run `checkAuthorityWitnessStructure` (step W3) on the result.
 * @param {Uint8Array} bytes
 * @param {{layout?: "current" | "dense", context?: string}} [options]
 */
export function decodeAuthorityWitness(bytes, { layout = "current", context = "authority witness" } = {}) {
  requireLayout(layout);
  const reader = new Reader(bytesOf(bytes, context), context, layout);
  const variant = reader.tag("variant");
  let witness;
  if (variant === 0) {
    const algorithm = readAlgorithm(reader);
    witness = single(algorithm, readKey(reader));
  } else if (variant === 1) {
    const record = reader.field("policy");
    const version = readFixed(record, "version", 1);
    const threshold = readFixed(record, "threshold", 2);
    const sequence = record.field("members");
    const total = sequence.count("count");
    // A member field takes at least 8 bytes (dense); refuse an impossible
    // count before allocating for it.
    if (total > (sequence.bytes.length - sequence.offset) / 8) {
      fail(AuthorityWitnessErrorCode.MALFORMED, `${context}.members count exceeds its bytes`);
    }
    const members = [];
    for (let index = 0; index < total; index += 1) {
      const entry = sequence.field(`members[${index}]`);
      const algorithm = readAlgorithm(entry);
      const publicKey = readKey(entry);
      const weight = readFixed(entry, "weight", 2);
      entry.end();
      members.push(member(algorithm, publicKey, weight));
    }
    sequence.end();
    record.end();
    witness = Object.freeze({ kind: "multisig", version, threshold, members: Object.freeze(members) });
  } else {
    fail(AuthorityWitnessErrorCode.MALFORMED, `${context} has unknown variant ${variant}`);
  }
  reader.end();
  return witness;
}

function allZero(bytes) {
  return bytes.length > 0 && bytes.every((byte) => byte === 0);
}

const FIXED_KEY_LENGTHS = new Map([
  ["ed25519", 32],
  ["secp256k1", 33],
  ["ml-dsa", 1952],
  ["ml-dsa-87", 2592],
  ["bls_normal", 48],
  ["bls_small", 96],
  ["gost3410-2012-256-paramset-a", 64],
  ["gost3410-2012-256-paramset-b", 64],
  ["gost3410-2012-256-paramset-c", 64],
  ["gost3410-2012-512-paramset-a", 128],
  ["gost3410-2012-512-paramset-b", 128],
]);

/**
 * `iroha_crypto::validate_public_key_structure`: the structural envelope of an
 * `algorithm` key, decoding nothing. Exact length and non-zero material for
 * every fixed-length algorithm, the secp256k1 compression prefix, the
 * Aigis-Sig2-SM3 envelope, and for SM2 the identifier length prefix, the UTF-8
 * identifier, the total length and the SEC1 tag.
 * @returns {boolean}
 */
export function isStructurallyValidPublicKey(algorithm, publicKey) {
  const key = Uint8Array.from(publicKey);
  const fixed = FIXED_KEY_LENGTHS.get(algorithm);
  if (fixed !== undefined) {
    if (key.length !== fixed || allZero(key)) return false;
    return algorithm !== "secp256k1" || key[0] === 0x02 || key[0] === 0x03;
  }
  if (algorithm === "aigis-sig2-sm3") {
    const coefficients = key.subarray(32);
    return key.length === 1312 && coefficients.every((value) => value <= 236) && coefficients.some((value) => value !== 0);
  }
  if (algorithm === "sm2") {
    if (key.length < 2) return false;
    const distidLength = (key[0] << 8) | key[1];
    if (distidLength > Math.floor(0xffff / 8) || key.length !== 2 + distidLength + 65 || key[2 + distidLength] !== 0x04) {
      return false;
    }
    try {
      new TextDecoder("utf-8", { fatal: true }).decode(key.subarray(2, 2 + distidLength));
    } catch {
      return false;
    }
    return true;
  }
  return false;
}

/**
 * Step W3 (section 5.3): a single key passes its algorithm's structural
 * envelope; a multisig witness passes the commitment's shape rules (version 1,
 * 1 to 65,535 members strictly increasing in canonical order, non-zero weights,
 * a non-zero threshold at most the total weight, keys of at most 65,535 bytes),
 * then every member key passes its envelope. Throws `AuthorityWitnessError`
 * with code `malformed_key` or `policy`.
 */
export function checkAuthorityWitnessStructure(witness) {
  if (witness?.kind === "single") {
    if (!isStructurallyValidPublicKey(witness.algorithm, witness.publicKey)) {
      fail(AuthorityWitnessErrorCode.MALFORMED_KEY, `authority witness key is not a structurally valid ${witness.algorithm} key`);
    }
    return;
  }
  if (witness?.kind !== "multisig") {
    throw new TypeError("authority witness must be a single or multisig witness");
  }
  try {
    multisigIdPreimage({ version: witness.version, threshold: witness.threshold, members: witness.members });
  } catch (error) {
    if (error instanceof AccountIdCommitmentInputError) {
      fail(AuthorityWitnessErrorCode.POLICY, `authority witness policy: ${error.message}`);
    }
    throw error;
  }
  witness.members.forEach((entry, index) => {
    if (!isStructurallyValidPublicKey(entry.algorithm, entry.publicKey)) {
      fail(
        AuthorityWitnessErrorCode.MALFORMED_KEY,
        `authority witness member ${index} key is not a structurally valid ${entry.algorithm} key`,
      );
    }
  });
}

/** A key in the canonical `PublicKey` multihash spelling: lowercase header, uppercase payload. */
function publicKeyText(algorithm, publicKey) {
  const code = getCurveEntryByAlgorithm(algorithm)?.publicKeyMulticodec;
  if (code === undefined) {
    throw new TypeError(`${algorithm} is not a supported algorithm`);
  }
  return Buffer.concat([varint(code), varint(publicKey.length)]).toString("hex")
    + Buffer.from(publicKey).toString("hex").toUpperCase();
}

/**
 * The JSON form of a witness that passes step W3 (`specs/account_id_commitment.md`
 * section 11 item 10): the `AccountController` JSON,
 * `{kind: "Single", payload: "<key>"}` or
 * `{kind: "Multisig", payload: {version, threshold, members: [{public_key, weight}]}}`,
 * members in the witness's order and each key in the canonical `PublicKey`
 * multihash spelling. A fee quote request names the witness this way.
 * @param {{kind: "single", algorithm: string, publicKey: Uint8Array}
 *   | {kind: "multisig", version: number, threshold: number,
 *      members: {algorithm: string, publicKey: Uint8Array, weight: number}[]}} witness
 * @returns {{kind: "Single", payload: string}
 *   | {kind: "Multisig", payload: {version: number, threshold: number,
 *      members: {public_key: string, weight: number}[]}}}
 */
export function authorityWitnessJson(witness) {
  checkAuthorityWitnessStructure(witness);
  if (witness.kind === "single") {
    return { kind: "Single", payload: publicKeyText(witness.algorithm, witness.publicKey) };
  }
  return {
    kind: "Multisig",
    payload: {
      version: witness.version,
      threshold: witness.threshold,
      members: witness.members.map((entry) => ({
        public_key: publicKeyText(entry.algorithm, entry.publicKey),
        weight: entry.weight,
      })),
    },
  };
}

function readVarint(bytes, offset, context) {
  let value = 0n;
  for (let shift = 0n, index = offset; index < bytes.length && shift < 64n; shift += 7n, index += 1) {
    const byte = bytes[index];
    value |= BigInt(byte & 0x7f) << shift;
    if ((byte & 0x80) === 0) {
      if (byte === 0 && index !== offset) break;
      return [value, index + 1];
    }
  }
  throw new TypeError(`${context} has an invalid multihash varint`);
}

/** Read a key from the canonical `PublicKey` multihash spelling. */
function parsePublicKeyText(value, context) {
  if (typeof value !== "string" || value.length === 0 || value.length % 2 !== 0
      || !/^[0-9a-fA-F]+$/u.test(value)) {
    throw new TypeError(`${context} must be a canonical public-key multihash`);
  }
  const bytes = Buffer.from(value, "hex");
  const [code, codeEnd] = readVarint(bytes, 0, context);
  const [length, payloadStart] = readVarint(bytes, codeEnd, context);
  const entry = code <= BigInt(Number.MAX_SAFE_INTEGER)
    ? getCurveEntryByPublicKeyMulticodec(Number(code)) : null;
  const publicKey = bytes.subarray(payloadStart);
  if (!entry || length !== BigInt(publicKey.length)
      || value !== publicKeyText(entry.algorithm, publicKey)) {
    throw new TypeError(`${context} must be a canonical public-key multihash`);
  }
  return { algorithm: entry.algorithm, publicKey: Uint8Array.from(publicKey) };
}

function closedJsonRecord(value, keys, context) {
  if (!value || typeof value !== "object" || Array.isArray(value)
      || ![Object.prototype, null].includes(Object.getPrototypeOf(value))
      || Object.keys(value).length !== keys.length || keys.some((key) => !Object.hasOwn(value, key))) {
    throw new TypeError(`${context} must be an object with exactly ${keys.join(", ")}`);
  }
  return value;
}

/**
 * Read a witness from its JSON form ({@link authorityWitnessJson}) and require
 * it to pass step W3, so a request never names a witness admission would
 * refuse. Returns the canonical JSON form.
 * @param {unknown} value
 * @param {string} [context]
 */
export function normalizeAuthorityWitnessJson(value, context = "authority witness") {
  try {
    return readAuthorityWitnessJson(value, context);
  } catch (error) {
    if (error instanceof TypeError && !error.message.startsWith(context)) {
      throw new TypeError(`${context}: ${error.message}`, { cause: error });
    }
    throw error;
  }
}

function readAuthorityWitnessJson(value, context) {
  const record = closedJsonRecord(value, ["kind", "payload"], context);
  let witness;
  if (record.kind === "Single") {
    const key = parsePublicKeyText(record.payload, `${context}.payload`);
    witness = single(key.algorithm, key.publicKey);
  } else if (record.kind === "Multisig") {
    const policy = closedJsonRecord(record.payload, ["version", "threshold", "members"], `${context}.payload`);
    if (!Array.isArray(policy.members)) {
      throw new TypeError(`${context}.payload.members must be an array`);
    }
    witness = multisigAuthorityWitness({
      version: policy.version,
      threshold: policy.threshold,
      members: policy.members.map((entry, index) => {
        const label = `${context}.payload.members[${index}]`;
        const memberRecord = closedJsonRecord(entry, ["public_key", "weight"], label);
        return { ...parsePublicKeyText(memberRecord.public_key, `${label}.public_key`), weight: memberRecord.weight };
      }),
    });
  } else {
    throw new TypeError(`${context}.kind must be Single or Multisig`);
  }
  return authorityWitnessJson(witness);
}
