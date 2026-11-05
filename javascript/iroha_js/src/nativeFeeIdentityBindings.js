// Equality over retained native fields only; no program/account/frame encoder.
import { Buffer } from "buffer";
import { assertNativeAccountIdentityArchiveV1 } from "./nativeIdentityArchiveBindings.js";
import { normalizeAssetDefinitionId } from "./normalizers.js";
import { encodeAssetDefinitionIdNoritoValue } from "./norito.js";
import { BufferReader, COMPACT_LEN_FLAG, readNoritoField } from "./noritoValueCodecs.js";

const typedArrayPrototype = Object.getPrototypeOf(Uint8Array.prototype);
const typedArrayTag = Object.getOwnPropertyDescriptor(typedArrayPrototype, Symbol.toStringTag).get;
const typedArrayLength = Object.getOwnPropertyDescriptor(typedArrayPrototype, "byteLength").get;
const typedArrayOffset = Object.getOwnPropertyDescriptor(typedArrayPrototype, "byteOffset").get;
const typedArrayBuffer = Object.getOwnPropertyDescriptor(typedArrayPrototype, "buffer").get;
function bytes(value, maximum, label) {
  if (!ArrayBuffer.isView(value) || typedArrayTag.call(value) !== "Uint8Array") {
    throw new TypeError(`${label} must be exact Uint8Array bytes`);
  }
  const length = typedArrayLength.call(value);
  if (length === 0 || length > maximum) throw new TypeError(`${label} exceeds its ${maximum}-byte bound`);
  const view = new Uint8Array(typedArrayBuffer.call(value), typedArrayOffset.call(value), length);
  const result = new Uint8Array(length); result.set(view); return Buffer.from(result);
}
function record(value) {
  const keys = ["programId", "networkId", "baseUrl"];
  if (!value || typeof value !== "object" || ![Object.prototype, null].includes(Object.getPrototypeOf(value))) {
    throw new TypeError("sponsor program binding must be a closed plain data record");
  }
  const fields = Object.getOwnPropertyDescriptors(value);
  if (Reflect.ownKeys(fields).length !== keys.length || keys.some(key => !fields[key] || !("value" in fields[key]))) {
    throw new TypeError("sponsor program binding has missing, extra or accessor fields");
  }
  return Object.fromEntries(keys.map(key => [key, fields[key].value]));
}
function exactLiteral(value, maximum, label) {
  if (typeof value !== "string" || value.length === 0 || value.length > maximum
      || /[\p{Cc}\p{Cs}\p{White_Space}]/u.test(value) || value.normalize("NFC") !== value
      || new TextEncoder().encode(value).length > maximum) {
    throw new TypeError(`${label} must be exact bounded canonical text`);
  }
  return value;
}
function exactProgramName(value) {
  exactLiteral(value, 255, "sponsor program name");
  // Native Name rules: iroha_model_base/src/name.rs::validate_str and
  // is_bidi_control. Program FromStr additionally forbids another slash.
  if (/[@#$/\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/u.test(value)
      || value.startsWith("\ufeff") || value.endsWith("\ufeff")) {
    throw new TypeError("sponsor program name contains a forbidden character or boundary BOM");
  }
  // A boundary BOM is also outside the existing original reader's exact-string
  // profile. Interior FEFF is retained literally; it is never silently stripped.
  return value;
}

/** Exact sponsor-account/name field equality only, not sponsorship eligibility. */
export function assertNativeFeeSponsorProgramArchiveV1(identity, binding, exactProgramArchive) {
  const selected = record(binding);
  const literal = exactLiteral(selected.programId, 1024, "reviewed sponsor program");
  const separator = literal.indexOf("/");
  if (separator <= 0 || separator !== literal.lastIndexOf("/") || separator === literal.length - 1) {
    throw new TypeError("sponsor program requires exactly account/name without additional slash");
  }
  const accountId = literal.slice(0, separator);
  const expectedName = exactProgramName(literal.slice(separator + 1));
  const reader = new BufferReader(bytes(exactProgramArchive, 8192, "native sponsor program archive"), "native sponsor program", COMPACT_LEN_FLAG);
  const sponsor = readNoritoField(reader, "sponsor");
  const name = new BufferReader(readNoritoField(reader, "name"), "native sponsor program name", COMPACT_LEN_FLAG);
  reader.assertEof();
  const nameBytes = readNoritoField(name, "value"); name.assertEof();
  if (nameBytes.length > 255) throw new TypeError("native sponsor name exceeds 255 UTF-8 bytes");
  let actualName;
  try { actualName = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(nameBytes); }
  catch { throw new TypeError("native sponsor name contains malformed UTF-8"); }
  if (exactProgramName(actualName) !== expectedName) throw new TypeError("native sponsor program name differs from reviewed literal");
  assertNativeAccountIdentityArchiveV1(identity, { accountId, networkId: selected.networkId, baseUrl: selected.baseUrl }, sponsor);
  return true;
}

/** Exact charge-asset UUID equality using the maintained definition codec. */
export function assertNativeAssetDefinitionUuidV1(assetDefinitionId, exactUuid) {
  // Bound raw input before calling the maintained Base58/checksum codec.
  const actual = bytes(exactUuid, 16, "native asset-definition UUID");
  if (actual.length !== 16) throw new TypeError("native asset-definition UUID must contain exactly 16 bytes");
  const literal = exactLiteral(assetDefinitionId, 64, "reviewed asset definition");
  const normalized = normalizeAssetDefinitionId(literal, "reviewed asset definition");
  if (normalized !== literal) throw new TypeError("asset definition changed during normalization");
  const encoded = Buffer.from(encodeAssetDefinitionIdNoritoValue(normalized));
  const reader = new BufferReader(encoded, "maintained asset definition archive", COMPACT_LEN_FLAG);
  for (let index = 0; index < 16; index += 1) {
    const item = readNoritoField(reader, `uuid[${index}]`);
    if (item.length !== 1 || item[0] !== actual[index]) throw new TypeError("native asset-definition UUID differs from reviewed literal");
  }
  reader.assertEof();
  return true;
}
