// Payment requests are unsigned wallet input. Plain account QRs carry I105 text.
import { ACCOUNT_ID_LENGTH, AccountIdBytes } from "./accountIdCommitment.js";
import { _parseCanonicalAccountAddress, _renderCanonicalAccountAddress } from "./address.js";
import { crc64Xz } from "./crc64Xz.js";
import { defaultNativeRuntime } from "./nativeRuntime.js";
import { NetworkId, networkIdBytes } from "./networkId.js";
import { requireNetworkPrefix } from "./networkPrefix.js";
import { normalizeAssetDefinitionId } from "./normalizers.js";
import { NumericV1 } from "./numericV1.js";
import {
  parseStrictLosslessIntegerJson,
  stringifyStrictLosslessIntegerJson,
} from "./strictLosslessJson.js";

const PREFIX = Uint8Array.of(0x49, 0x50, 0x41, 0x59, 1); // IPAY, version 1
const ACCOUNT_OFFSET = PREFIX.length + NetworkId.BYTE_LENGTH;
const JSON_OFFSET = ACCOUNT_OFFSET + ACCOUNT_ID_LENGTH;
const CRC_BYTES = 8;
const FRAME_LIMIT = 512;
const FIELD_NAMES = ["amount", "assetDefinitionId", "description"];
const FORBIDDEN = /[\u0000-\u001f\u007f-\u009f\u061c\u200e-\u200f\u2028-\u202e\u2066-\u2069]/u;
const utf8 = new TextEncoder();

function encodeDigits(bytes) {
  let digits = "";
  for (let i = 0; i < bytes.length; i += 2) {
    digits += i + 1 === bytes.length
      ? String(bytes[i]).padStart(3, "0")
      : String(bytes[i] * 256 + bytes[i + 1]).padStart(5, "0");
  }
  return digits;
}

function decodeDigits(digits) {
  if (typeof digits !== "string" || digits.length > FRAME_LIMIT / 2 * 5 ||
      ![0, 3].includes(digits.length % 5) || /[^0-9]/u.test(digits)) {
    throw new TypeError("invalid payment QR digits");
  }
  const bytes = new Uint8Array(Math.floor(digits.length * 2 / 5));
  if (bytes.length <= JSON_OFFSET + CRC_BYTES) {
    throw new TypeError("truncated payment QR frame");
  }
  for (let i = 0, j = 0; i < digits.length; i += 5) {
    const odd = digits.length - i === 3;
    const value = Number(digits.slice(i, i + 5));
    if (value > (odd ? 255 : 65535)) throw new RangeError("payment QR digit group overflow");
    if (!odd) bytes[j++] = value >> 8;
    bytes[j++] = value & 255;
  }
  return bytes;
}

function fieldsJson(input) {
  if (input === null || typeof input !== "object" ||
      ![null, Object.prototype].includes(Object.getPrototypeOf(input))) {
    throw new TypeError("payment QR fields must be a plain object");
  }
  const keys = Reflect.ownKeys(input);
  if (!keys.length || keys.some((key) => !FIELD_NAMES.includes(key))) {
    throw new TypeError("payment QR requires at least one field and accepts only amount, assetDefinitionId and description");
  }
  const fields = Object.create(null);
  for (const key of FIELD_NAMES) {
    if (!keys.includes(key)) continue;
    const property = Object.getOwnPropertyDescriptor(input, key);
    if (!property?.enumerable || typeof property.value !== "string" ||
        !property.value.length || property.value.length > FRAME_LIMIT) {
      throw new TypeError(`payment QR ${key} must be a bounded nonempty string`);
    }
    fields[key] = property.value;
  }
  const { amount, assetDefinitionId, description } = fields;
  if (assetDefinitionId && normalizeAssetDefinitionId(assetDefinitionId) !== assetDefinitionId) {
    throw new TypeError("payment QR assetDefinitionId must use exact canonical spelling");
  }
  if (amount && (!assetDefinitionId || NumericV1.decodeQuantityJson(amount).mantissa === 0n)) {
    throw new TypeError("payment QR amount requires a positive quantity and assetDefinitionId");
  }
  if (description && (FORBIDDEN.test(description) || utf8.encode(description).length > 128)) {
    throw new TypeError("invalid payment QR description");
  }
  return stringifyStrictLosslessIntegerJson(fields, "payment QR");
}

/** @internal The package entry point binds both functions to the verified native I105 codec. */
export function createPaymentQrV1Codec(runtime) {
  function encodePaymentQrV1(request, { networkId, chainDiscriminant }) {
    const network = networkIdBytes(networkId);
    const prefix = requireNetworkPrefix(chainDiscriminant, "chainDiscriminant");
    if (!request || typeof request !== "object" || Reflect.ownKeys(request).length !== 2 ||
        !Object.hasOwn(request, "accountId") || !Object.hasOwn(request, "fields")) {
      throw new TypeError("payment QR request must contain exactly accountId and fields");
    }
    const { accountId, fields } = request;
    const json = utf8.encode(fieldsJson(fields));
    const length = JSON_OFFSET + json.length + CRC_BYTES;
    if (length > FRAME_LIMIT) throw new RangeError("payment QR frame exceeds 512 bytes");
    if (typeof accountId !== "string" || accountId.length > FRAME_LIMIT) {
      throw new TypeError("payment QR requires a canonical I105 account");
    }
    const [, bytes] = _parseCanonicalAccountAddress(accountId, prefix, runtime);
    const frame = new Uint8Array(length);
    frame.set(PREFIX);
    frame.set(network, PREFIX.length);
    frame.set(AccountIdBytes.parse(bytes).bytes, ACCOUNT_OFFSET);
    frame.set(json, JSON_OFFSET);
    const crc = crc64Xz(frame.subarray(0, -CRC_BYTES));
    new DataView(frame.buffer).setBigUint64(length - CRC_BYTES, crc, true);
    return encodeDigits(frame);
  }

  function decodePaymentQrV1(digits, { networkId, chainDiscriminant }) {
    const network = networkIdBytes(networkId);
    const prefix = requireNetworkPrefix(chainDiscriminant, "chainDiscriminant");
    const frame = decodeDigits(digits);
    if (!PREFIX.every((byte, i) => frame[i] === byte)) throw new TypeError("unsupported payment QR");
    const crc = new DataView(frame.buffer).getBigUint64(frame.length - CRC_BYTES, true);
    if (crc64Xz(frame.subarray(0, -CRC_BYTES)) !== crc) {
      throw new TypeError("payment QR checksum mismatch");
    }
    if (!network.every((byte, i) => frame[PREFIX.length + i] === byte)) {
      throw new TypeError("payment QR belongs to a different network");
    }
    const bytes = AccountIdBytes.parse(frame.subarray(ACCOUNT_OFFSET, JSON_OFFSET)).bytes;
    // Preserve a leading BOM so the strict parser rejects it.
    const json = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true })
      .decode(frame.subarray(JSON_OFFSET, -CRC_BYTES));
    const fields = parseStrictLosslessIntegerJson(json, "payment QR");
    if (fieldsJson(fields) !== json) throw new TypeError("noncanonical payment QR fields");
    const accountId = _renderCanonicalAccountAddress(bytes, prefix, runtime);
    return Object.freeze({ accountId, fields: Object.freeze({ ...fields }) });
  }

  return Object.freeze({ encodePaymentQrV1, decodePaymentQrV1 });
}

export const { encodePaymentQrV1, decodePaymentQrV1 } =
  /* @__PURE__ */ createPaymentQrV1Codec(defaultNativeRuntime);
