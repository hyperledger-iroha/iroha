import { sha256 as hashBytes } from "@noble/hashes/sha2.js";
import { networkIdBytes } from "./networkId.js";
import { getCurveEntryByAlgorithm } from "./curveRegistry.js";
import { assertValidEd25519PublicKey } from "./ed25519Strict.js";
import { crc64Xz } from "./crc64Xz.js";

const RESPONSE_KEYS = ["schema", "requestId", "nonce", "actorAccountId", "actorPublicKeyHex", "intentSha256", "requestSha256", "inspection"];
const INSPECTION_KEYS = ["schema", "networkId", "accountId", "publicKeyHex", "scope"];

function object(value, keys, label) {
  if (!value || typeof value !== "object" || Array.isArray(value) ||
      ![Object.prototype, null].includes(Object.getPrototypeOf(value))) {
    throw new TypeError(`${label} must be a plain closed record`);
  }
  const descriptors = Object.getOwnPropertyDescriptors(value);
  if (Reflect.ownKeys(value).length !== keys.length || keys.some((key) =>
    !descriptors[key] || !("value" in descriptors[key]))) {
    throw new TypeError(`${label} has unexpected fields`);
  }
  return Object.fromEntries(keys.map((key) => [key, descriptors[key].value]));
}

function text(value, maximum, label) {
  if (typeof value !== "string" || !value || value.trim() !== value ||
      new TextEncoder().encode(value).length > maximum || value.normalize("NFC") !== value ||
      /\s/u.test(value) || /[\p{Cc}\p{Cs}]/u.test(value)) {
    throw new TypeError(`${label} must be exact bounded text`);
  }
  return value;
}

function sha256(value) {
  return Array.from(hashBytes(new TextEncoder().encode(value)), byte => byte.toString(16).padStart(2, "0")).join("");
}

/**
 * Request canonical account/key inspection from an authenticated native service.
 *
 * The transport must deliver body verbatim with requestId as X-Request-Id, and
 * authenticate the service and caller independently. No secret key is sent.
 * This validates response binding, not account encoding: Rust owns that codec.
 * The result proves syntax and controller binding only, never ledger authority.
 */
export async function inspectAccountViaNativeTransport(input, transport, contract) {
  object(input, ["networkId", "requestId", "nonce", "accountId", "publicKeyHex"], "native account input");
  object(contract, ["responseSchema", "inspectionSchema"], "native account contract");
  networkIdBytes(input.networkId, "native account networkId");
  const networkId = input.networkId.toString();
  const requestId = text(input.requestId, 36, "requestId");
  if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u.test(requestId) ||
      requestId === "00000000-0000-0000-0000-000000000000") throw new TypeError("requestId must be a nonnil canonical UUID");
  const nonce = text(input.nonce, 64, "nonce");
  if (!/^[0-9a-f]{64}$/u.test(nonce) || /^0+$/u.test(nonce)) throw new TypeError("nonce must be nonzero 32-byte lowercase hex");
  const accountId = text(input.accountId, 2048, "accountId");
  const publicKeyHex = text(input.publicKeyHex, 64, "publicKeyHex");
  if (!/^[0-9a-f]{64}$/u.test(publicKeyHex)) throw new TypeError("publicKeyHex must be 32-byte lowercase hex");
  const responseSchema = text(contract.responseSchema, 128, "responseSchema");
  const inspectionSchema = text(contract.inspectionSchema, 128, "inspectionSchema");
  if (typeof transport !== "function") throw new TypeError("native account transport must be a function");
  const body = JSON.stringify({ requestId, nonce, accountId, publicKeyHex });
  const requestSha256 = sha256(body);
  const intentSha256 = sha256(`${JSON.stringify({ accountId, networkId, operation: "account.admit", publicKeyHex })}\n`);
  const response = object(await transport(Object.freeze({ requestId, body })), RESPONSE_KEYS, "native account response");
  const inspection = object(response.inspection, INSPECTION_KEYS, "native account inspection");
  if (response.schema !== responseSchema || response.requestId !== requestId || response.nonce !== nonce ||
      response.actorAccountId !== accountId || response.actorPublicKeyHex !== publicKeyHex ||
      response.requestSha256 !== requestSha256 || response.intentSha256 !== intentSha256 ||
      inspection.schema !== inspectionSchema || inspection.networkId !== networkId ||
      inspection.accountId !== accountId || inspection.publicKeyHex !== publicKeyHex ||
      inspection.scope !== "canonical-syntax-and-key-binding-only") {
    throw new TypeError("native account inspection differs from its exact request binding");
  }
  return Object.freeze({ schema: inspectionSchema, networkId, accountId, publicKeyHex,
    scope: "canonical-syntax-and-key-binding-only" });
}


function nativeInspectionRandomBytes(length) {
  if (typeof globalThis.crypto?.getRandomValues !== "function") {
    throw new Error("Web Crypto getRandomValues() is required for native account inspection");
  }
  return globalThis.crypto.getRandomValues(new Uint8Array(length));
}

const TORII_NATIVE_IDENTITIES = new WeakMap();
// Kept separately so the existing internal identity record cannot leak an archive.
const TORII_NATIVE_ACCOUNT_ARCHIVES = new WeakMap();
const TORII_ACCOUNT_INSPECTION_REQUEST_MAX_BYTES = 4096;
const TORII_ACCOUNT_INSPECTION_RESPONSE_MAX_BYTES = 16384;
const TORII_ACCOUNT_ID_FRAME_MAX_BYTES = 4096;
const TORII_INSPECTION_RESPONSE_KEYS = [
  "version", "network_id", "request_id", "nonce", "account_id", "canonical_hex", "controller",
  "account_id_norito_base64",
];

/** @internal Exact transport origin binding; no account codec is implemented here. */
export function nativeInspectionBaseUrl(value) {
  const raw = value instanceof URL ? value.toString() : value;
  if (typeof raw !== "string" || raw.trim() !== raw) throw new TypeError("native inspection requires an exact base URL");
  const url = new URL(raw);
  if (url.protocol !== "https:" || url.username || url.password || url.search || url.hash) {
    throw new TypeError("native account inspection requires an authenticated HTTPS Torii base URL");
  }
  return `${url.origin}${url.pathname.replace(/\/+$/u, "")}`;
}

/**
 * Consume a bounded response from the supplied Torii native inspection transport.
 * The transport must authenticate the configured HTTPS service; it receives no
 * secret and performs no ledger lookup. Only this function creates the opaque
 * identity used by browser Connect and canonical-request signing.
 */
export async function inspectToriiAccountIdentityViaNativeTransport(input, transport) {
  object(input, ["networkId", "baseUrl", "accountId"], "Torii native account input");
  networkIdBytes(input.networkId, "Torii native account networkId");
  const networkId = input.networkId.toString();
  const baseUrl = nativeInspectionBaseUrl(input.baseUrl);
  const accountId = text(input.accountId, 2048, "accountId");
  if (typeof transport !== "function") throw new TypeError("native account transport must be a function");
  const uuid = nativeInspectionRandomBytes(16);
  uuid[6] = (uuid[6] & 0x0f) | 0x40;
  uuid[8] = (uuid[8] & 0x3f) | 0x80;
  const hex = Array.from(uuid, byte => byte.toString(16).padStart(2, "0")).join("");
  const requestId = `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
  const nonce = Array.from(nativeInspectionRandomBytes(32), byte => byte.toString(16).padStart(2, "0")).join("");
  if (/^0+$/u.test(nonce)) throw new Error("native inspection entropy must be nonzero");
  const body = JSON.stringify({ version: 1, network_id: networkId, request_id: requestId,
    nonce, account_id: accountId });
  if (new TextEncoder().encode(body).length > TORII_ACCOUNT_INSPECTION_REQUEST_MAX_BYTES) {
    throw new TypeError("Torii native account request exceeds the 4096-byte limit");
  }
  const response = object(await transport(Object.freeze({ requestId, body })),
    TORII_INSPECTION_RESPONSE_KEYS, "Torii native account response");
  if (response.version !== 1 || response.network_id !== networkId || response.request_id !== requestId
      || response.nonce !== nonce || response.account_id !== accountId) {
    throw new TypeError("Torii native account inspection differs from its exact request binding");
  }
  // These are response-shape checks only. Rust owns the I105/controller codec.
  const canonicalHex = response.canonical_hex;
  if (typeof canonicalHex !== "string" || canonicalHex.length > 4098
      || !/^0x(?:[0-9a-f]{2})+$/u.test(canonicalHex)) {
    throw new TypeError("Torii native account canonical_hex must be bounded exact lowercase hex");
  }
  let controller;
  const controllerKind = Object.getOwnPropertyDescriptor(response.controller ?? {}, "kind")?.value;
  if (controllerKind === "multisig") {
    object(response.controller, ["kind"], "Torii native account controller");
    controller = Object.freeze({ kind: "multisig" });
  } else {
    const value = object(response.controller, ["kind", "algorithm", "public_key_hex"], "Torii native account controller");
    const entry = getCurveEntryByAlgorithm(value.algorithm);
    if (value.kind !== "single" || !entry || typeof value.public_key_hex !== "string"
        || value.public_key_hex.length !== entry.publicKeyLength * 2
        || !/^[0-9a-f]+$/u.test(value.public_key_hex)) {
      throw new TypeError("Torii native account controller has an invalid algorithm or public key");
    }
    if (entry.algorithm === "ed25519") {
      assertValidEd25519PublicKey(Uint8Array.from(value.public_key_hex.match(/../gu), byte => Number.parseInt(byte, 16)));
    }
    controller = Object.freeze({ kind: "single", algorithm: value.algorithm, publicKeyHex: value.public_key_hex });
  }
  const accountArchive = inspectToriiNativeAccountFrame(response.account_id_norito_base64);
  // The transport enforces the original HTTP body bound. This also bounds direct
  // callback DTOs after exact data-field validation, without invoking accessors.
  const responseSnapshot = { ...response, controller: controller.kind === "multisig"
    ? { kind: "multisig" }
    : { kind: "single", algorithm: controller.algorithm, public_key_hex: controller.publicKeyHex } };
  if (new TextEncoder().encode(JSON.stringify(responseSnapshot)).length > TORII_ACCOUNT_INSPECTION_RESPONSE_MAX_BYTES) {
    throw new TypeError("Torii native account response exceeds the 16384-byte limit");
  }
  const identity = Object.freeze({ accountId, networkId, baseUrl });
  TORII_NATIVE_IDENTITIES.set(identity, Object.freeze({ accountId, networkId, baseUrl, canonicalHex, controller }));
  TORII_NATIVE_ACCOUNT_ARCHIVES.set(identity, Uint8Array.from(accountArchive));
  return identity;
}

/** @internal Require a genuine, immutable identity bound to this exact transport. */
export function requireToriiNativeIdentity(identity, { accountId, networkId, baseUrl }) {
  const admitted = TORII_NATIVE_IDENTITIES.get(identity);
  networkIdBytes(networkId, "native identity networkId");
  if (!admitted || admitted.accountId !== accountId || admitted.networkId !== networkId.toString()
      || admitted.baseUrl !== nativeInspectionBaseUrl(baseUrl)) {
    throw new TypeError("native account identity must be inspected for this exact account, network and Torii URL");
  }
  return admitted;
}

/** @internal Extract only the native-inspected Connect Ed25519 controller. */
export function toriiNativeIdentityEd25519Key(identity, binding) {
  const { controller } = requireToriiNativeIdentity(identity, binding);
  if (controller.kind !== "single" || controller.algorithm !== "ed25519") {
    throw new TypeError("Connect approval account id must be a canonical single-key Ed25519 I105 address");
  }
  return Uint8Array.from(controller.publicKeyHex.match(/../gu), byte => Number.parseInt(byte, 16));
}


// Emitted by the Rust AccountId owner and checked by the captured-frame tests.
const TORII_ACCOUNT_ID_FRAME_IDENTITY = Object.freeze({ major: 0, minor: 0, flags: 2, schemaHex: "60e81473aed0a1276f1c5776d0f69c38" });
function inspectToriiNativeAccountFrame(encoded) {
  if (typeof encoded !== "string" || encoded.length === 0
      || encoded.length > Math.ceil(TORII_ACCOUNT_ID_FRAME_MAX_BYTES / 3) * 4
      || !/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/u.test(encoded)) {
    throw new TypeError("native AccountId frame must be bounded canonical padded base64");
  }
  const binary = atob(encoded);
  if (binary.length <= 40 || binary.length > TORII_ACCOUNT_ID_FRAME_MAX_BYTES || btoa(binary) !== encoded) {
    throw new TypeError("native AccountId frame must be nonempty canonical base64 within 4096 bytes");
  }
  const frame = Uint8Array.from(binary, char => char.charCodeAt(0));
  const header = new DataView(frame.buffer, frame.byteOffset, frame.byteLength);
  const identity = TORII_ACCOUNT_ID_FRAME_IDENTITY;
  if (frame[0] !== 0x4e || frame[1] !== 0x52 || frame[2] !== 0x54 || frame[3] !== 0x30
      || frame[4] !== identity.major || frame[5] !== identity.minor || frame[22] !== 0
      || frame[39] !== identity.flags) {
    throw new TypeError("native AccountId frame has the wrong NRT0 version or canonical layout");
  }
  const schemaHex = Array.from(frame.subarray(6, 22), byte => byte.toString(16).padStart(2, "0")).join("");
  if (schemaHex !== identity.schemaHex) {
    throw new TypeError("native AccountId frame has the wrong current type identity");
  }
  if (header.getBigUint64(23, true) !== BigInt(frame.length - 40)) {
    throw new TypeError("native AccountId frame length differs from its complete extent");
  }
  const payload = frame.subarray(40);
  if (crc64Xz(payload) !== header.getBigUint64(31, true)) {
    throw new TypeError("native AccountId frame CRC64 differs from its exact payload");
  }
  return Uint8Array.from(payload);
}

/**
 * @internal Compare an exact decoded native account archive with a genuine
 * inspection for this account/network/Torii URL. No archive is exposed and no
 * ledger membership, signing permission or financial authority is granted.
 */
export function requireToriiNativeAccountArchiveMatch(identity, binding, exactArchiveBytes) {
  const selected = object(binding, ["accountId", "networkId", "baseUrl"], "native account archive binding");
  requireToriiNativeIdentity(identity, selected);
  const admitted = TORII_NATIVE_ACCOUNT_ARCHIVES.get(identity);
  if (!admitted) {
    throw new TypeError("native account archive match requires a genuine inspected identity");
  }
  const actual = copyNativeAccountArchiveBytes(exactArchiveBytes);
  if (actual.length !== admitted.length || actual.some((byte, index) => byte !== admitted[index])) {
    throw new TypeError("native account archive differs from this exact inspected identity");
  }
  return true;
}

// Read typed-array internal slots, not caller-provided byteLength/buffer/iterator
// properties. Buffer is a Uint8Array internally and uses the same bounded copy.
const nativeAccountTypedArrayPrototype = Object.getPrototypeOf(Uint8Array.prototype);
const nativeAccountTypedArrayTag = Object.getOwnPropertyDescriptor(nativeAccountTypedArrayPrototype, Symbol.toStringTag).get;
const nativeAccountTypedArrayLength = Object.getOwnPropertyDescriptor(nativeAccountTypedArrayPrototype, "byteLength").get;
const nativeAccountTypedArrayOffset = Object.getOwnPropertyDescriptor(nativeAccountTypedArrayPrototype, "byteOffset").get;
const nativeAccountTypedArrayBuffer = Object.getOwnPropertyDescriptor(nativeAccountTypedArrayPrototype, "buffer").get;
function copyNativeAccountArchiveBytes(value) {
  if (!ArrayBuffer.isView(value) || nativeAccountTypedArrayTag.call(value) !== "Uint8Array") {
    throw new TypeError("native account archive match requires exact Uint8Array bytes");
  }
  const length = nativeAccountTypedArrayLength.call(value);
  if (length === 0 || length > TORII_ACCOUNT_ID_FRAME_MAX_BYTES) {
    throw new TypeError("native account archive match exceeds the bounded account archive size");
  }
  const view = new Uint8Array(nativeAccountTypedArrayBuffer.call(value), nativeAccountTypedArrayOffset.call(value), length);
  const copy = new Uint8Array(length);
  copy.set(view);
  return copy;
}
