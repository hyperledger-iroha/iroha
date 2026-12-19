import { AccountAddressError, AccountAddressErrorCode } from "./addressErrors.js";
import {
  AccountIdBytes,
  AccountIdCommitmentError,
  AccountIdCommitmentInputError,
  AccountIdCommitmentInputReason,
  algorithmOfAccountCurveId,
  canonicalMultisigMembers,
} from "./accountIdCommitment.js";
import { curveIdFromAlgorithm, curveIdToAlgorithm, ensureCurveIdEnabled, normalizeBytes } from "./addressPrimitives.js";
export { AccountAddressError, AccountAddressErrorCode } from "./addressErrors.js";
"use strict";

import {
  JS_TYPE_BIGINT,
  JS_TYPE_NUMBER,
  JS_TYPE_OBJECT,
  JS_TYPE_STRING,
} from "./commonLiterals.js";
import { CRYPTO_ALGORITHMS } from "./cryptoAlgorithms.js";
import { assertValidEd25519PublicKey } from "./ed25519Strict.js";
import { defaultNativeRuntime, resolveNativeRuntimeBinding } from "./nativeRuntime.js";
import {
  CurveId,
  getCurveEntryById,
} from "./curveRegistry.js";
const DEFAULT_I105_DISCRIMINANT = 0x02f1;
const I105_DISCRIMINANT_MAX = 0xffff;
const INVALID_ADDRESS_LENGTH_MESSAGE = "invalid length for address payload";
const CANONICAL_I105_REQUIRED_MESSAGE = "account address literals must use canonical I105 form";
const I105_STRING_MESSAGE = "i105 address must be a string";
const encoder = new TextEncoder();
const I105_WARNING =
  "i105 addresses use the canonical I105 alphabet: Base58 plus the 47 half-width katakana from the Iroha poem. Render and validate them with the intended chain discriminant.";

const HEX_BODY_RE = /^[0-9a-fA-F]+$/;
const SM2_DEFAULT_DISTINGUISHED_ID = "1234567812345678";

const ED25519_FIELD_MODULUS = BigInt("0x7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffed");







function ed25519CanonicalYCoordinate(keyBytes) {
  const copy = Uint8Array.from(keyBytes);
  copy[copy.length - 1] &= 0x7f;
  let acc = 0n;
  for (let index = copy.length - 1; index >= 0; index -= 1) {
    acc = (acc << 8n) | BigInt(copy[index]);
  }
  return acc;
}

function assertEd25519CanonicalEncoding(keyBytes, context) {
  const y = ed25519CanonicalYCoordinate(keyBytes);
  if (y >= ED25519_FIELD_MODULUS) {
    throw new AccountAddressError(
      AccountAddressErrorCode.INVALID_PUBLIC_KEY,
      `non-canonical ed25519 ${context}`,
      { details: { curveId: CurveId.ED25519 } },
    );
  }
}


function validatePublicKeyForCurve(curveId, keyBytes, context = "public key") {
  validatePublicKeyShapeForCurve(curveId, keyBytes, context);
  const canonical = curveId === CurveId.SM2 && keyBytes.length === getCurveEntryById(CurveId.SM2).publicKeyLength
    ? canonicalSm2Payload(keyBytes)
    : keyBytes;
  assertNativePublicKey(curveId, canonical);
}

// Local checks provide precise input errors. Only the Rust codec admits a key
// or complete controller; these checks never authorize an account on their own.
export function validatePublicKeyShapeForCurve(curveId, keyBytes, context = "public key") {
  const entry = ensureCurveIdEnabled(curveId, context);
  if (entry.id === CurveId.SM2) {
    const rawSm2Length = entry.publicKeyLength;
    if (keyBytes.length === rawSm2Length) {
      return;
    }
    if (keyBytes.length >= 2 + rawSm2Length) {
      const distidLength = (keyBytes[0] << 8) | keyBytes[1];
      if (keyBytes.length === 2 + distidLength + rawSm2Length) {
        return;
      }
    }
    throw new AccountAddressError(
      AccountAddressErrorCode.INVALID_PUBLIC_KEY,
      `invalid ${entry.algorithm} ${context}: expected raw ${rawSm2Length}-byte SEC1 data or canonical payload`,
      { details: { curveId: entry.id, length: keyBytes.length, expectedLength: rawSm2Length } },
    );
  }
  const expectedLength = entry.publicKeyLength;
  if (keyBytes.length !== expectedLength) {
    const label = entry.algorithm ?? `curve id ${entry.id}`;
    throw new AccountAddressError(
      AccountAddressErrorCode.INVALID_PUBLIC_KEY,
      `invalid ${label} ${context}: expected ${expectedLength} bytes`,
      { details: { curveId: entry.id, length: keyBytes.length, expectedLength } },
    );
  }
  if (entry.id === CurveId.AIGIS_SIG2_SM3) {
    const coefficients = keyBytes.subarray(32);
    if (coefficients.some((byte) => byte > 236) || coefficients.every((byte) => byte === 0)) {
      throw new AccountAddressError(
        AccountAddressErrorCode.INVALID_PUBLIC_KEY,
        `invalid ${entry.algorithm} ${context}: invalid public polynomial`,
        { details: { curveId: entry.id } },
      );
    }
  }
  if ((entry.id === CurveId.MLDSA || entry.id === CurveId.MLDSA87) && keyBytes.every((byte) => byte === 0)) {
    throw new AccountAddressError(
      AccountAddressErrorCode.INVALID_PUBLIC_KEY,
      `invalid ${entry.algorithm} ${context}: public key must not be all-zero`,
      { details: { curveId: entry.id, length: keyBytes.length, expectedLength } },
    );
  }
  if (entry.id === CurveId.ED25519) {
    assertEd25519CanonicalEncoding(keyBytes, context);
    try {
      assertValidEd25519PublicKey(keyBytes);
    } catch (error) {
      const description =
        error?.code === "small_order"
          ? `ed25519 ${context} is small-order (weak); rejected`
          : `invalid compressed ed25519 ${context}: ${error.message}`;
      throw new AccountAddressError(
        AccountAddressErrorCode.INVALID_PUBLIC_KEY,
        description,
        { details: { curveId: CurveId.ED25519 }, cause: error },
      );
    }
  }
}

function canonicalSm2Payload(keyBytes) {
  const distidBytes = encoder.encode(SM2_DEFAULT_DISTINGUISHED_ID);
  if (distidBytes.length > 0xffff) {
    throw new AccountAddressError(
      AccountAddressErrorCode.INVALID_PUBLIC_KEY,
      "SM2 distid exceeds canonical payload limits",
    );
  }
  const payload = new Uint8Array(2 + distidBytes.length + keyBytes.length);
  payload[0] = (distidBytes.length >> 8) & 0xff;
  payload[1] = distidBytes.length & 0xff;
  payload.set(distidBytes, 2);
  payload.set(keyBytes, 2 + distidBytes.length);
  return payload;
}

function callNativeAddress(method, ...args) {
  return callNativeAddressWithRuntime(defaultNativeRuntime, method, ...args);
}

function callNativeAddressWithRuntime(runtime, method, ...args) {
  const native = resolveNativeRuntimeBinding(runtime);
  if (typeof native[method] !== "function") {
    throw new Error(`Native binding required; ${method} is unavailable`);
  }
  try {
    return native[method](...args);
  } catch (cause) {
    const code = /^([A-Z_][A-Z0-9_]*): /u.exec(cause?.message ?? "")?.[1];
    if (Object.values(AccountAddressErrorCode).includes(code)) {
      const details = {};
      if (code === AccountAddressErrorCode.UNEXPECTED_NETWORK_PREFIX) {
        const match = /expected (\d+), found (\d+)$/u.exec(cause.message);
        if (match) Object.assign(details, { expected: Number(match[1]), found: Number(match[2]) });
      } else if (code === AccountAddressErrorCode.INVALID_I105_CHAR) {
        const match = /invalid character `([\s\S])` in i105 address$/u.exec(cause.message);
        if (match) details.char = match[1];
      }
      throw new AccountAddressError(code, cause.message, { cause, details });
    }
    throw cause;
  }
}

/** @internal Canonical owner facade; the runtime parameter is absent from package exports. */
export function _renderCanonicalAccountAddress(canonical, prefix, runtime) {
  const rendered = callNativeAddressWithRuntime(runtime, "accountAddressRender", canonical, prefix);
  if (
    rendered?.canonicalHex !== `0x${bytesToHex(canonical).toLowerCase()}` ||
    typeof rendered.i105 !== "string"
  ) {
    throw new AccountAddressError(
      AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
      "native address rendering did not preserve the exact canonical identity",
    );
  }
  return rendered.i105;
}

// Rust `CurveId::admit_public_key`, the check account construction performs on
// its key, called on the key alone (specs/account_id_commitment.md section 6.7).
// A refusal carries the account-address error code, as the parser's do.
function assertNativePublicKey(curveId, keyBytes) {
  callNativeAddress("accountPublicKeyAdmit", curveId, Uint8Array.from(keyBytes));
}

function normalizeControllerPublicKeyForCurve(curveId, keyBytes, context = "public key") {
  validatePublicKeyShapeForCurve(curveId, keyBytes, context);
  return curveId === CurveId.SM2 && keyBytes.length === getCurveEntryById(CurveId.SM2).publicKeyLength
    ? canonicalSm2Payload(keyBytes)
    : keyBytes;
}

// The section 2.3 parser and the commitment inputs refuse with stable codes;
// the parser's codes are account-address codes.
function accountIdRefusal(error) {
  if (error instanceof AccountIdCommitmentError) {
    return new AccountAddressError(error.code, error.message, { cause: error });
  }
  if (error instanceof AccountIdCommitmentInputError) {
    return new AccountAddressError(
      AccountAddressErrorCode.INVALID_PUBLIC_KEY,
      `account key cannot be committed: ${error.message}`,
      { cause: error },
    );
  }
  return error;
}

// Policy refusals keep the data model's `MultisigPolicyError` names.
const MULTISIG_POLICY_ERROR_NAMES = new Map([
  [AccountIdCommitmentInputReason.UNSUPPORTED_POLICY_VERSION, "UnsupportedVersion"],
  [AccountIdCommitmentInputReason.MEMBER_COUNT, "EmptyMembers"],
  [AccountIdCommitmentInputReason.ZERO_WEIGHT, "MemberWeightZero"],
  [AccountIdCommitmentInputReason.ZERO_THRESHOLD, "ZeroThreshold"],
  [AccountIdCommitmentInputReason.THRESHOLD_ABOVE_TOTAL_WEIGHT, "ThresholdExceedsTotal"],
  [AccountIdCommitmentInputReason.NON_CANONICAL_MEMBER_ORDER, "DuplicateMember"],
]);

function multisigPolicyRefusal(error) {
  const policyError = MULTISIG_POLICY_ERROR_NAMES.get(error?.reason);
  if (!(error instanceof AccountIdCommitmentInputError) || policyError === undefined) {
    return accountIdRefusal(error);
  }
  return new AccountAddressError(
    AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
    `invalid multisig policy: ${policyError}`,
    { cause: error, details: { policyError } },
  );
}

function parseAccountId(data) {
  try {
    return AccountIdBytes.parse(data);
  } catch (error) {
    throw accountIdRefusal(error);
  }
}

function bytesToHex(bytes) {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("").toUpperCase();
}

const ADDRESS_STATE = new WeakMap();

/**
 * One canonical account ID: the 50-byte commitment of
 * specs/account_id_commitment.md section 2 (a header byte, a curve byte and a
 * 48-byte digest). It carries no key or policy; a carried key is bound by
 * recomputing the ID from it (`accountIdBindsSingleKey`).
 */
export class AccountAddress {
  /** @internal Use the static constructors. */
  constructor(id) {
    if (!(id instanceof AccountIdBytes)) {
      throw new TypeError("AccountAddress is built by its static constructors");
    }
    ADDRESS_STATE.set(this, id);
    Object.freeze(this);
  }

  /** The ID of one admitted key (Rust `AccountId::new`). */
  static fromAccount(options) {
    if (!isPlainObject(options)) {
      throw new TypeError("AccountAddress.fromAccount options must be an object");
    }
    const allowedKeys = new Set(["publicKey", "algorithm"]);
    const extras = Object.keys(options).filter((key) => !allowedKeys.has(key));
    if (extras.length > 0) {
      throw new TypeError(
        `AccountAddress.fromAccount options contains unsupported fields: ${extras.join(", ")}`,
      );
    }
    const { publicKey, algorithm = CRYPTO_ALGORITHMS.ML_DSA } = options;
    const curve = curveIdFromAlgorithm(algorithm);
    const keyBytes = normalizeControllerPublicKeyForCurve(curve, normalizeBytes(publicKey), "public key");
    if (keyBytes.length > 0xffff) {
      throw new AccountAddressError(
        AccountAddressErrorCode.KEY_PAYLOAD_TOO_LONG,
        `key payload too long: ${keyBytes.length} bytes`,
        { details: { length: keyBytes.length } },
      );
    }
    assertNativePublicKey(curve, keyBytes);
    try {
      return new AccountAddress(AccountIdBytes.singleKey(algorithmOfAccountCurveId(curve), keyBytes));
    } catch (error) {
      throw accountIdRefusal(error);
    }
  }

  /**
   * The ID of a multisig policy (Rust `AccountId::new_multisig`): version 1, a
   * threshold from 1 to the total weight and 1 to 65,535 members
   * `{ curve, weight, publicKey }` in any order, each key admitted. The ID
   * commits to the canonical member order, so a repeated key is refused.
   */
  static fromMultisigPolicy(policy) {
    if (!isPlainObject(policy)) {
      throw new TypeError("AccountAddress.fromMultisigPolicy policy must be an object");
    }
    const allowedKeys = new Set(["version", "threshold", "members"]);
    const extras = Object.keys(policy).filter((key) => !allowedKeys.has(key));
    if (extras.length > 0) {
      throw new TypeError(
        `AccountAddress.fromMultisigPolicy policy contains unsupported fields: ${extras.join(", ")}`,
      );
    }
    const { version = 1, threshold, members } = policy;
    if (!Array.isArray(members)) {
      throw new TypeError("multisig policy members must be an array");
    }
    if (members.length > 0xffff) {
      throw new AccountAddressError(
        AccountAddressErrorCode.MULTISIG_MEMBER_OVERFLOW,
        `multisig member overflow: ${members.length} entries exceeds 65535`,
        { details: { count: members.length, limit: 0xffff } },
      );
    }
    const normalized = members.map((member, index) => {
      if (!isPlainObject(member)) {
        throw new TypeError(`multisig member ${index} must be an object`);
      }
      const { curve, weight, publicKey } = member;
      ensureCurveIdEnabled(curve, `multisig member ${index}`);
      const keyBytes = normalizeControllerPublicKeyForCurve(
        curve,
        normalizeBytes(publicKey),
        `multisig member ${index} public key`,
      );
      assertNativePublicKey(curve, keyBytes);
      return { algorithm: curveIdToAlgorithm(curve), publicKey: keyBytes, weight };
    });
    try {
      return new AccountAddress(
        AccountIdBytes.multisig({ version, threshold, members: canonicalMultisigMembers(normalized) }),
      );
    } catch (error) {
      throw multisigPolicyRefusal(error);
    }
  }

  static fromCanonicalBytes(bytes) {
    if (bytes == null) {
      throw new AccountAddressError(AccountAddressErrorCode.INVALID_LENGTH, INVALID_ADDRESS_LENGTH_MESSAGE);
    }
    if (typeof bytes === JS_TYPE_STRING) {
      throw new TypeError("canonical address bytes must be binary data or a numeric byte array");
    }
    return new AccountAddress(parseAccountId(normalizeBytes(bytes)));
  }

  static fromI105(encoded, expectedPrefix) {
    const normalizedExpectedDiscriminant =
      expectedPrefix === undefined
        ? undefined
        : normalizeI105DiscriminantInput(
            expectedPrefix,
            "AccountAddress.fromI105 expectedPrefix",
          );
    const [, canonical] = decodeSupportedI105String(
      encoded,
      normalizedExpectedDiscriminant,
    );
    const address = AccountAddress.fromCanonicalBytes(canonical);
    assertCanonicalI105Literal(encoded, address);
    return address;
  }

  static fromAccountId(accountId, expectedPrefix) {
    return AccountAddress.parseEncoded(accountId, expectedPrefix).address;
  }

  static parseEncoded(input, expectedPrefix) {
    if (typeof input !== JS_TYPE_STRING) {
      throw new TypeError("account address literal must be a string");
    }
    const trimmed = input.trim();
    if (trimmed.length === 0) {
      throw new AccountAddressError(AccountAddressErrorCode.INVALID_LENGTH, INVALID_ADDRESS_LENGTH_MESSAGE);
    }
    if (trimmed !== input) {
      throw new AccountAddressError(
        AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
        CANONICAL_I105_REQUIRED_MESSAGE,
      );
    }
    if (trimmed.includes("@")) {
      throw new AccountAddressError(
        AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
        "account address literals must not include '@domain'; use canonical I105 form",
      );
    }
    if (isCanonicalHexLiteral(trimmed)) {
      throw new AccountAddressError(
        AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
        "canonical hex account addresses are not accepted; use canonical I105 form",
      );
    }
    try {
      const address = AccountAddress.fromI105(trimmed, expectedPrefix);
      return {
        address,
        chainDiscriminant: tryExtractI105Discriminant(trimmed),
      };
    } catch (error) {
      if (error instanceof AccountAddressError) {
        if (error.code !== AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT) {
          throw error;
        }
        throw new AccountAddressError(
          AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
          "unsupported address format",
          { cause: error, details: { causeCode: error.code } },
        );
      }
      throw error;
    }
  }

  /** The 50 ID bytes, as a fresh copy. */
  canonicalBytes() {
    return ADDRESS_STATE.get(this).bytes;
  }

  canonicalHex() {
    return ADDRESS_STATE.get(this).canonicalHex;
  }

  toI105(prefix = DEFAULT_I105_DISCRIMINANT) {
    const normalizedDiscriminant = normalizeI105DiscriminantInput(
      prefix,
      "AccountAddress.toI105 chainDiscriminant",
    );
    return _renderCanonicalAccountAddress(this.canonicalBytes(), normalizedDiscriminant, defaultNativeRuntime);
  }

  toString() {
    return this.toI105();
  }

  /**
   * Convenience helper that returns canonical I105 plus chain discriminant metadata.
   *
   * @param {number|bigint|string} chainDiscriminant - Chain discriminant (defaults to Sora `753`);
   * accepts numeric strings that will be normalized.
   * @returns {{ i105: string, chainDiscriminant: number, i105Warning: string }}
   */
  displayFormats(chainDiscriminant = DEFAULT_I105_DISCRIMINANT) {
    const normalizedDiscriminant = normalizeI105DiscriminantInput(
      chainDiscriminant,
      "AccountAddress.displayFormats chainDiscriminant",
    );
    const i105 = this.toI105(normalizedDiscriminant);
    return Object.freeze({
      i105,
      chainDiscriminant: normalizedDiscriminant,
      i105Warning: I105_WARNING,
    });
  }
}

/**
 * Validate one exact canonical I105 account literal without retaining the
 * complete AccountAddress class surface in leaf authentication bundles.
 *
 * @param {string} input exact I105 account literal.
 * @returns {{canonicalHex: string, chainDiscriminant: number}}
 */
export function parseCanonicalI105AccountLiteral(input) {
  if (typeof input !== JS_TYPE_STRING) {
    throw new TypeError("account address literal must be a string");
  }
  const [chainDiscriminant, canonical] = decodeSupportedI105String(input);
  const id = parseAccountId(canonical);
  if (encodeI105String(chainDiscriminant, id.bytes) !== input) {
    throw new AccountAddressError(
      AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
      CANONICAL_I105_REQUIRED_MESSAGE,
    );
  }
  return {
    canonicalHex: id.canonicalHex,
    chainDiscriminant,
  };
}

function assertCanonicalI105Literal(input, address) {
  if (typeof input !== JS_TYPE_STRING) {
    return;
  }
  const discriminant = tryExtractI105Discriminant(input);
  if (discriminant === undefined) {
    throw new AccountAddressError(
      AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
      CANONICAL_I105_REQUIRED_MESSAGE,
    );
  }
  if (address.toI105(discriminant) !== input) {
    throw new AccountAddressError(
      AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
      CANONICAL_I105_REQUIRED_MESSAGE,
    );
  }
}

function tryExtractI105Discriminant(literal) {
  try {
    const [discriminant] = decodeSupportedI105String(literal);
    return discriminant;
  } catch {
    return undefined;
  }
}

export function encodeI105AccountAddress(canonicalBytes, options = {}) {
  const normalizedOptions = normalizeI105EncodeOptions(
    options,
    "encodeI105AccountAddress",
  );
  const canonical = normalizeBytes(canonicalBytes);
  // The ID is parsed (section 2.3) before it is rendered.
  const address = AccountAddress.fromCanonicalBytes(canonical);
  return encodeI105String(
    normalizedOptions.chainDiscriminant,
    address.canonicalBytes(),
  );
}

export function decodeI105AccountAddress(encoded, options = {}) {
  if (typeof encoded !== JS_TYPE_STRING) {
    throw new TypeError(I105_STRING_MESSAGE);
  }
  const normalizedOptions = normalizeI105DecodeOptions(options);
  const [, canonical] = decodeSupportedI105String(
    encoded,
    normalizedOptions.expectDiscriminant,
  );
  const address = AccountAddress.fromCanonicalBytes(canonical);
  assertCanonicalI105Literal(encoded, address);
  return canonical;
}

function isCanonicalHexLiteral(literal) {
  if (literal.startsWith("0x") || literal.startsWith("0X")) {
    // Honour the hex prefix regardless of body validity so errors stay in the hex path.
    return true;
  }
  const body = literal;
  return body.length > 0 && body.length % 2 === 0 && HEX_BODY_RE.test(body);
}

/**
 * Inspect an account-id literal (canonical I105) and emit canonical encodings.
 *
 * @param {string} literal - Account literal (canonical I105)
 * @param {{ chainDiscriminant?: number, expectDiscriminant?: number }} [options]
 * @returns {{
 *   canonicalHex: string,
 *   i105: { value: string, chainDiscriminant: number },
 *   i105Warning: string
 * }}
 */
export function inspectAccountId(literal, options = {}) {
  if (typeof literal !== JS_TYPE_STRING) {
    throw new TypeError("accountId must be a string");
  }
  const trimmed = literal.trim();
  if (trimmed.length === 0) {
    throw new TypeError("accountId must be a non-empty string");
  }

  if (trimmed.includes("@")) {
    throw new TypeError("accountId must not include '@domain'");
  }

  const normalizedOptions = normalizeInspectAccountOptions(options);
  const { address, chainDiscriminant: detectedDiscriminant } = AccountAddress.parseEncoded(
    literal,
    normalizedOptions.expectDiscriminant,
  );
  const chainDiscriminant =
    normalizedOptions.chainDiscriminant ?? detectedDiscriminant ?? DEFAULT_I105_DISCRIMINANT;

  return Object.freeze({
    canonicalHex: address.canonicalHex(),
    i105: { value: address.toI105(chainDiscriminant), chainDiscriminant },
    i105Warning: I105_WARNING,
  });
}

function normalizeI105EncodeOptions(options, context) {
  if (options === undefined) {
    return { chainDiscriminant: DEFAULT_I105_DISCRIMINANT };
  }
  if (!isPlainObject(options)) {
    throw new TypeError(`${context} options must be an object`);
  }
  const allowedKeys = new Set(["chainDiscriminant"]);
  const extras = Object.keys(options).filter((key) => !allowedKeys.has(key));
  if (extras.length > 0) {
    throw new TypeError(
      `${context} options contains unsupported fields: ${extras.join(", ")}`,
    );
  }
  const chainDiscriminant = Object.prototype.hasOwnProperty.call(options, "chainDiscriminant")
    ? normalizeI105DiscriminantInput(
      options.chainDiscriminant,
      `${context} options.chainDiscriminant`,
    )
    : DEFAULT_I105_DISCRIMINANT;
  return { chainDiscriminant };
}

function normalizeI105DecodeOptions(options) {
  if (options === undefined) {
    return { expectDiscriminant: undefined };
  }
  if (!isPlainObject(options)) {
    throw new TypeError("decodeI105AccountAddress options must be an object");
  }
  const allowedKeys = new Set(["expectDiscriminant"]);
  const extras = Object.keys(options).filter((key) => !allowedKeys.has(key));
  if (extras.length > 0) {
    throw new TypeError(
      `decodeI105AccountAddress options contains unsupported fields: ${extras.join(", ")}`,
    );
  }
  let expectDiscriminant;
  if (Object.prototype.hasOwnProperty.call(options, "expectDiscriminant")) {
    expectDiscriminant = normalizeI105DiscriminantInput(
      options.expectDiscriminant,
      "decodeI105AccountAddress options.expectDiscriminant",
    );
  }
  return { expectDiscriminant };
}

function normalizeInspectAccountOptions(options) {
  if (!isPlainObject(options)) {
    throw new TypeError("inspectAccountId options must be an object");
  }
  const allowedKeys = new Set(["chainDiscriminant", "expectDiscriminant"]);
  const extras = Object.keys(options).filter((key) => !allowedKeys.has(key));
  if (extras.length > 0) {
    throw new TypeError(
      `inspectAccountId options contains unsupported fields: ${extras.join(", ")}`,
    );
  }
  let expectDiscriminant;
  if (Object.prototype.hasOwnProperty.call(options, "expectDiscriminant")) {
    expectDiscriminant = normalizeI105DiscriminantInput(
      options.expectDiscriminant,
      "inspectAccountId expectDiscriminant",
    );
  }
  let chainDiscriminant;
  if (Object.prototype.hasOwnProperty.call(options, "chainDiscriminant")) {
    chainDiscriminant = normalizeI105DiscriminantInput(
      options.chainDiscriminant,
      "inspectAccountId chainDiscriminant",
    );
  }
  return { expectDiscriminant, chainDiscriminant };
}

function isPlainObject(value) {
  if (value === null || typeof value !== JS_TYPE_OBJECT) {
    return false;
  }
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

function normalizeI105DiscriminantInput(value, context = "i105 chain discriminant") {
  if (value === undefined || value === null) {
    throw new AccountAddressError(
      AccountAddressErrorCode.INVALID_I105_DISCRIMINANT,
      `${context} must be an integer between 0 and ${I105_DISCRIMINANT_MAX}`,
    );
  }
  let numeric;
  if (typeof value === JS_TYPE_NUMBER) {
    numeric = value;
  } else if (typeof value === JS_TYPE_BIGINT) {
    numeric = Number(value);
  } else if (typeof value === JS_TYPE_STRING) {
    if (value.trim().length === 0) {
      throw new AccountAddressError(
        AccountAddressErrorCode.INVALID_I105_DISCRIMINANT,
        `${context} must be an integer between 0 and ${I105_DISCRIMINANT_MAX}`,
      );
    }
    numeric = Number(value);
  } else {
    throw new AccountAddressError(
      AccountAddressErrorCode.INVALID_I105_DISCRIMINANT,
      `${context} must be an integer between 0 and ${I105_DISCRIMINANT_MAX}`,
    );
  }
  if (!Number.isFinite(numeric) || !Number.isInteger(numeric)) {
    throw new AccountAddressError(
      AccountAddressErrorCode.INVALID_I105_DISCRIMINANT,
      `${context} must be an integer between 0 and ${I105_DISCRIMINANT_MAX}`,
    );
  }
  if (numeric < 0 || numeric > I105_DISCRIMINANT_MAX) {
    throw new AccountAddressError(
      AccountAddressErrorCode.INVALID_I105_DISCRIMINANT,
      `${context} out of range: ${value}`,
    );
  }
  return numeric;
}



function encodeI105String(discriminant, canonical) {
  const normalizedDiscriminant = normalizeI105DiscriminantInput(
    discriminant,
    "i105 chain discriminant",
  );
  const canonicalBytes = normalizeBytes(canonical);
  return _renderCanonicalAccountAddress(canonicalBytes, normalizedDiscriminant, defaultNativeRuntime);
}

function decodeSupportedI105String(encoded, expectedDiscriminant) {
  return _parseCanonicalAccountAddress(encoded, expectedDiscriminant, defaultNativeRuntime);
}

// The NAPI Buffer may belong to the host realm while the facade runs in a
// browser/test realm. The intrinsic typed-array brand works across realms and
// cannot be forged by an object's Symbol.toStringTag or constructor property.
const typedArrayBrand = Object.getOwnPropertyDescriptor(
  Object.getPrototypeOf(Uint8Array.prototype), Symbol.toStringTag,
).get;

/** @internal Rust owns sentinel boundaries, payload decoding and checksums. */
export function _parseCanonicalAccountAddress(encoded, expectedDiscriminant, runtime) {
  if (typeof encoded !== JS_TYPE_STRING) {
    throw new TypeError(I105_STRING_MESSAGE);
  }
  const expected = expectedDiscriminant === undefined ? undefined :
    normalizeI105DiscriminantInput(expectedDiscriminant, "expected i105 chain discriminant");
  const parsed = callNativeAddressWithRuntime(runtime, "accountAddressParseEncoded", encoded, expected);
  if (
    typedArrayBrand.call(parsed?.canonicalBytes) !== "Uint8Array" ||
    parsed.canonicalBytes.length === 0 ||
    !Number.isInteger(parsed.networkPrefix) || parsed.networkPrefix < 0 ||
    parsed.networkPrefix > I105_DISCRIMINANT_MAX ||
    (expected !== undefined && parsed.networkPrefix !== expected) ||
    _renderCanonicalAccountAddress(parsed.canonicalBytes, parsed.networkPrefix, runtime) !== encoded
  ) {
    throw new AccountAddressError(
      AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
      "native address admission did not preserve the exact I105 identity",
    );
  }
  return [parsed.networkPrefix, Uint8Array.from(parsed.canonicalBytes)];
}

export {
  curveIdFromAlgorithm,
  curveIdToAlgorithm,
  ensureCurveIdEnabled,
  normalizeBytes,
  validatePublicKeyForCurve,
};
