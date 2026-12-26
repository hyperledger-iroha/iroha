import { bls12_381 } from "@noble/curves/bls12-381.js";
import { secp256k1 } from "@noble/curves/secp256k1.js";
import { validatePublicKeyShapeForCurve } from "./address.js";
import { CANONICAL_REQUEST_MAX_SIGNATURE_BYTES_V1 } from "./canonicalLimits.js";
import { CurveId, getCurveEntryByPublicKeyMulticodec } from "./curveRegistry.js";
import { computeHashLiteralCrc } from "./hashLiteralCrc.js";
import { parseCanonicalPublicKeyMultihash } from "./normalizers.js";
import { parseStrictLosslessIntegerJson } from "./strictLosslessJson.js";
import { isExactJsonMediaType } from "./toriiBoundedResponse.js";

const HASH_HEX = /^[0-9a-f]{63}[13579bdf]$/u;
const HASH_HEADERS = ["x-iroha-entrypoint-hash", "x-iroha-signed-transaction-hash"];
const MAX_U64 = (1n << 64n) - 1n;
const CONTEXT = "transaction submission receipt";

/** Torii uses HashOf literals in JSON and raw lowercase digests in HTTP headers. */
export function submissionHashLiteral(hashHex) {
  if (typeof hashHex !== "string" || !HASH_HEX.test(hashHex)) {
    throw new TypeError("expected a canonical lowercase signed transaction hash");
  }
  const body = hashHex.toUpperCase();
  return `hash:${body}#${computeHashLiteralCrc("hash", body)}`;
}

/** A transport rejection cannot simultaneously acknowledge a successful payment request. */
export function requireNoRejectionCode(getHeader, context) {
  if (getHeader("x-iroha-reject-code") != null) {
    throw new Error(`${context} contains a rejection code`);
  }
}

/** External submissions carry the same transaction identity in both headers. */
export function requireSubmissionReceiptHeaders(getHeader, expectedHash) {
  requireNoRejectionCode(getHeader, "HTTP 202 transaction acknowledgement");
  for (const name of HASH_HEADERS) {
    const value = getHeader(name);
    if (typeof value !== "string" || !HASH_HEX.test(value)) {
      throw new Error(`${name} must occur exactly once as a canonical lowercase Iroha hash`);
    }
    if (value !== expectedHash) {
      throw new Error(`${name} does not match the locally signed transaction`);
    }
  }
}

function requireFields(value, fields, context) {
  if (
    value === null || typeof value !== "object" || Array.isArray(value) ||
    Reflect.ownKeys(value).length !== fields.length ||
    fields.some((key) => {
      const descriptor = Object.getOwnPropertyDescriptor(value, key);
      return !descriptor?.enumerable || !Object.hasOwn(descriptor, "value");
    })
  ) {
    throw new TypeError(`${context} must contain exactly the data fields ${fields.join(", ")}`);
  }
}

function admitBrowserBlsKey(curveId, payload) {
  const group = curveId === CurveId.BLS_NORMAL ? bls12_381.G1 : bls12_381.G2;
  if (group.Point.fromBytes(payload).is0()) throw new TypeError("identity BLS key");
}

function requireReceiptSigner(value, admitBlsKey) {
  const name = `${CONTEXT}.payload.signer`;
  if (typeof value !== "string") throw new TypeError(`${name} must be a canonical public key`);
  try {
    const { multicodec, payload } = parseCanonicalPublicKeyMultihash(value, name);
    const curve = getCurveEntryByPublicKeyMulticodec(multicodec);
    if (!curve) throw new TypeError("unknown public-key algorithm");
    validatePublicKeyShapeForCurve(curve.id, payload, name);
    if (curve.id === CurveId.SECP256K1) {
      secp256k1.Point.fromBytes(payload);
    } else if (curve.id === CurveId.BLS_NORMAL || curve.id === CurveId.BLS_SMALL) {
      admitBlsKey(curve.id, payload);
    } else if (curve.id === CurveId.SM2) {
      // The multihash always includes the length-prefixed UTF-8 distinguished ID.
      const length = payload.readUInt16BE(0);
      if (length > 8191 || payload.length !== 2 + length + curve.publicKeyLength ||
          payload[2 + length] !== 4) {
        throw new TypeError("invalid SM2 key envelope");
      }
      new TextDecoder("utf-8", { fatal: true }).decode(payload.subarray(2, 2 + length));
    }
  } catch (cause) {
    throw new TypeError(`${name} must be a canonical public key`, { cause });
  }
}

/** Check the wire shape and transaction identity. Authenticating the signer requires a trusted key. */
function validateReceipt(receipt, expectedHash, admitBlsKey) {
  requireFields(receipt, ["payload", "signature"], CONTEXT);
  const { payload, signature } = receipt;
  requireFields(payload, [
    "entrypoint_hash", "signed_transaction_hash", "submitted_at_ms", "submitted_at_height", "signer",
  ], `${CONTEXT}.payload`);
  const literal = submissionHashLiteral(expectedHash);
  for (const field of ["entrypoint_hash", "signed_transaction_hash"]) {
    if (payload[field] !== literal) {
      throw new Error(`${CONTEXT}.payload.${field} does not match the locally signed transaction`);
    }
  }
  for (const field of ["submitted_at_ms", "submitted_at_height"]) {
    const value = payload[field];
    if (!(Number.isSafeInteger(value) && value >= 0) &&
        !(typeof value === "bigint" && value >= 0n && value <= MAX_U64)) {
      throw new TypeError(`${CONTEXT}.payload.${field} must be an unsigned 64-bit integer`);
    }
  }
  requireReceiptSigner(payload.signer, admitBlsKey);
  if (
    typeof signature !== "string" ||
    signature.length > 2 * CANONICAL_REQUEST_MAX_SIGNATURE_BYTES_V1 ||
    !/^(?:[0-9A-F]{2})+$/u.test(signature) || /^0+$/u.test(signature)
  ) {
    throw new TypeError(`${CONTEXT}.signature must be nonzero uppercase hexadecimal bytes`);
  }
  return receipt;
}

/** An empty 202 may acknowledge admission with just the two validated headers. */
function parseReceiptJson(text, contentType, expectedHash, admitBlsKey) {
  if (text === "") return null;
  if (!isExactJsonMediaType(contentType)) {
    throw new TypeError(`${CONTEXT} must use application/json`);
  }
  const receipt = validateReceipt(parseStrictLosslessIntegerJson(text, CONTEXT), expectedHash, admitBlsKey);
  return { payload: { ...receipt.payload }, signature: receipt.signature };
}

/** Validate an object receipt in the browser and the portable Nexus facade. */
export function validateSubmissionReceipt(receipt, hash) {
  return validateReceipt(receipt, hash, admitBrowserBlsKey);
}

/** Parse a browser JSON acknowledgement using the same identity checks. */
export function parseSubmissionReceiptJson(text, contentType, hash) {
  return parseReceiptJson(text, contentType, hash, admitBrowserBlsKey);
}

/** Node already needs the authenticated codec to hash the signed transaction.
 * Use its canonical, subgroup and nonidentity checks for both BLS groups. */
export function nativeSubmissionReceiptReader(native) {
  const admitBlsKey = (curveId, payload) => {
    if (native.accountPublicKeyAdmit(curveId, new Uint8Array(payload)) !== undefined) {
      throw new TypeError("unexpected native public-key admission result");
    }
  };
  return {
    validate: (receipt, hash) => validateReceipt(receipt, hash, admitBlsKey),
    parseJson: (text, contentType, hash) => parseReceiptJson(text, contentType, hash, admitBlsKey),
  };
}
