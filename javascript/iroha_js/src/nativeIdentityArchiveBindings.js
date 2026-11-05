// Narrow structural comparisons only. Native inspection owns account syntax;
// this module never decodes I105 or constructs an account/asset/frame original.
import { Buffer } from "buffer";
import { requireToriiNativeAccountArchiveMatch } from "./nativeAccountInspection.js";
import { normalizeAssetDefinitionId } from "./normalizers.js";
import { encodeAssetDefinitionIdNoritoValue } from "./norito.js";
import { BufferReader, COMPACT_LEN_FLAG, readNoritoField } from "./noritoValueCodecs.js";

const MAX_BINDING_TEXT_BYTES = 4096;
const MAX_NATIVE_ASSET_ARCHIVE_BYTES = 8192;
const UINT64_MAX = (1n << 64n) - 1n;
const typedArrayPrototype = Object.getPrototypeOf(Uint8Array.prototype);
const typedArrayTag = Object.getOwnPropertyDescriptor(typedArrayPrototype, Symbol.toStringTag).get;
const typedArrayLength = Object.getOwnPropertyDescriptor(typedArrayPrototype, "byteLength").get;
const typedArrayOffset = Object.getOwnPropertyDescriptor(typedArrayPrototype, "byteOffset").get;
const typedArrayBuffer = Object.getOwnPropertyDescriptor(typedArrayPrototype, "buffer").get;

function bindingRecord(value, keys) {
  if (!value || typeof value !== "object" || ![Object.prototype, null].includes(Object.getPrototypeOf(value))) {
    throw new TypeError("native identity archive binding must be a closed plain data record");
  }
  const fields = Object.getOwnPropertyDescriptors(value);
  if (Reflect.ownKeys(fields).length !== keys.length || keys.some(key => !fields[key] || !("value" in fields[key]))) {
    throw new TypeError("native identity archive binding has missing, extra or accessor fields");
  }
  return Object.fromEntries(keys.map(key => [key, fields[key].value]));
}
function exactText(value, label, maximum = MAX_BINDING_TEXT_BYTES) {
  if (typeof value !== "string" || value.length === 0 || value.length > maximum
      || value.trim() !== value || value.normalize("NFC") !== value
      || /\s|[\p{Cc}\p{Cs}]/u.test(value) || new TextEncoder().encode(value).length > maximum) {
    throw new TypeError(`${label} must be exact bounded untrimmed text`);
  }
  return value;
}
function exactBytes(value) {
  if (!ArrayBuffer.isView(value) || typedArrayTag.call(value) !== "Uint8Array") {
    throw new TypeError("native asset archive must be exact Uint8Array bytes");
  }
  const length = typedArrayLength.call(value);
  if (length === 0 || length > MAX_NATIVE_ASSET_ARCHIVE_BYTES) {
    throw new TypeError("native asset archive exceeds its 8192-byte bound");
  }
  const original = new Uint8Array(typedArrayBuffer.call(value), typedArrayOffset.call(value), length);
  const copied = new Uint8Array(length);
  copied.set(original);
  return Buffer.from(copied);
}
function sameBytes(left, right) {
  return left.length === right.length && left.every((byte, index) => byte === right[index]);
}

/**
 * Compare an exact account archive with a genuine native-inspected identity.
 * Returns only equality, never archive bytes or permission to sign or execute.
 */
export function assertNativeAccountIdentityArchiveV1(identity, binding, exactArchive) {
  const selected = bindingRecord(binding, ["accountId", "networkId", "baseUrl"]);
  exactText(selected.accountId, "reviewed account", 2048);
  exactText(selected.baseUrl, "reviewed Torii URL");
  return requireToriiNativeAccountArchiveMatch(identity, selected, exactArchive);
}

/**
 * Compare one exact native AssetId archive to its reviewed canonical bucket
 * literal and genuine account identity. This neither rebuilds an asset original
 * nor establishes registration, membership, policy, signing or monetary authority.
 */
export function assertNativeAssetIdentityArchiveV1(identity, binding, exactAssetArchive) {
  const selected = bindingRecord(binding, ["assetId", "networkId", "baseUrl"]);
  const literal = exactText(selected.assetId, "reviewed asset bucket");
  exactText(selected.baseUrl, "reviewed Torii URL");
  const parts = literal.split("#");
  if ((parts.length !== 2 && parts.length !== 3) || parts.some(part => part.length === 0)) {
    throw new TypeError("reviewed asset bucket requires exact definition#account with optional #dataspace:u64");
  }
  const [definitionLiteral, accountId, scopeLiteral] = parts;
  exactText(definitionLiteral, "reviewed asset definition", 64);
  exactText(accountId, "reviewed asset account", 2048);
  let expectedDataspace = null;
  if (scopeLiteral !== undefined) {
    if (!/^dataspace:(0|[1-9][0-9]{0,19})$/u.test(scopeLiteral)) {
      throw new TypeError("asset dataspace must use an exact canonical decimal u64");
    }
    expectedDataspace = BigInt(scopeLiteral.slice("dataspace:".length));
    if (expectedDataspace > UINT64_MAX) throw new TypeError("asset dataspace exceeds u64");
  }
  const reader = new BufferReader(exactBytes(exactAssetArchive), "native asset archive", COMPACT_LEN_FLAG);
  const account = readNoritoField(reader, "account");
  const definition = readNoritoField(reader, "definition");
  const scope = readNoritoField(reader, "scope");
  reader.assertEof();
  requireToriiNativeAccountArchiveMatch(identity, { accountId, networkId: selected.networkId, baseUrl: selected.baseUrl }, account);

  // The maintained normalizer verifies UUIDv4 as well as address/checksum rules;
  // its trimming behavior is never authority to change the reviewed literal.
  const normalized = normalizeAssetDefinitionId(definitionLiteral, "reviewed asset definition");
  if (normalized !== definitionLiteral) throw new TypeError("asset definition changed during normalization");
  if (!sameBytes(definition, encodeAssetDefinitionIdNoritoValue(normalized))) {
    throw new TypeError("native asset definition differs from the reviewed literal");
  }

  const scopeReader = new BufferReader(scope, "native asset scope", COMPACT_LEN_FLAG);
  const tag = scopeReader.readU32LE("kind");
  if (expectedDataspace === null) {
    if (tag !== 0) throw new TypeError("two-part asset bucket requires native Global scope");
    scopeReader.assertEof();
  } else {
    if (tag !== 1) throw new TypeError("dataspace asset bucket requires native Dataspace scope");
    const wrapper = new BufferReader(readNoritoField(scopeReader, "dataspace"), "native asset dataspace", COMPACT_LEN_FLAG);
    const value = readNoritoField(wrapper, "value");
    scopeReader.assertEof(); wrapper.assertEof();
    if (value.length !== 8 || value.readBigUInt64LE() !== expectedDataspace) {
      throw new TypeError("native asset dataspace differs from the exact reviewed u64");
    }
  }
  return true;
}
