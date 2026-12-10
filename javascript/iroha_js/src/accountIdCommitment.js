// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

// Account ID commitments (specs/account_id_commitment.md): every account ID is the fixed 50 bytes
// `header · curve_id · BLAKE2b-384(preimage)` with personalization `iroha:acct:id:v1`.
//
// TODO(account-id cutover): this module is internal and nothing imports it yet. `AccountAddress`
// still encodes the embedded-controller layout through the native host, which reads a numeric I105
// sentinel under every canonical reading as the Rust owner does. At the flip (native bridge ABI 34)
// account IDs move to `AccountIdBytes`, it is exported with types, and the account-ID owner module
// (`accountId.js`) reads the class from these bytes.

import { blake2b } from "@noble/hashes/blake2.js";

/** Length of every account ID. */
export const ACCOUNT_ID_LENGTH = 50;
/** Length of the commitment digest. */
export const ACCOUNT_ID_DIGEST_LENGTH = 48;
/** Version of the multisig policy payload. */
export const MULTISIG_POLICY_VERSION = 1;
/** The most symbols an I105 payload (the text after its sentinel) may have (section 2.4). */
export const MAX_I105_PAYLOAD_SYMBOLS = 16_384;

const PERSONALIZATION_TEXT = "iroha:acct:id:v1";
const NORM_VERSION = 2;
const MAX_U16 = 0xffff;

/** Account ID classes (spec section 2.2) and their only valid header bytes. */
export const AccountIdClass = Object.freeze({
  SINGLE_KEY: Object.freeze({ name: "single", bits: 0, header: 0x04 }),
  MULTISIG: Object.freeze({ name: "multisig", bits: 1, header: 0x0c }),
  PROTOCOL: Object.freeze({ name: "protocol", bits: 2, header: 0x14 }),
});
const CLASSES_BY_BITS = Object.freeze([
  AccountIdClass.SINGLE_KEY,
  AccountIdClass.MULTISIG,
  AccountIdClass.PROTOCOL,
]);

/** Stable `ERR_*` codes of the ID parser and text decoders (spec sections 2.3 and 2.4). */
export const AccountIdCommitmentErrorCode = Object.freeze({
  INVALID_LENGTH: "ERR_INVALID_LENGTH",
  UNEXPECTED_EXTENSION_FLAG: "ERR_UNEXPECTED_EXTENSION_FLAG",
  UNKNOWN_ADDRESS_CLASS: "ERR_UNKNOWN_ADDRESS_CLASS",
  INVALID_HEADER_VERSION: "ERR_INVALID_HEADER_VERSION",
  INVALID_NORM_VERSION: "ERR_INVALID_NORM_VERSION",
  INVALID_CURVE_BYTE: "ERR_INVALID_CURVE_BYTE",
  INVALID_HEX_ADDRESS: "ERR_INVALID_HEX_ADDRESS",
  CHECKSUM_MISMATCH: "ERR_CHECKSUM_MISMATCH",
  UNEXPECTED_NETWORK_PREFIX: "ERR_UNEXPECTED_NETWORK_PREFIX",
  MISSING_I105_SENTINEL: "ERR_MISSING_I105_SENTINEL",
  I105_TOO_SHORT: "ERR_I105_TOO_SHORT",
  INVALID_I105_CHAR: "ERR_INVALID_I105_CHAR",
  UNSUPPORTED_ADDRESS_FORMAT: "ERR_UNSUPPORTED_ADDRESS_FORMAT",
  DECODE_RESOURCE_LIMIT: "ERR_DECODE_RESOURCE_LIMIT",
});

/** Rejection of account ID bytes or text, carrying one `AccountIdCommitmentErrorCode`. */
export class AccountIdCommitmentError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "AccountIdCommitmentError";
    this.code = code;
  }
}

/**
 * Why a controller cannot be committed to: the framing and policy-shape rules only, since the
 * commitment hashes key bytes without decoding them.
 */
export const AccountIdCommitmentInputReason = Object.freeze({
  UNKNOWN_ALGORITHM: "UnknownAlgorithm",
  KEY_TOO_LONG: "KeyTooLong",
  UNSUPPORTED_POLICY_VERSION: "UnsupportedPolicyVersion",
  MEMBER_COUNT: "MemberCount",
  ZERO_WEIGHT: "ZeroWeight",
  ZERO_THRESHOLD: "ZeroThreshold",
  THRESHOLD_ABOVE_TOTAL_WEIGHT: "ThresholdAboveTotalWeight",
  NON_CANONICAL_MEMBER_ORDER: "NonCanonicalMemberOrder",
});

/** A controller the commitment refuses, carrying one `AccountIdCommitmentInputReason`. */
export class AccountIdCommitmentInputError extends Error {
  constructor(reason, message) {
    super(message);
    this.name = "AccountIdCommitmentInputError";
    this.reason = reason;
  }
}

// Spec section 3.2, by canonical algorithm name. Never the `PublicKey` wire tag.
const CURVE_IDS = Object.freeze([
  ["ed25519", 0x01],
  ["ml-dsa", 0x02],
  ["bls_normal", 0x03],
  ["secp256k1", 0x04],
  ["bls_small", 0x05],
  ["gost3410-2012-256-paramset-a", 0x0a],
  ["gost3410-2012-256-paramset-b", 0x0b],
  ["gost3410-2012-256-paramset-c", 0x0c],
  ["gost3410-2012-512-paramset-a", 0x0d],
  ["gost3410-2012-512-paramset-b", 0x0e],
  ["sm2", 0x0f],
  ["ml-dsa-87", 0x10],
  ["aigis-sig2-sm3", 0x11],
]);
const CURVE_ID_BY_ALGORITHM = new Map(CURVE_IDS);
const ALGORITHM_BY_CURVE_ID = new Map(CURVE_IDS.map(([name, id]) => [id, name]));

/** The 16 personalization bytes, as a fresh copy. */
export function accountIdPersonalization() {
  return new TextEncoder().encode(PERSONALIZATION_TEXT);
}

/** The account curve identifier of a canonical algorithm name, else `undefined`. */
export function accountCurveIdOf(algorithm) {
  return CURVE_ID_BY_ALGORITHM.get(algorithm);
}

/** The canonical algorithm name of an assigned account curve identifier, else `undefined`. */
export function algorithmOfAccountCurveId(curveId) {
  return ALGORITHM_BY_CURVE_ID.get(curveId);
}

/** The 48-byte commitment digest of `preimage` (section 3.1): unkeyed BLAKE2b, zero salt. */
export function accountIdDigest(preimage) {
  return blake2b(requireBytes(preimage, "preimage"), {
    dkLen: ACCOUNT_ID_DIGEST_LENGTH,
    personalization: accountIdPersonalization(),
  });
}

/**
 * The preimage of a single-key ID: the header `0x04`, then the single-key controller payload with
 * the account curve identifier. The key bytes are hashed, not decoded.
 */
export function singleKeyIdPreimage(algorithm, publicKey) {
  const curve = requireCurveId(algorithm);
  const key = requireBytes(publicKey, "publicKey");
  if (key.length > MAX_U16) {
    throw inputError(AccountIdCommitmentInputReason.KEY_TOO_LONG, "public key exceeds 65535 bytes");
  }
  const prefix = key.length <= 0xff
    ? [AccountIdClass.SINGLE_KEY.header, 0x00, curve, key.length]
    : [AccountIdClass.SINGLE_KEY.header, 0x02, curve, ...u16(key.length)];
  return concat([Uint8Array.from(prefix), key]);
}

/**
 * The preimage of a multisig ID: the header `0x0C`, then the multisig controller payload over
 * `members` in the order given. Each member is `{ algorithm, publicKey, weight }`.
 *
 * The policy must pass the shape rules of `MultisigPolicy::validate_canonical_members`: version 1,
 * 1 to 65,535 members strictly increasing in `canonicalMultisigMembers` order (so no key repeats),
 * weights from 1 to 65,535 and a threshold from 1 to the total weight. Members out of canonical
 * order are refused, so no ID is ever computed over a non-canonical member list.
 */
export function multisigIdPreimage({ version, threshold, members }) {
  if (version !== MULTISIG_POLICY_VERSION) {
    throw inputError(
      AccountIdCommitmentInputReason.UNSUPPORTED_POLICY_VERSION,
      `unsupported multisig policy version ${String(version)}`,
    );
  }
  if (!Array.isArray(members) || members.length < 1 || members.length > MAX_U16) {
    throw inputError(AccountIdCommitmentInputReason.MEMBER_COUNT, "multisig needs 1 to 65535 members");
  }
  const normalized = members.map(normalizeMember);
  let totalWeight = 0;
  normalized.forEach((member, index) => {
    if (index > 0 && compareMembers(normalized[index - 1], member) >= 0) {
      throw inputError(
        AccountIdCommitmentInputReason.NON_CANONICAL_MEMBER_ORDER,
        "multisig members must be strictly increasing in canonical order",
      );
    }
    totalWeight += member.weight;
  });
  if (!Number.isInteger(threshold) || threshold < 0 || threshold > MAX_U16) {
    throw new TypeError("threshold must be an integer from 0 to 65535");
  }
  if (threshold === 0) {
    throw inputError(AccountIdCommitmentInputReason.ZERO_THRESHOLD, "multisig threshold is zero");
  }
  if (threshold > totalWeight) {
    throw inputError(
      AccountIdCommitmentInputReason.THRESHOLD_ABOVE_TOTAL_WEIGHT,
      "multisig threshold exceeds the total weight",
    );
  }
  const parts = [
    Uint8Array.from([AccountIdClass.MULTISIG.header, 0x01, version, ...u16(threshold), ...u16(normalized.length)]),
  ];
  for (const member of normalized) {
    parts.push(Uint8Array.from([member.curve, ...u16(member.weight), ...u16(member.publicKey.length)]));
    parts.push(member.publicKey);
  }
  return concat(parts);
}

/**
 * The preimage of a protocol ID: the header `0x14`, the framed `domain`, the field count and the
 * framed `fields`, where a frame is `len:u64 BE · bytes`. `domain` must be one of the versioned
 * constants of the data model's protocol-domain registry.
 */
export function protocolIdPreimage(domain, fields) {
  if (!Array.isArray(fields)) {
    throw new TypeError("fields must be an array of byte arrays");
  }
  const parts = [Uint8Array.of(AccountIdClass.PROTOCOL.header), ...frame(requireBytes(domain, "domain"))];
  parts.push(u64(fields.length));
  fields.forEach((field, index) => parts.push(...frame(requireBytes(field, `fields[${index}]`))));
  return concat(parts);
}

/**
 * `members` in `MultisigPolicy` canonical order: ascending by the algorithm's canonical name in
 * ASCII bytes (a name sorts before any longer name it prefixes), then by key bytes. `PublicKey`
 * wire-tag order differs and must not be used. Returns new member objects.
 */
export function canonicalMultisigMembers(members) {
  return members
    .map(normalizeMember)
    .sort(compareMembers)
    .map(({ algorithm, publicKey, weight }) => ({ algorithm, publicKey: publicKey.slice(), weight }));
}

const ID_STATE = new WeakMap();

/**
 * The 50 bytes of an account ID (spec section 2.2), accepted by the section 2.3 parser. Ordering
 * (`compare`) is the lexicographic order of the bytes: single-key IDs sort before multisig IDs,
 * which sort before protocol IDs.
 */
export class AccountIdBytes {
  constructor(token, bytes) {
    if (token !== ID_STATE) {
      throw new TypeError("use AccountIdBytes.parse or a constructor function");
    }
    ID_STATE.set(this, bytes);
    Object.freeze(this);
  }

  /** The ID of the single key `publicKey` of the canonical `algorithm` name. */
  static singleKey(algorithm, publicKey) {
    const preimage = singleKeyIdPreimage(algorithm, publicKey);
    return assemble(AccountIdClass.SINGLE_KEY, accountCurveIdOf(algorithm), preimage);
  }

  /** The ID of a multisig policy `{ version, threshold, members }`; members in canonical order. */
  static multisig(policy) {
    return assemble(AccountIdClass.MULTISIG, 0, multisigIdPreimage(policy));
  }

  /** The protocol ID derived from a registry `domain` and its `fields`. */
  static protocol(domain, fields) {
    return assemble(AccountIdClass.PROTOCOL, 0, protocolIdPreimage(domain, fields));
  }

  /**
   * Parses exactly one ID (section 2.3). Checks, in order: empty input; the header's extension bit,
   * class, version and normalization version; the length; the curve byte. Nothing else is read:
   * any non-zero curve byte of a single-key ID parses.
   */
  static parse(bytes) {
    const input = requireBytes(bytes, "bytes");
    if (input.length === 0) {
      throw refusal(AccountIdCommitmentErrorCode.INVALID_LENGTH, "account ID is empty");
    }
    const accountClass = headerClass(input[0]);
    if (input.length !== ACCOUNT_ID_LENGTH) {
      throw refusal(
        AccountIdCommitmentErrorCode.INVALID_LENGTH,
        `account ID has ${input.length} bytes, expected ${ACCOUNT_ID_LENGTH}`,
      );
    }
    const curve = input[1];
    if ((accountClass === AccountIdClass.SINGLE_KEY) === (curve === 0)) {
      throw refusal(
        AccountIdCommitmentErrorCode.INVALID_CURVE_BYTE,
        `curve byte 0x${hexByte(curve)} is invalid for a ${accountClass.name} account ID`,
      );
    }
    return new AccountIdBytes(ID_STATE, input.slice());
  }

  /**
   * Parses the canonical hex form (`0x` and lowercase hex), then the bytes. Only a form of exactly
   * 100 digits is decoded; any other digit count gives the parser's error for that many bytes:
   * empty input, then the header byte, then the length.
   */
  static fromCanonicalHex(text) {
    if (typeof text !== "string" || !/^0x(?:[0-9a-f]{2})*$/u.test(text)) {
      throw refusal(
        AccountIdCommitmentErrorCode.INVALID_HEX_ADDRESS,
        "account ID hex must be 0x followed by an even number of lowercase hex digits",
      );
    }
    const digits = text.slice(2);
    if (digits.length !== 2 * ACCOUNT_ID_LENGTH) {
      if (digits.length === 0) {
        throw refusal(AccountIdCommitmentErrorCode.INVALID_LENGTH, "account ID is empty");
      }
      headerClass(Number.parseInt(digits.slice(0, 2), 16));
      throw refusal(
        AccountIdCommitmentErrorCode.INVALID_LENGTH,
        `account ID has ${digits.length / 2} bytes, expected ${ACCOUNT_ID_LENGTH}`,
      );
    }
    const bytes = new Uint8Array(ACCOUNT_ID_LENGTH);
    for (let index = 0; index < bytes.length; index += 1) {
      bytes[index] = Number.parseInt(digits.slice(2 * index, 2 * index + 2), 16);
    }
    return AccountIdBytes.parse(bytes);
  }

  /**
   * Parses an I105 literal under the chain sentinel it carries (section 2.4) and returns
   * `{ discriminant, id }`. A numeric sentinel (`n<decimal>`) is read with each canonical sentinel
   * of one to five digits. Every reading whose payload is no longer than an ID literal's (66
   * symbols) is converted to bytes; of the longer readings only the first that passes the alphabet
   * and length checks is. Two readings that both give an ID are refused with
   * `ERR_UNSUPPORTED_ADDRESS_FORMAT`.
   *
   * Errors: the text errors of section 2.4 (resource bound, alphabet, length, checksum, sentinel)
   * or the parser's errors for the decoded bytes. For a numeric sentinel, the first parser error of
   * a converted reading, else the first reading's text error.
   */
  static fromI105(literal) {
    if (typeof literal !== "string") {
      throw new TypeError("I105 literal must be a string");
    }
    const [discriminant, id] = decodeI105(literal, undefined);
    return Object.freeze({ discriminant, id });
  }

  /**
   * Parses an I105 literal that must carry the sentinel of `expected`. As `fromI105`, except that
   * for a numeric sentinel the reading under `expected`, when the literal carries it, is the one
   * long reading converted, and its text error is reported first. A valid literal of another chain
   * is refused with `ERR_UNEXPECTED_NETWORK_PREFIX`; the prefix is compared only after the literal
   * decodes.
   */
  static fromI105ForDiscriminant(literal, expected) {
    if (typeof literal !== "string") {
      throw new TypeError("I105 literal must be a string");
    }
    requireDiscriminant(expected);
    const [found, id] = decodeI105(literal, expected);
    if (found !== expected) {
      throw refusal(
        AccountIdCommitmentErrorCode.UNEXPECTED_NETWORK_PREFIX,
        `expected chain discriminant ${expected}, found ${found}`,
      );
    }
    return id;
  }

  /** The ID bytes, as a fresh copy. */
  get bytes() {
    return ID_STATE.get(this).slice();
  }

  /** The `AccountIdClass` named by the header. */
  get accountClass() {
    return CLASSES_BY_BITS[(ID_STATE.get(this)[0] >> 3) & 0b11];
  }

  /** The curve byte of a single-key ID; `undefined` for other classes. */
  get curveId() {
    return this.accountClass === AccountIdClass.SINGLE_KEY ? ID_STATE.get(this)[1] : undefined;
  }

  /**
   * The canonical algorithm name of a single-key ID's curve byte; `undefined` for other classes and
   * for a curve byte no algorithm has (such an ID parses, section 2.3).
   */
  get singleKeyAlgorithm() {
    const curve = this.curveId;
    return curve === undefined ? undefined : algorithmOfAccountCurveId(curve);
  }

  /** The commitment digest, the last 48 bytes, as a fresh copy. */
  get digest() {
    return ID_STATE.get(this).slice(2);
  }

  /** The canonical hex form: `0x` and 100 lowercase hex digits. */
  get canonicalHex() {
    return `0x${Array.from(ID_STATE.get(this), hexByte).join("")}`;
  }

  /**
   * The I105 literal for `chainDiscriminant` (section 2.4): the sentinel, the base-105 digits of the
   * ID bytes and the Bech32m checksum over hrp `snx`.
   */
  toI105(chainDiscriminant) {
    requireDiscriminant(chainDiscriminant);
    const bytes = ID_STATE.get(this);
    const digits = [...base105Digits(bytes), ...checksum(bytes)];
    return sentinelOf(chainDiscriminant) + digits.map((digit) => SYMBOLS[digit]).join("");
  }

  /** Whether `other` is an `AccountIdBytes` with the same bytes. */
  equals(other) {
    return other instanceof AccountIdBytes && compareBytes(ID_STATE.get(this), ID_STATE.get(other)) === 0;
  }

  /** Negative, zero or positive as `this` sorts before, with or after `other`. */
  compare(other) {
    if (!(other instanceof AccountIdBytes)) {
      throw new TypeError("can only compare with another AccountIdBytes");
    }
    return compareBytes(ID_STATE.get(this), ID_STATE.get(other));
  }

  toString() {
    return `AccountIdBytes(${this.canonicalHex})`;
  }
}

function assemble(accountClass, curve, preimage) {
  const id = new Uint8Array(ACCOUNT_ID_LENGTH);
  id[0] = accountClass.header;
  id[1] = curve;
  id.set(accountIdDigest(preimage), 2);
  return new AccountIdBytes(ID_STATE, id);
}

// Section 2.3 steps on the header byte: extension bit, class, version, normalization version.
function headerClass(header) {
  if ((header & 1) !== 0) {
    throw refusal(AccountIdCommitmentErrorCode.UNEXPECTED_EXTENSION_FLAG, "account ID header sets the extension bit");
  }
  const bits = (header >> 3) & 0b11;
  const accountClass = CLASSES_BY_BITS[bits];
  if (accountClass === undefined) {
    throw refusal(AccountIdCommitmentErrorCode.UNKNOWN_ADDRESS_CLASS, `unknown account ID class ${bits}`);
  }
  const version = header >> 5;
  if (version !== 0) {
    throw refusal(AccountIdCommitmentErrorCode.INVALID_HEADER_VERSION, `unsupported header version ${version}`);
  }
  const normVersion = (header >> 1) & 0b11;
  if (normVersion !== NORM_VERSION) {
    throw refusal(AccountIdCommitmentErrorCode.INVALID_NORM_VERSION, `unsupported norm version ${normVersion}`);
  }
  return accountClass;
}

function refusal(code, message) {
  return new AccountIdCommitmentError(code, message);
}

function inputError(reason, message) {
  return new AccountIdCommitmentInputError(reason, message);
}

function requireBytes(value, name) {
  if (!(value instanceof Uint8Array)) {
    throw new TypeError(`${name} must be a Uint8Array`);
  }
  return value;
}

function requireCurveId(algorithm) {
  const curve = typeof algorithm === "string" ? accountCurveIdOf(algorithm) : undefined;
  if (curve === undefined) {
    throw inputError(
      AccountIdCommitmentInputReason.UNKNOWN_ALGORITHM,
      `unknown account algorithm ${JSON.stringify(String(algorithm))}`,
    );
  }
  return curve;
}

function requireDiscriminant(value) {
  if (!Number.isInteger(value) || value < 0 || value > MAX_U16) {
    throw new TypeError("chain discriminant must be an integer from 0 to 65535");
  }
}

function normalizeMember(member) {
  if (member === null || typeof member !== "object") {
    throw new TypeError("multisig member must be an object");
  }
  const curve = requireCurveId(member.algorithm);
  const publicKey = requireBytes(member.publicKey, "member.publicKey");
  if (publicKey.length > MAX_U16) {
    throw inputError(AccountIdCommitmentInputReason.KEY_TOO_LONG, "member key exceeds 65535 bytes");
  }
  const { weight } = member;
  if (!Number.isInteger(weight) || weight < 0 || weight > MAX_U16) {
    throw new TypeError("member weight must be an integer from 0 to 65535");
  }
  if (weight === 0) {
    throw inputError(AccountIdCommitmentInputReason.ZERO_WEIGHT, "member weight is zero");
  }
  return { algorithm: member.algorithm, curve, publicKey: publicKey.slice(), weight };
}

function compareMembers(left, right) {
  const byName = compareBytes(new TextEncoder().encode(left.algorithm), new TextEncoder().encode(right.algorithm));
  return byName !== 0 ? byName : compareBytes(left.publicKey, right.publicKey);
}

function compareBytes(left, right) {
  const length = Math.min(left.length, right.length);
  for (let index = 0; index < length; index += 1) {
    if (left[index] !== right[index]) {
      return left[index] - right[index];
    }
  }
  return left.length - right.length;
}

function hexByte(byte) {
  return byte.toString(16).padStart(2, "0");
}

function u16(value) {
  return [(value >> 8) & 0xff, value & 0xff];
}

function u64(value) {
  const out = new Uint8Array(8);
  new DataView(out.buffer).setBigUint64(0, BigInt(value));
  return out;
}

function frame(bytes) {
  return [u64(bytes.length), bytes];
}

function concat(parts) {
  const out = new Uint8Array(parts.reduce((total, part) => total + part.length, 0));
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

// I105 (section 2.4): Base58 followed by the 47 half-width katakana of the Iroha poem.
const CHECKSUM_LENGTH = 6;
const SYMBOLS = Object.freeze([
  ..."123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz",
  ..."ｲﾛﾊﾆﾎﾍﾄﾁﾘﾇﾙｦﾜｶﾖﾀﾚｿﾂﾈﾅﾗﾑｳヰﾉｵｸﾔﾏｹﾌｺｴﾃｱｻｷﾕﾒﾐｼヱﾋﾓｾｽ",
]);
const BASE = SYMBOLS.length;
const LIMB = 2 ** 32;
const SYMBOL_INDEX = new Map(SYMBOLS.map((symbol, index) => [symbol, index]));
const NAMED_SENTINELS = Object.freeze([
  ["sora", 0x02f1],
  ["test", 0x0171],
  ["dev", 0x0000],
]);

const NUMERIC_SENTINEL_PREFIX = "n";
const MAX_NUMERIC_SENTINEL_DIGITS = 5;
// The longest payload of an ID literal: 60 digits of a protocol ID and the checksum.
const LONGEST_ID_PAYLOAD_SYMBOLS = 60 + CHECKSUM_LENGTH;

function sentinelOf(discriminant) {
  const named = NAMED_SENTINELS.find(([, value]) => value === discriminant);
  return named === undefined ? `${NUMERIC_SENTINEL_PREFIX}${discriminant}` : named[0];
}

// The section 2.4 checks that need no base conversion, in order: the resource bound, the alphabet
// and the minimum length. Returns the symbol count; symbols are Unicode code points.
function checkPayload(payload) {
  let symbols = 0;
  for (const _symbol of payload) {
    symbols += 1;
  }
  if (symbols > MAX_I105_PAYLOAD_SYMBOLS) {
    throw refusal(
      AccountIdCommitmentErrorCode.DECODE_RESOURCE_LIMIT,
      `I105 payload has ${symbols} symbols, more than ${MAX_I105_PAYLOAD_SYMBOLS}`,
    );
  }
  for (const symbol of payload) {
    if (!SYMBOL_INDEX.has(symbol)) {
      throw refusal(AccountIdCommitmentErrorCode.INVALID_I105_CHAR, `invalid I105 symbol ${JSON.stringify(symbol)}`);
    }
  }
  if (symbols <= CHECKSUM_LENGTH) {
    throw refusal(AccountIdCommitmentErrorCode.I105_TOO_SHORT, "I105 literal is too short");
  }
  return symbols;
}

// Bytes of an I105 payload (digits, then checksum) whose checksum matches. The parser has not run
// on them yet.
function decodePayload(payload) {
  checkPayload(payload);
  const digits = Array.from(payload, (symbol) => SYMBOL_INDEX.get(symbol));
  const data = bytesOfBase105(digits.slice(0, digits.length - CHECKSUM_LENGTH));
  const expectedChecksum = checksum(data);
  const actualChecksum = digits.slice(digits.length - CHECKSUM_LENGTH);
  if (expectedChecksum.some((value, index) => value !== actualChecksum[index])) {
    throw refusal(AccountIdCommitmentErrorCode.CHECKSUM_MISMATCH, "I105 checksum mismatch");
  }
  return data;
}

// Section 2.4 decoding to `[discriminant, id]`. For a numeric sentinel, `expected` selects the
// reading that is converted and reported first.
function decodeI105(literal, expected) {
  for (const [name, discriminant] of NAMED_SENTINELS) {
    if (literal.startsWith(name)) {
      return [discriminant, AccountIdBytes.parse(decodePayload(literal.slice(name.length)))];
    }
  }
  if (!literal.startsWith(NUMERIC_SENTINEL_PREFIX)) {
    throw refusal(AccountIdCommitmentErrorCode.MISSING_I105_SENTINEL, "I105 literal has no sentinel");
  }
  return decodeNumericI105(literal.slice(NUMERIC_SENTINEL_PREFIX.length), expected);
}

// A canonical numeric sentinel of `digits` decimal digits at the start of `rest` (the text after
// `n`), and the payload after it.
function numericSentinel(rest, digits) {
  const text = rest.slice(0, digits);
  if (text.length !== digits || !/^[0-9]+$/u.test(text)) {
    return undefined;
  }
  const discriminant = Number(text);
  // A leading zero, or a named chain spelled as a number, is not canonical.
  if (discriminant > MAX_U16 || sentinelOf(discriminant) !== NUMERIC_SENTINEL_PREFIX + text) {
    return undefined;
  }
  return [discriminant, rest.slice(digits)];
}

// Reads `rest` under each canonical sentinel of one to five digits (shortest first, so longest
// payload first) and resolves the readings. The resource bound is checked on every reading before
// any conversion. Each payload no longer than an ID literal's is converted. Of the longer ones only
// one is: the reading under `expected` when there is one, otherwise the first that passes the
// alphabet and length checks.
//
// A reading is `{ discriminant, id }`, or why there is no ID: `{ discriminant, refused }` when the
// parser refuses the decoded bytes, `{ discriminant, undecodable }` when the payload does not
// decode, `{ discriminant, unread: true }` for a payload longer than any ID literal's that was not
// converted.
function decodeNumericI105(rest, expected) {
  const candidates = Array.from({ length: MAX_NUMERIC_SENTINEL_DIGITS }, (_, index) =>
    numericSentinel(rest, index + 1),
  );
  const checks = candidates.map((candidate) => {
    if (candidate === undefined) {
      return undefined;
    }
    try {
      return { symbols: checkPayload(candidate[1]) };
    } catch (error) {
      return { error: textError(error) };
    }
  });
  const limit = checks.find(
    (check) => check?.error?.code === AccountIdCommitmentErrorCode.DECODE_RESOURCE_LIMIT,
  );
  if (limit !== undefined) {
    throw limit.error;
  }
  const long = (index) => (checks[index]?.symbols ?? 0) > LONGEST_ID_PAYLOAD_SYMBOLS;
  const preferred = candidates.findIndex((candidate) => candidate !== undefined && candidate[0] === expected);
  const convertedLong = preferred >= 0 && long(preferred) ? preferred : checks.findIndex((_, index) => long(index));
  const readings = candidates.map((candidate, index) => {
    if (candidate === undefined) {
      return undefined;
    }
    const [discriminant, payload] = candidate;
    const check = checks[index];
    if (check.error !== undefined) {
      return { discriminant, undecodable: check.error };
    }
    if (long(index) && index !== convertedLong) {
      return { discriminant, unread: true };
    }
    let data;
    try {
      data = decodePayload(payload);
    } catch (error) {
      return { discriminant, undecodable: textError(error) };
    }
    try {
      return { discriminant, id: AccountIdBytes.parse(data) };
    } catch (error) {
      return { discriminant, refused: textError(error) };
    }
  });
  return resolveNumericReadings(readings, expected);
}

// The result of a numeric-sentinel literal's readings, shortest sentinel first: its one ID; two IDs
// are ambiguous; otherwise the text error of the reading under `expected`, the first parser error,
// the first text error.
function resolveNumericReadings(readings, expected) {
  const present = readings.filter((reading) => reading !== undefined);
  const decoded = present.filter((reading) => reading.id !== undefined);
  if (decoded.length > 1) {
    throw refusal(
      AccountIdCommitmentErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
      "I105 literal reads as an ID under two sentinels",
    );
  }
  if (decoded.length === 1) {
    return [decoded[0].discriminant, decoded[0].id];
  }
  const preferred = present.find((reading) => reading.discriminant === expected);
  if (preferred?.undecodable !== undefined) {
    throw preferred.undecodable;
  }
  const refused = present.find((reading) => reading.refused !== undefined);
  if (refused !== undefined) {
    throw refused.refused;
  }
  const undecodable = present.find((reading) => reading.undecodable !== undefined);
  if (undecodable !== undefined) {
    throw undecodable.undecodable;
  }
  throw refusal(AccountIdCommitmentErrorCode.MISSING_I105_SENTINEL, "I105 literal has no sentinel");
}

// Rethrows anything other than a refusal, which no reading can produce.
function textError(error) {
  if (!(error instanceof AccountIdCommitmentError)) {
    throw error;
  }
  return error;
}

function base105Digits(bytes) {
  let zeros = 0;
  while (zeros < bytes.length && bytes[zeros] === 0) {
    zeros += 1;
  }
  let number = Array.from(bytes.subarray(zeros));
  const reversed = [];
  while (number.length > 0) {
    let remainder = 0;
    const quotient = [];
    for (const byte of number) {
      const accumulator = remainder * 256 + byte;
      const digit = Math.floor(accumulator / BASE);
      remainder = accumulator % BASE;
      if (quotient.length > 0 || digit !== 0) {
        quotient.push(digit);
      }
    }
    reversed.push(remainder);
    number = quotient;
  }
  return [...new Array(zeros).fill(0), ...reversed.reverse()];
}

// Bytes of base-105 `digits`, with one zero byte per leading zero digit. The number is kept in
// little-endian 32-bit limbs; a limb times 105 plus a carry stays below 2^39, exact in a double.
function bytesOfBase105(digits) {
  let zeros = 0;
  while (zeros < digits.length && digits[zeros] === 0) {
    zeros += 1;
  }
  const limbs = [];
  for (let index = zeros; index < digits.length; index += 1) {
    let carry = digits[index];
    for (let limb = 0; limb < limbs.length; limb += 1) {
      const value = limbs[limb] * BASE + carry;
      limbs[limb] = value % LIMB;
      carry = Math.floor(value / LIMB);
    }
    if (carry !== 0) {
      limbs.push(carry);
    }
  }
  const bytes = new Array(zeros).fill(0);
  let leading = true;
  for (let limb = limbs.length - 1; limb >= 0; limb -= 1) {
    for (const shift of [24, 16, 8, 0]) {
      const byte = Math.floor(limbs[limb] / 2 ** shift) % 256;
      if (leading && byte === 0) {
        continue;
      }
      leading = false;
      bytes.push(byte);
    }
  }
  return Uint8Array.from(bytes);
}

// Bech32m over hrp `snx` and the bytes regrouped into five-bit values.
function checksum(bytes) {
  const values = [3, 3, 3, 0, 19, 14, 24];
  let accumulator = 0;
  let bits = 0;
  for (const byte of bytes) {
    accumulator = ((accumulator << 8) | byte) & 0xfff;
    bits += 8;
    while (bits >= 5) {
      bits -= 5;
      values.push((accumulator >> bits) & 31);
    }
  }
  if (bits > 0) {
    values.push((accumulator << (5 - bits)) & 31);
  }
  values.push(...new Array(CHECKSUM_LENGTH).fill(0));
  const generators = [0x3b6a57b2, 0x26508e6d, 0x1ea119fa, 0x3d4233dd, 0x2a1462b3];
  let residue = 1;
  for (const value of values) {
    const top = residue >>> 25;
    residue = (((residue & 0x1ffffff) << 5) ^ value) >>> 0;
    generators.forEach((generator, index) => {
      if (((top >>> index) & 1) === 1) {
        residue = (residue ^ generator) >>> 0;
      }
    });
  }
  residue = (residue ^ 0x2bc830a3) >>> 0;
  return Array.from({ length: CHECKSUM_LENGTH }, (_, index) => (residue >>> (5 * (CHECKSUM_LENGTH - 1 - index))) & 31);
}
