import { parseAssetBalanceScope } from "./normalizers.js";
import { connectSignatureLength, connectSignatureTag, verifyConnectSignature, MAX_ACCOUNT_PUBLIC_KEY_BYTES, MAX_SIGNED_ENVELOPE_OVERHEAD } from "./connectApproval.js";
import { getCurveEntryById } from "./curveRegistry.js";
import { accountIdBindsSingleKey, isSingleKeyAccountId, singleKeyAccountCurve } from "./accountId.js";
import { Buffer } from "buffer";
import { AccountAddress } from "./address.js";
import {
  createConnectAppSession,
  createConnectSessionPreview,
  registerConnectSession,
} from "./connect.browser.js";
import { blake2b256 } from "./blake2b.js";
import {
  BrowserTransactionCodecError,
  buildBrowserTransferPayload,
  _browserSignedTransferTransactionHashHex,
  finalizeBrowserSignedTransaction,
  normalizeTransactionTiming,
  validateBrowserTransferSignable,
} from "./transactionCodec.js";
import { parseStrictLosslessIntegerJson } from "./strictLosslessJson.js";
import { isExactJsonMediaType, matchesFetchContentLength } from "./toriiBoundedResponse.js";
import { networkIdBytes } from "./networkId.js";
import {
  parseSubmissionReceiptJson,
  requireNoRejectionCode,
  requireSubmissionReceiptHeaders,
  validateSubmissionReceipt,
} from "./transactionSubmissionReceipt.js";
import { requireToriiNativeIdentity } from "./nativeAccountInspection.js";
import {
  PIPELINE_STATUS_MISS_MAX_BYTES,
  assertPipelineTransactionStatusMiss,
  createStatusObserver,
  followAbortSignal,
  followAbortSignals,
  pipelineWaitFailure,
  pollPipelineTransactionStatus,
} from "./pipelineTransactionStatus.js";
import {
  KotodamaQuantity,
  NumericV1,
  NumericV1Error,
} from "./numericV1.js";

const ALGORITHM_ED25519 = "ed25519";
const MAX_PAYLOAD_BYTES = 1024 * 1024;
const MAX_SIGNED_TRANSACTION_BYTES = MAX_PAYLOAD_BYTES + MAX_SIGNED_ENVELOPE_OVERHEAD;
const MAX_TORII_RESPONSE_BYTES = 64 * 1024;
const MAX_TORII_RESPONSE_CHUNKS = 16_384;
const DEFAULT_TORII_REQUEST_TIMEOUT_MS = 15_000;
const DEFAULT_STATUS_POLL_INTERVAL_MS = 1_000;
const DEFAULT_STATUS_POLL_TIMEOUT_MS = 30_000;
const PIPELINE_STATUS_KINDS = new Set([
  "Queued",
  "Approved",
  "Committed",
  "Applied",
  "Rejected",
  "Expired",
]);
const PIPELINE_STATUS_SOURCES = new Set(["queue", "cache", "state"]);
const abortSignalAbortedGetter =
  typeof AbortSignal === "undefined"
    ? null
    : (Object.getOwnPropertyDescriptor(AbortSignal.prototype, "aborted")?.get ??
      null);
const abortSignalReasonGetter =
  typeof AbortSignal === "undefined"
    ? null
    : (Object.getOwnPropertyDescriptor(AbortSignal.prototype, "reason")?.get ??
      null);
const abortSignalEventTargetPrototype =
  typeof AbortSignal === "undefined"
    ? null
    : Object.getPrototypeOf(AbortSignal.prototype);
const abortSignalAddEventListener =
  abortSignalEventTargetPrototype === null
    ? null
    : (Object.getOwnPropertyDescriptor(
        abortSignalEventTargetPrototype,
        "addEventListener",
      )?.value ?? null);
const abortSignalRemoveEventListener =
  abortSignalEventTargetPrototype === null
    ? null
    : (Object.getOwnPropertyDescriptor(
        abortSignalEventTargetPrototype,
        "removeEventListener",
      )?.value ?? null);
const typedArrayPrototype = Object.getPrototypeOf(Uint8Array.prototype);
const typedArrayBufferGetter = Object.getOwnPropertyDescriptor(
  typedArrayPrototype,
  "buffer",
)?.get;
const typedArrayByteLengthGetter = Object.getOwnPropertyDescriptor(
  typedArrayPrototype,
  "byteLength",
)?.get;

function assertByteLength(length, maxBytes, context) {
  if (maxBytes !== undefined && length > maxBytes) {
    throw new TypeError(`${context} exceeds ${maxBytes} bytes`);
  }
}

function toBuffer(value, context, { maxBytes } = {}) {
  try {
    if (Buffer.isBuffer(value)) {
      assertByteLength(value.length, maxBytes, context);
      return Buffer.from(value);
    }
    if (value instanceof Uint8Array) {
      assertByteLength(value.byteLength, maxBytes, context);
      return Buffer.from(value);
    }
    if (ArrayBuffer.isView(value)) {
      assertByteLength(value.byteLength, maxBytes, context);
      return Buffer.from(
        new Uint8Array(value.buffer, value.byteOffset, value.byteLength),
      );
    }
    if (value instanceof ArrayBuffer) {
      assertByteLength(value.byteLength, maxBytes, context);
      return Buffer.from(new Uint8Array(value));
    }
    if (Array.isArray(value)) {
      if (Object.getPrototypeOf(value) !== Array.prototype) {
        throw new TypeError(`${context} byte arrays must use Array.prototype`);
      }
      const lengthDescriptor = Object.getOwnPropertyDescriptor(value, "length");
      const length = lengthDescriptor?.value;
      if (!Number.isSafeInteger(length) || length < 0) {
        throw new TypeError(`${context} byte array has an invalid length`);
      }
      assertByteLength(length, maxBytes, context);
      const ownKeys = Reflect.ownKeys(value);
      if (ownKeys.length !== length + 1) {
        throw new TypeError(`${context} byte arrays must be dense without custom fields`);
      }
      const bytes = new Uint8Array(length);
      for (let index = 0; index < length; index += 1) {
        const descriptor = Object.getOwnPropertyDescriptor(value, String(index));
        if (
          !descriptor ||
          !descriptor.enumerable ||
          !Object.prototype.hasOwnProperty.call(descriptor, "value") ||
          !Number.isInteger(descriptor.value) ||
          descriptor.value < 0 ||
          descriptor.value > 255
        ) {
          throw new TypeError(
            `${context}[${index}] must be an integer byte from 0 through 255`,
          );
        }
        bytes[index] = descriptor.value;
      }
      return Buffer.from(bytes);
    }
  } catch (error) {
    if (error instanceof TypeError && error.message.startsWith(context)) {
      throw error;
    }
    throw new TypeError(`${context} must reference readable bytes`, { cause: error });
  }
  if (typeof value === "string") {
    const trimmed = value.startsWith("0x") ? value.slice(2) : value;
    if (maxBytes !== undefined && trimmed.length > maxBytes * 2) {
      throw new TypeError(`${context} exceeds ${maxBytes} bytes`);
    }
    if (/^[0-9a-fA-F]*$/.test(trimmed) && trimmed.length % 2 === 0) {
      return Buffer.from(trimmed, "hex");
    }
  }
  throw new TypeError(`${context} must be bytes or a hex string`);
}

function isBytesInput(value) {
  return (
    Buffer.isBuffer(value) ||
    value instanceof Uint8Array ||
    ArrayBuffer.isView(value) ||
    value instanceof ArrayBuffer ||
    Array.isArray(value) ||
    typeof value === "string"
  );
}

function exactHashHex(value, context, code) {
  if (typeof value !== "string" || !/^[0-9a-f]{63}[13579bdf]$/u.test(value)) {
    throw new NexusAppError(
      code,
      `${context} must be an exact canonical lowercase 32-byte Iroha hash`,
    );
  }
  return value;
}

function normalizeHashValue(value, context, code, { hexOnly = false } = {}) {
  if (typeof value === "string") {
    return exactHashHex(value, context, code);
  }
  if (hexOnly) {
    throw new NexusAppError(
      code,
      `${context} must be exactly 64 lowercase hexadecimal characters`,
    );
  }
  let bytes;
  try {
    bytes = toBuffer(value, context, { maxBytes: 32 });
  } catch (error) {
    throw new NexusAppError(code, `${context} must be an exact 32-byte hash`, error);
  }
  if (bytes.length !== 32) {
    throw new NexusAppError(code, `${context} must be an exact 32-byte hash`);
  }
  const literal = bytes.toString("hex");
  if (!/[13579bdf]$/u.test(literal)) {
    throw new NexusAppError(
      code,
      `${context} must carry the canonical Iroha hash marker`,
    );
  }
  return literal;
}

function ownDataDescriptor(value, key, context, code) {
  const descriptor = Object.getOwnPropertyDescriptor(value, key);
  if (!descriptor) return null;
  if (!Object.prototype.hasOwnProperty.call(descriptor, "value")) {
    throw new NexusAppError(code, `${context}.${key} must be a data field`);
  }
  return descriptor;
}

function snapshotDataFields(value, allowed, context, code) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new NexusAppError(code, `${context} must be a plain object`);
  }
  const prototype = Object.getPrototypeOf(value);
  if (prototype !== Object.prototype && prototype !== null) {
    throw new NexusAppError(code, `${context} must be a plain object`);
  }
  const snapshot = Object.create(null);
  for (const key of Reflect.ownKeys(value)) {
    const descriptor = Object.getOwnPropertyDescriptor(value, key);
    if (
      typeof key !== "string" ||
      !descriptor ||
      !descriptor.enumerable ||
      !Object.prototype.hasOwnProperty.call(descriptor, "value")
    ) {
      throw new NexusAppError(code, `${context} must contain enumerable data fields only`);
    }
    if (!allowed.has(key)) {
      throw new NexusAppError(code, `${context}.${key} is not supported`);
    }
    Object.defineProperty(snapshot, key, {
      value: descriptor.value,
      enumerable: true,
      configurable: false,
      writable: false,
    });
  }
  return Object.freeze(snapshot);
}

function normalizeAliasFamily(
  value,
  aliases,
  context,
  code,
  { normalize = (candidate) => candidate, equals = Object.is } = {},
) {
  let selected = null;
  let selectedKey = null;
  let found = false;
  for (const key of aliases) {
    const descriptor = ownDataDescriptor(value, key, context, code);
    if (!descriptor || descriptor.value === undefined || descriptor.value === null) continue;
    const normalized = normalize(descriptor.value, `${context}.${key}`);
    if (found && !equals(selected, normalized)) {
      throw new NexusAppError(
        code,
        `${context}.${selectedKey} conflicts with ${context}.${key}`,
      );
    }
    selected = normalized;
    selectedKey = key;
    found = true;
  }
  return found ? selected : null;
}

function normalizeByteAliases(value, aliases, context, code, { maxBytes } = {}) {
  let selected = null;
  let selectedKey = null;
  for (const key of aliases) {
    const descriptor = ownDataDescriptor(value, key, context, code);
    if (!descriptor || descriptor.value === undefined || descriptor.value === null) continue;
    let normalized;
    try {
      normalized = toBuffer(descriptor.value, `${context}.${key}`, { maxBytes });
    } catch (error) {
      throw new NexusAppError(code, `${context}.${key} must be bytes`, error);
    }
    if (selected !== null && !selected.equals(normalized)) {
      throw new NexusAppError(
        code,
        `${context}.${selectedKey} conflicts with ${context}.${key}`,
      );
    }
    selected = normalized;
    selectedKey = key;
  }
  return selected;
}

function normalizeConsistentByteSources(sources, code, { maxBytes } = {}) {
  let selected = null;
  let selectedContext = null;
  for (const { value, context } of sources) {
    if (value === undefined || value === null) continue;
    let normalized;
    try {
      normalized = toBuffer(value, context, { maxBytes });
    } catch (error) {
      throw new NexusAppError(code, `${context} must be bytes`, error);
    }
    if (selected !== null && !selected.equals(normalized)) {
      throw new NexusAppError(
        code,
        `${selectedContext} conflicts with ${context}`,
      );
    }
    selected = normalized;
    selectedContext = context;
  }
  return selected;
}

function normalizeHashAliases(value, aliases, context, invalidCode, conflictCode) {
  let selected = null;
  let selectedKey = null;
  for (const { key, hexOnly = false } of aliases) {
    const descriptor = ownDataDescriptor(value, key, context, invalidCode);
    if (!descriptor || descriptor.value === undefined || descriptor.value === null) continue;
    const normalized = normalizeHashValue(
      descriptor.value,
      `${context}.${key}`,
      invalidCode,
      { hexOnly },
    );
    if (selected !== null && selected !== normalized) {
      throw new NexusAppError(
        conflictCode,
        `${context}.${selectedKey} conflicts with ${context}.${key}`,
      );
    }
    selected = normalized;
    selectedKey = key;
  }
  return selected;
}

const PAYLOAD_BYTE_ALIASES = Object.freeze(["payloadBytes", "payload_bytes", "bytes"]);
const SIGNED_BYTE_ALIASES = Object.freeze([
  "signedTransaction",
  "signed_transaction",
  "bytes",
]);
const PAYLOAD_HASH_ALIASES = Object.freeze([
  Object.freeze({ key: "payloadHashHex", hexOnly: true }),
  Object.freeze({ key: "payload_hash_hex", hexOnly: true }),
  Object.freeze({ key: "hashHex", hexOnly: true }),
  Object.freeze({ key: "hash_hex", hexOnly: true }),
  Object.freeze({ key: "hash" }),
]);
const TRANSACTION_HASH_ALIASES = Object.freeze([
  Object.freeze({ key: "hashHex", hexOnly: true }),
  Object.freeze({ key: "hash_hex", hexOnly: true }),
  Object.freeze({ key: "transactionHashHex", hexOnly: true }),
  Object.freeze({ key: "transaction_hash_hex", hexOnly: true }),
  Object.freeze({ key: "signedTransactionHashHex", hexOnly: true }),
  Object.freeze({ key: "signed_transaction_hash_hex", hexOnly: true }),
  Object.freeze({ key: "signedTransactionHash" }),
  Object.freeze({ key: "signed_transaction_hash" }),
  Object.freeze({ key: "hash" }),
]);
const SUBMISSION_HASH_ALIASES = Object.freeze([
  // Torii's three External transaction receipt identities are authoritative aliases.
  Object.freeze({ key: "hashHex", hexOnly: true }),
  Object.freeze({ key: "hash_hex", hexOnly: true }),
  Object.freeze({ key: "transactionHashHex", hexOnly: true }),
  Object.freeze({ key: "transaction_hash_hex", hexOnly: true }),
  Object.freeze({ key: "entrypointHashHex", hexOnly: true }),
  Object.freeze({ key: "entrypoint_hash_hex", hexOnly: true }),
  Object.freeze({ key: "transactionHash" }),
  Object.freeze({ key: "transaction_hash" }),
  Object.freeze({ key: "entrypointHash" }),
  Object.freeze({ key: "entrypoint_hash" }),
  Object.freeze({ key: "signedTransactionHashHex", hexOnly: true }),
  Object.freeze({ key: "signed_transaction_hash_hex", hexOnly: true }),
  Object.freeze({ key: "signedTransactionHash" }),
  Object.freeze({ key: "signed_transaction_hash" }),
  Object.freeze({ key: "hash" }),
  Object.freeze({ key: "txHash" }),
  Object.freeze({ key: "tx_hash" }),
]);
const SIGNATURE_FIELDS = new Set([
  "algorithm",
  "alg",
  "signature",
  "bytes",
  "payload",
]);
const SIGNABLE_FIELDS = new Set([
  "networkId",
  "networkPrefix",
  "payloadBytes",
  "payloadHashHex",
  "authority",
  "signingPublicKey",
  "signatureAlgorithm",
]);
const CONFIG_FIELDS = new Set([
  "networkId",
  "chainDiscriminant",
  "baseUrl",
  "toriiBaseUrl",
  "connectBaseUrl",
  "node",
  "authority",
  "accountId",
  "signingPublicKey",
  "fetchImpl",
  "webSocketImpl",
  "allowInsecure",
  "appMeta",
  "appMetadata",
  "permissions",
  "connectTransport",
  "connect",
  "transactionCodec",
  "toriiClient",
]);
const TRANSFER_DRAFT_FIELDS = new Set([
  "networkId",
  "authority",
  "accountId",
  "sourceAccountId",
  "sourceAssetHoldingId",
  "sourceAssetId",
  "assetId",
  "quantity",
  "destinationAccountId",
  "destination",
  "to",
  "metadata",
  "creationTimeMs",
  "ttlMs",
  "nonce",
  "feePayment",
  "signingPublicKey",
]);
const FINALIZE_OPTION_FIELDS = new Set([
  "wait",
  "intervalMs",
  "timeoutMs",
  "maxAttempts",
  "onStatus",
  "signal",
  "signingPublicKey",
  "toriiClient",
]);
const STATUS_WAIT_OPTION_FIELDS = Object.freeze([
  "intervalMs",
  "timeoutMs",
  "maxAttempts",
  "onStatus",
  "signal",
]);
const STATUS_READ_OPTION_FIELDS = new Set(["scope", "signal"]);
const SIGNATURE_OPTION_FIELDS = new Set(["signal"]);
const CONNECT_OPTION_FIELDS = new Set([
  "sid",
  "networkId",
  "node",
  "appKeyPair",
  "nonce",
  "protocol",
]);
const CONNECT_SESSION_FIELDS = new Set([
  "sid",
  "walletLaunchUri",
  "wallet_launch_uri",
  "wallet_uri",
  "appLaunchUri",
  "app_launch_uri",
  "app_uri",
  "tokenApp",
  "token_app",
  "tokenWallet",
  "token_wallet",
  "tokenManagement",
  "token_management",
  "tokenRelay",
  "token_relay",
  "approvedAccountId",
  "approvedAccount",
  "approved_account",
  "signingPublicKey",
  "signing_public_key",
  "appSession",
  "preview",
]);
const APPROVAL_FIELDS = new Set([
  "accountId",
  "account_id",
  "signingPublicKey",
  "signing_public_key",
  "session",
]);
const BROWSER_CONNECT_APPROVAL_FIELDS = new Set([
  "accountId",
  "networkId",
  "nativeIdentity",
  "signingPublicKey",
  "walletCiphertext",
  "signature",
]);

/**
 * Canonical bytes of a browser Connect approval's account: the inspected Torii
 * identity's when one was inspected, otherwise the native I105 codec's.
 */
function browserApprovalAccountBytes(approval, config) {
  if (!Object.hasOwn(approval, "nativeIdentity")) {
    return AccountAddress.fromI105(approval.accountId).canonicalBytes();
  }
  const { canonicalHex } = requireToriiNativeIdentity(approval.nativeIdentity, {
    accountId: approval.accountId,
    networkId: approval.networkId,
    baseUrl: config.connectBaseUrl ?? config.toriiBaseUrl ?? config.baseUrl,
  });
  return Uint8Array.from(Buffer.from(canonicalHex.slice(2), "hex"));
}

function projectBrowserConnectApproval(value, preview, config) {
  // Browser Connect verifies the approval proof; the facade keeps only the
  // account identity and never treats the ML-KEM-768 ciphertext as a signing key.
  // The signing key is the Approve frame's `account_public_key`; it must control
  // the account (specs/account_id_commitment.md section 6.4) and is never read
  // out of the account ID.
  let approval;
  let accountBytes;
  let curve;
  let algorithm;
  try {
    approval = snapshotDataFields(
      value,
      BROWSER_CONNECT_APPROVAL_FIELDS,
      "browser Connect approval",
      "invalid_wallet_approval",
    );
    networkIdBytes(approval.networkId, "browser Connect approval.networkId");
    const previewNetwork = preview == null ? undefined : ownDataDescriptor(
      preview, "networkId", "Connect preview", "invalid_wallet_approval",
    )?.value;
    const expectedNetwork = previewNetwork ?? config.networkId;
    networkIdBytes(expectedNetwork, "expected browser Connect session networkId");
    if (!approval.networkId.equals(expectedNetwork)) {
      throw new TypeError("browser Connect approval belongs to another network");
    }
  } catch (error) {
    throw new NexusAppError(
      "invalid_wallet_approval",
      "browser Connect approval must be an exact data-only proof envelope for this session",
      error,
    );
  }
  try {
    accountBytes = browserApprovalAccountBytes(approval, config);
    if (!isSingleKeyAccountId(accountBytes)) throw new Error("expected a single-key account");
    curve = singleKeyAccountCurve(accountBytes);
    algorithm = getCurveEntryById(curve)?.algorithm;
    if (!algorithm) throw new Error("expected a single-key account of a known curve");
  } catch (error) {
    if (!Object.hasOwn(approval, "nativeIdentity") && error?.code === "ERR_IROHA_NATIVE_BINDING") {
      throw error;
    }
    throw new NexusAppError(
      "invalid_wallet_approval",
      "browser Connect approval must identify a single-key account of a known curve",
      error,
    );
  }
  for (const [field, byteLength] of [
    ["signingPublicKey", null],
    ["walletCiphertext", 1088],
    ["signature", connectSignatureLength(algorithm)],
  ]) {
    try {
      const bytes = approval[field];
      const buffer = Reflect.apply(typedArrayBufferGetter, bytes, []);
      const actualByteLength = Reflect.apply(
        typedArrayByteLengthGetter,
        bytes,
        [],
      );
      if (
        !(bytes instanceof Uint8Array) ||
        Object.getPrototypeOf(bytes) !== Uint8Array.prototype ||
        (typeof SharedArrayBuffer !== "undefined" &&
          buffer instanceof SharedArrayBuffer) ||
        (byteLength === null
          ? actualByteLength === 0 || actualByteLength > MAX_ACCOUNT_PUBLIC_KEY_BYTES
          : actualByteLength !== byteLength)
      ) {
        throw new TypeError("invalid browser Connect proof bytes");
      }
    } catch (error) {
      throw new NexusAppError(
        "invalid_wallet_approval",
        byteLength === null
          ? `browser Connect approval.${field} must be 1 to ${MAX_ACCOUNT_PUBLIC_KEY_BYTES} bytes`
          : `browser Connect approval.${field} must be exactly ${byteLength} bytes`,
        error,
      );
    }
  }
  if (!accountIdBindsSingleKey(accountBytes, curve, approval.signingPublicKey)) {
    throw new NexusAppError(
      "invalid_wallet_approval",
      "browser Connect approval.signingPublicKey does not control the approved account",
    );
  }
  return Object.freeze({
    accountId: approval.accountId,
    signingPublicKey: Uint8Array.from(approval.signingPublicKey),
  });
}

function requireNonEmptyString(value, context) {
  if (typeof value !== "string" || value.trim() === "") {
    throw new TypeError(`${context} must be a non-empty string`);
  }
  return value.trim();
}

function normalizeTransferQuantity(value) {
  try {
    if (value instanceof KotodamaQuantity) {
      return NumericV1.encodeQuantityJson(value);
    }
    if (typeof value === "string") {
      return NumericV1.decodeQuantityJson(value).toString();
    }
    if (typeof value === "bigint") {
      return new KotodamaQuantity(value, 0).toString();
    }
    throw new NexusAppError(
      "invalid_transfer_input",
      "transfer quantity must be a KotodamaQuantity, canonical quantity string, or bigint; JavaScript numbers are rejected",
    );
  } catch (error) {
    if (!(error instanceof NumericV1Error)) throw error;
    throw new NexusAppError(
      "invalid_transfer_input",
      `transfer quantity must be canonical and non-negative (${error.code})`,
      error,
    );
  }
}

function irohaPrehash(payloadBytes) {
  const digest = Buffer.from(blake2b256(payloadBytes));
  digest[digest.length - 1] |= 1;
  return digest;
}

function irohaPrehashHex(payloadBytes) {
  const digest = irohaPrehash(payloadBytes);
  return digest.toString("hex");
}

function normalizeAccountChainDiscriminant(value) {
  if (!Number.isSafeInteger(value) || value < 0 || value > 0xffff) {
    throw new NexusAppError(
      "invalid_config",
      "config.chainDiscriminant must be an exact unsigned 16-bit integer",
    );
  }
  return value;
}

function canonicalAccountAddress(accountId, chainDiscriminant, context) {
  if (
    typeof accountId !== "string" ||
    accountId.length === 0 ||
    accountId.length > 32 * 1024 ||
    accountId.trim() !== accountId ||
    Buffer.byteLength(accountId, "utf8") > 32 * 1024
  ) {
    throw new NexusAppError(
      "invalid_account_id",
      `${context} must be an exact bounded canonical I105 account for chain discriminant ${chainDiscriminant}`,
    );
  }
  try {
    const address = AccountAddress.fromI105(accountId, chainDiscriminant);
    if (address.toI105(chainDiscriminant) !== accountId) {
      throw new Error("account does not use its exact canonical I105 form");
    }
    return address;
  } catch (error) {
    // An unavailable native codec cannot determine whether the account is valid.
    if (error?.code === "ERR_IROHA_NATIVE_BINDING") throw error;
    throw new NexusAppError(
      "invalid_account_id",
      `${context} must be an exact canonical I105 account for chain discriminant ${chainDiscriminant}`,
      error,
    );
  }
}

// A single-key account's ID carries no key, only its curve
// (specs/account_id_commitment.md section 2): the signing key comes from the
// caller and is bound by recomputing the ID from it.
function singleKeyAccount(accountId, chainDiscriminant) {
  let address;
  try {
    address = canonicalAccountAddress(
      accountId,
      chainDiscriminant,
      "approved account",
    );
  } catch (error) {
    if (!(error instanceof NexusAppError) || error.code !== "invalid_account_id") throw error;
    throw new NexusAppError(
      "missing_signing_public_key",
      `approved account must be a canonical single-key I105 account for chain discriminant ${chainDiscriminant}`,
      error,
    );
  }
  const canonical = address.canonicalBytes();
  const curve = isSingleKeyAccountId(canonical) ? singleKeyAccountCurve(canonical) : undefined;
  const algorithm = curve === undefined ? undefined : getCurveEntryById(curve)?.algorithm;
  if (!algorithm) {
    throw new NexusAppError(
      "missing_signing_public_key",
      "approved account must be a canonical single-key I105 account",
    );
  }
  return { canonical, curve, algorithm };
}

/**
 * The key that controls `account`: Rust `AccountId::new(key) == account`. The ID
 * carries no key, so a caller must supply one.
 */
function requireAccountSigningKey(account, publicKey, context) {
  if (publicKey === null) {
    throw new NexusAppError(
      "missing_signing_public_key",
      "an account public key is required: the account ID carries none",
    );
  }
  if (!accountIdBindsSingleKey(account.canonical, account.curve, publicKey)) {
    throw new NexusAppError(
      "approval_account_mismatch",
      `${context} does not control the account`,
    );
  }
  return publicKey;
}

function transferSourceAccountId(sourceAssetHoldingId) {
  if (
    typeof sourceAssetHoldingId !== "string" ||
    sourceAssetHoldingId.length === 0 ||
    sourceAssetHoldingId.length > 33 * 1024 ||
    sourceAssetHoldingId.trim() !== sourceAssetHoldingId
  ) {
    throw new NexusAppError(
      "invalid_account_id",
      "transfer source asset must contain one exact canonical owner account",
    );
  }
  const parts = sourceAssetHoldingId.split("#");
  if (parts.length < 2 || parts.length > 3 || parts[1].length === 0) {
    throw new NexusAppError(
      "invalid_account_id",
      "transfer source asset must contain one exact canonical owner account",
    );
  }
  if (parts.length === 3 && parseAssetBalanceScope(parts[2]) === null) {
    throw new NexusAppError(
      "invalid_account_id",
      "transfer source asset scope must be a canonical dataspace:<u64> suffix",
    );
  }
  return parts[1];
}

function validateTransactionSignature(signable, signature) {
  const { signatureAlgorithm, payloadBytes, signingPublicKey } = signable;
  const verified = verifyConnectSignature(
    connectSignatureTag(signatureAlgorithm), signature.signature, irohaPrehash(payloadBytes), signingPublicKey,
  );
  if (!verified) throw new NexusAppError("invalid_signature", "wallet signature does not verify for the signable payload");
  return signature;
}

function nexusSignableErrorCode(error) {
  if (!(error instanceof BrowserTransactionCodecError)) return "invalid_payload";
  if (error.code === "payload_hash_mismatch") return "payload_hash_mismatch";
  if (error.code === "network_id_mismatch") return "network_id_mismatch";
  if (error.code === "authority_mismatch") return "authority_mismatch";
  if (error.code === "invalid_hash") return "invalid_payload_hash";
  if (
    error.code === "invalid_public_key" ||
    (error.code === "invalid_bytes" && error.message.includes("signingPublicKey"))
  ) {
    return "invalid_signing_public_key";
  }
  if (
    error.code === "unsupported_algorithm" &&
    error.message.includes("signatureAlgorithm")
  ) {
    return "unsupported_signature_algorithm";
  }
  return "invalid_payload";
}

function validateNexusTransferSignable(signable, constraints = {}) {
  try {
    return validateBrowserTransferSignable(signable, constraints);
  } catch (error) {
    if (error instanceof NexusAppError) throw error;
    throw new NexusAppError(
      nexusSignableErrorCode(error),
      `invalid canonical Transfer::Asset signable: ${error?.message ?? String(error)}`,
      error,
    );
  }
}

function copyValidatedSignable(signable) {
  return Object.freeze({
    networkId: signable.networkId,
    networkPrefix: signable.networkPrefix,
    payloadBytes: Buffer.from(signable.payloadBytes),
    payloadHashHex: signable.payloadHashHex,
    authority: signable.authority,
    signingPublicKey: Buffer.from(signable.signingPublicKey),
    signatureAlgorithm: signable.signatureAlgorithm,
  });
}

function normalizeConnectSession(session) {
  session = snapshotDataFields(
    session,
    CONNECT_SESSION_FIELDS,
    "connect session",
    "invalid_connect_session",
  );
  const walletLaunchUri = normalizeAliasFamily(
    session,
    ["walletLaunchUri", "wallet_launch_uri", "wallet_uri"],
    "connect session",
    "invalid_connect_session",
  );
  const appLaunchUri = normalizeAliasFamily(
    session,
    ["appLaunchUri", "app_launch_uri", "app_uri"],
    "connect session",
    "invalid_connect_session",
  );
  const tokenApp = normalizeAliasFamily(
    session,
    ["tokenApp", "token_app"],
    "connect session",
    "invalid_connect_session",
  );
  const tokenWallet = normalizeAliasFamily(
    session,
    ["tokenWallet", "token_wallet"],
    "connect session",
    "invalid_connect_session",
  );
  const tokenManagement = normalizeAliasFamily(
    session,
    ["tokenManagement", "token_management"],
    "connect session",
    "invalid_connect_session",
  );
  const tokenRelay = normalizeAliasFamily(
    session,
    ["tokenRelay", "token_relay"],
    "connect session",
    "invalid_connect_session",
  );
  const approvedAccount = normalizeAliasFamily(
    session,
    ["approvedAccountId", "approvedAccount", "approved_account"],
    "connect session",
    "invalid_connect_session",
  );
  const signingPublicKey = normalizeByteAliases(
    session,
    ["signingPublicKey", "signing_public_key"],
    "connect session",
    "invalid_connect_session",
    { maxBytes: 16 * 1024 },
  );
  return {
    sid: requireNonEmptyString(session.sid, "session.sid"),
    walletLaunchUri,
    appLaunchUri,
    tokenApp,
    tokenWallet,
    tokenManagement,
    tokenRelay,
    approvedAccountId: approvedAccount,
    approvedAccount,
    signingPublicKey,
    appSession: session.appSession ?? null,
    preview: session.preview ?? null,
  };
}

function isRawByteSignature(value) {
  return (
    Buffer.isBuffer(value) ||
    value instanceof Uint8Array ||
    ArrayBuffer.isView(value) ||
    value instanceof ArrayBuffer ||
    Array.isArray(value)
  );
}

function normalizeSignature(signature, algorithm) {
  const maxBytes = connectSignatureLength(algorithm);
  let value;
  if (isRawByteSignature(signature) || !signature || typeof signature !== "object") {
    try {
      value = toBuffer(signature, "signature", { maxBytes });
    } catch (error) {
      throw new NexusAppError("invalid_signature", error.message, error);
    }
  } else {
    signature = snapshotDataFields(signature, SIGNATURE_FIELDS, "signature", "invalid_signature");
    for (const label of ["algorithm", "alg"]) {
      if (Object.hasOwn(signature, label) && signature[label] !== algorithm) {
        throw new NexusAppError("unsupported_signature_algorithm", `signature.${label} must match the ${algorithm} account controller`);
      }
    }
    value = normalizeByteAliases(
      signature, ["signature", "bytes", "payload"], "signature", "invalid_signature", { maxBytes },
    );
  }
  if (value?.length !== maxBytes) {
    throw new NexusAppError("invalid_signature", `${algorithm} signature must be ${maxBytes} bytes`);
  }
  return { algorithm, signature: value };
}

function defaultBuildTransferPayload(input) {
  return buildBrowserTransferPayload(input);
}

function finalizeNexusTransaction(signable, signature, publicKey) {
  try {
    return finalizeBrowserSignedTransaction(signable, signature, publicKey);
  } catch (error) {
    if (error instanceof BrowserTransactionCodecError && error.code === "invalid_signature") {
      throw new NexusAppError("invalid_signature", error.message, error);
    }
    throw error;
  }
}

function normalizePayloadBuildResult(result) {
  if (isBytesInput(result)) {
    return {
      payloadBytes: toBuffer(result, "payloadBytes", { maxBytes: MAX_PAYLOAD_BYTES }),
      assertedHashHex: null,
    };
  }
  if (result === null || typeof result !== "object" || Array.isArray(result)) {
    throw new NexusAppError(
      "invalid_payload",
      "transaction codec must return payload bytes or a payload result object",
    );
  }
  const payloadBytes = normalizeByteAliases(
    result,
    PAYLOAD_BYTE_ALIASES,
    "transaction codec result",
    "invalid_payload",
    { maxBytes: MAX_PAYLOAD_BYTES },
  );
  if (payloadBytes === null) {
    throw new NexusAppError(
      "invalid_payload",
      "transaction codec result must include payload bytes",
    );
  }
  const assertedHashHex = normalizeHashAliases(
    result,
    PAYLOAD_HASH_ALIASES,
    "transaction codec result",
    "invalid_payload_hash",
    "payload_hash_mismatch",
  );
  return { payloadBytes, assertedHashHex };
}

function canonicalSignedTransactionHashHex(signedTransaction, networkPrefix) {
  try {
    return exactHashHex(
      _browserSignedTransferTransactionHashHex(signedTransaction, networkPrefix),
      "canonical signed transaction hash",
      "invalid_transaction_hash",
    );
  } catch (error) {
    if (error instanceof NexusAppError) throw error;
    throw new NexusAppError(
      "invalid_signed_transaction",
      "signed transaction must be canonical version-1 single-signature Transfer::Asset bytes",
      error,
    );
  }
}

function normalizeFinalizedTransaction(result, networkPrefix) {
  if (
    result === null ||
    typeof result !== "object" ||
    Array.isArray(result) ||
    isBytesInput(result)
  ) {
    throw new NexusAppError(
      "invalid_transaction_hash",
      "transaction finalizer must return signed bytes and an exact canonical hash",
    );
  }
  const signedTransaction = normalizeByteAliases(
    result,
    SIGNED_BYTE_ALIASES,
    "transaction finalizer result",
    "invalid_signed_transaction",
    { maxBytes: MAX_SIGNED_TRANSACTION_BYTES },
  );
  if (signedTransaction === null) {
    throw new NexusAppError(
      "invalid_signed_transaction",
      "transaction finalizer result must include signed transaction bytes",
    );
  }
  const assertedHashHex = normalizeHashAliases(
    result,
    TRANSACTION_HASH_ALIASES,
    "transaction finalizer result",
    "invalid_transaction_hash",
    "transaction_hash_mismatch",
  );
  if (assertedHashHex === null) {
    throw new NexusAppError(
      "invalid_transaction_hash",
      "transaction finalizer result must include an exact canonical transaction hash",
    );
  }
  const computedHashHex = canonicalSignedTransactionHashHex(signedTransaction, networkPrefix);
  if (assertedHashHex !== computedHashHex) {
    throw new NexusAppError(
      "transaction_hash_mismatch",
      `transaction finalizer hash ${assertedHashHex} does not match canonical hash ${computedHashHex}`,
    );
  }
  return { signedTransaction, hashHex: computedHashHex };
}

// Copy delegated identity fields before waiting. Preserve opaque metadata and
// avoid invoking callback-owned accessors when snapshotting the receipt.
function snapshotSubmission(submission, includePayload = true) {
  if (submission === null || typeof submission !== "object" || isBytesInput(submission)) {
    return submission;
  }
  const fields = Object.getOwnPropertyDescriptors(submission);
  for (const { key } of SUBMISSION_HASH_ALIASES) {
    const field = fields[key];
    if (field?.value !== null && typeof field?.value === "object") {
      const bytes = toBuffer(field.value, `Torii submission.${key}`, { maxBytes: 32 });
      if (Array.isArray(field.value)) field.value = Array.from(bytes);
      else if (field.value instanceof ArrayBuffer) field.value = Uint8Array.from(bytes).buffer;
      else if (Buffer.isBuffer(field.value)) field.value = bytes;
      else field.value = Uint8Array.from(bytes);
    }
  }
  if (includePayload && fields.payload?.value !== undefined) {
    fields.payload.value = snapshotSubmission(fields.payload.value, false);
  }
  return Object.create(Object.getPrototypeOf(submission), fields);
}

function submissionHashHex(submission, expectedHash) {
  if (submission === false) throw new TypeError("Torii submitter refused the transaction");
  if (submission === null || typeof submission !== "object") return null;
  // Delegated submitters may acknowledge a dispatch without a receipt.
  // An explicit refusal must never produce a successful transfer result.
  const accepted = ownDataDescriptor(submission, "accepted", "Torii submission", "invalid_submission_response");
  if (accepted && accepted.value !== true) {
    throw new TypeError("Torii submission.accepted must be true when supplied");
  }
  if (Object.hasOwn(submission, "signature")) {
    // The Node client attaches routing metadata outside the signed wire record.
    const { route: _route, ...receipt } = snapshotDataFields(
      submission,
      new Set(["payload", "signature", "route"]),
      "Torii submission",
      "invalid_transaction_hash",
    );
    validateSubmissionReceipt(receipt, expectedHash);
    return expectedHash;
  }
  const direct = normalizeHashAliases(
    submission,
    SUBMISSION_HASH_ALIASES,
    "Torii submission",
    "invalid_transaction_hash",
    "transaction_hash_mismatch",
  );
  const payloadDescriptor = ownDataDescriptor(
    submission,
    "payload",
    "Torii submission",
    "invalid_transaction_hash",
  );
  const payload = payloadDescriptor?.value;
  const nested =
    payload !== null && typeof payload === "object" && !Array.isArray(payload)
      ? normalizeHashAliases(
          payload,
          SUBMISSION_HASH_ALIASES,
          "Torii submission.payload",
          "invalid_transaction_hash",
          "transaction_hash_mismatch",
        )
      : null;
  if (direct !== null && nested !== null && direct !== nested) {
    throw new NexusAppError(
      "transaction_hash_mismatch",
      "Torii submission hash aliases conflict with submission.payload hash aliases",
    );
  }
  return direct ?? nested;
}

function maybeInvoke(method, receiver, ...args) {
  if (typeof method === "function") {
    return Reflect.apply(method, receiver, args);
  }
  return undefined;
}

function normalizeToriiBaseUrl(value) {
  const literal = requireNonEmptyString(value, "config.toriiBaseUrl");
  let url;
  try {
    url = new URL(literal);
  } catch (error) {
    throw new TypeError("config.toriiBaseUrl must be an absolute HTTP(S) URL", {
      cause: error,
    });
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") {
    throw new TypeError("config.toriiBaseUrl must use HTTP or HTTPS");
  }
  if (url.username || url.password || url.search || url.hash) {
    throw new TypeError(
      "config.toriiBaseUrl must not contain credentials, a query, or a fragment",
    );
  }
  url.pathname = url.pathname
    .replace(/\/+$/u, "")
    .replace(/\/v1(?:\/explorer)?$/iu, "");
  return url.toString().replace(/\/$/u, "");
}

function normalizeNonNegativeInteger(value, fallback, context) {
  if (value === undefined) return fallback;
  if (!Number.isSafeInteger(value) || value < 0) {
    throw new TypeError(`${context} must be a non-negative safe integer`);
  }
  return value;
}

function normalizePositiveInteger(value, context) {
  if (!Number.isSafeInteger(value) || value < 1) {
    throw new TypeError(`${context} must be a positive safe integer`);
  }
  return value;
}

function normalizeStatusScope(value) {
  const scope = value === undefined ? "global" : value;
  if (scope !== "local" && scope !== "global") {
    throw new TypeError("transaction status scope must be local or global");
  }
  return scope;
}

function abortSignalState(signal) {
  if (abortSignalAbortedGetter === null) {
    throw new TypeError("transaction status signal must be an AbortSignal");
  }
  try {
    return {
      aborted: Reflect.apply(abortSignalAbortedGetter, signal, []),
      reason:
        abortSignalReasonGetter === null
          ? undefined
          : Reflect.apply(abortSignalReasonGetter, signal, []),
    };
  } catch (error) {
    throw new TypeError("transaction status signal must be an AbortSignal", {
      cause: error,
    });
  }
}

function abortReasonOrDefault(reason) {
  return reason === undefined ? new Error("operation aborted") : reason;
}

function addAbortSignalListener(signal, listener) {
  abortSignalState(signal);
  if (typeof abortSignalAddEventListener !== "function") {
    throw new TypeError("transaction status signal must be an AbortSignal");
  }
  Reflect.apply(abortSignalAddEventListener, signal, [
    "abort",
    listener,
    { once: true },
  ]);
}

function removeAbortSignalListener(signal, listener) {
  abortSignalState(signal);
  if (typeof abortSignalRemoveEventListener !== "function") {
    throw new TypeError("transaction status signal must be an AbortSignal");
  }
  Reflect.apply(abortSignalRemoveEventListener, signal, ["abort", listener]);
}

function throwIfAbortSignalAborted(signal) {
  if (signal === null) return;
  const { aborted, reason } = abortSignalState(signal);
  if (aborted) throw abortReasonOrDefault(reason);
}

function normalizeTransactionStatusOptions(options = {}) {
  if (options === null || typeof options !== "object" || Array.isArray(options)) {
    throw new TypeError("transaction status options must be an object");
  }
  for (const field of ["successStatuses", "failureStatuses", "terminalStatuses"]) {
    if (Object.getOwnPropertyDescriptor(options, field)) {
      throw new TypeError(
        `transaction status options contains unsupported field ${field}`,
      );
    }
  }
  const unsupported = Object.keys(options).find(
    (field) => !STATUS_WAIT_OPTION_FIELDS.includes(field),
  );
  if (unsupported !== undefined) {
    throw new TypeError(
      `transaction status options contains unsupported field ${unsupported}`,
    );
  }
  if (Object.getOwnPropertyDescriptor(options, "scope")) {
    throw new TypeError(
      "transaction status options contains unsupported field scope; finality waits are global",
    );
  }
  const intervalMs = normalizeNonNegativeInteger(
    options.intervalMs,
    DEFAULT_STATUS_POLL_INTERVAL_MS,
    "transaction status intervalMs",
  );
  const timeoutMs =
    options.timeoutMs === null
      ? null
      : normalizeNonNegativeInteger(
          options.timeoutMs,
          DEFAULT_STATUS_POLL_TIMEOUT_MS,
          "transaction status timeoutMs",
        );
  const maxAttempts =
    options.maxAttempts === undefined || options.maxAttempts === null
      ? null
      : normalizePositiveInteger(
          options.maxAttempts,
          "transaction status maxAttempts",
        );
  if (
    options.onStatus !== undefined &&
    options.onStatus !== null &&
    typeof options.onStatus !== "function"
  ) {
    throw new TypeError("transaction status onStatus must be a function");
  }
  const signal = options.signal ?? null;
  if (signal !== null) {
    if (typeof signal !== "object") {
      throw new TypeError("transaction status signal must be an AbortSignal");
    }
    abortSignalState(signal);
  }
  return Object.freeze({
    intervalMs,
    timeoutMs,
    maxAttempts,
    onStatus: options.onStatus ?? null,
    signal: followAbortSignal(signal),
  });
}

function normalizeFinalizeOptions(rawOptions) {
  const options = snapshotDataFields(
    rawOptions,
    FINALIZE_OPTION_FIELDS,
    "finalize options",
    "invalid_finalize_options",
  );
  if (options.wait !== undefined && typeof options.wait !== "boolean") {
    throw new NexusAppError(
      "invalid_finalize_options",
      "finalize options.wait must be a boolean",
    );
  }
  const shouldWait = options.wait !== false;
  let statusOptions = null;
  if (shouldWait) {
    try {
      const waitOptions = Object.fromEntries(
        STATUS_WAIT_OPTION_FIELDS.map((field) => [field, options[field]]),
      );
      statusOptions = normalizeTransactionStatusOptions(waitOptions);
    } catch (error) {
      throw new NexusAppError(
        "invalid_finalize_options",
        "transaction status options are invalid",
        error,
      );
    }
  } else {
    for (const field of STATUS_WAIT_OPTION_FIELDS) {
      if (ownDataDescriptor(
        options,
        field,
        "finalize options",
        "invalid_finalize_options",
      )) {
        throw new NexusAppError(
          "invalid_finalize_options",
          `finalize options.${field} is not allowed when wait is false`,
        );
      }
    }
  }
  throwIfStatusWaitAborted(statusOptions, shouldWait);
  return { options, shouldWait, statusOptions };
}

function throwIfStatusWaitAborted(statusOptions, shouldWait, context = {}) {
  if (!shouldWait || statusOptions.signal === null) return;
  const { aborted, reason } = abortSignalState(statusOptions.signal);
  if (!aborted) return;
  const cause = abortReasonOrDefault(reason);
  const submitted = context.submissionState === "submitted";
  throw new NexusAppError(
    submitted ? "status_wait_aborted" : "operation_aborted",
    submitted
      ? "transaction status wait was aborted after submission"
      : "transaction submission was aborted before dispatch",
    cause,
    {
      phase: submitted ? "status_wait" : "submission",
      submissionState: submitted ? "submitted" : "not_submitted",
      ...context,
    },
  );
}

function responseHeader(response, name) {
  return typeof response?.headers?.get === "function"
    ? response.headers.get(name)
    : null;
}

async function cancelResponseBody(response, signal = null) {
  try {
    const body = response?.body;
    const cancel = body?.cancel;
    if (typeof cancel === "function") {
      await awaitStatusWithGuards(Reflect.apply(cancel, body, []), {
        signal,
        timeoutMs: null,
      });
    }
  } catch {
    // Cancellation is best-effort; preserve the validation or transport result.
  }
}

async function readBoundedResponseText(
  response,
  context,
  signal = null,
  maxBytes = MAX_TORII_RESPONSE_BYTES,
) {
  const declaredLength = responseHeader(response, "content-length");
  let contentEncoding;
  if (declaredLength !== null && declaredLength !== undefined) {
    if (typeof declaredLength !== "string" || !/^(?:0|[1-9]\d*)$/u.test(declaredLength)) {
      await cancelResponseBody(response, signal);
      throw new Error(`${context} returned an invalid Content-Length`);
    }
    if (BigInt(declaredLength) > BigInt(maxBytes)) {
      await cancelResponseBody(response, signal);
      throw new Error(`${context} exceeds ${maxBytes} response bytes`);
    }
    contentEncoding = responseHeader(response, "content-encoding");
  }
  const checkLength = (length) => {
    if (length > maxBytes) {
      throw new Error(`${context} exceeds ${maxBytes} response bytes`);
    }
    if (declaredLength != null && !matchesFetchContentLength(Number(declaredLength), length, contentEncoding)) {
      throw new Error(`${context} Content-Length does not match its body`);
    }
  };
  const decode = (bytes) => {
    checkLength(bytes.byteLength);
    try {
      // Keep a BOM visible to the parser so it cannot count as an empty 202.
      return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
    } catch (error) {
      throw new Error(`${context} must return valid UTF-8`, { cause: error });
    }
  };
  if (response?.body && typeof response.body.getReader === "function") {
    const reader = response.body.getReader();
    const chunks = [];
    let total = 0;
    try {
      while (true) {
        const { done, value } = await awaitStatusWithGuards(reader.read(), {
          signal,
          timeoutMs: null,
        });
        if (done === true) break;
        if (done !== false || !(value instanceof Uint8Array)) {
          throw new Error(`${context} returned an invalid response stream`);
        }
        if (chunks.length >= MAX_TORII_RESPONSE_CHUNKS) {
          throw new Error(`${context} returned too many response chunks`);
        }
        total += value.byteLength;
        if (total > maxBytes) {
          throw new Error(`${context} exceeds ${maxBytes} response bytes`);
        }
        // Custom transports can reuse the same storage on the next read.
        chunks.push(new Uint8Array(value));
      }
    } catch (error) {
      try {
        Promise.resolve(reader.cancel?.(error)).catch(() => {});
      } catch {
        // Preserve the original bounded-read failure.
      }
      throw error;
    } finally {
      try {
        reader.releaseLock?.();
      } catch {
        // Some transports cannot release a reader with an outstanding read.
      }
    }
    const bytes = new Uint8Array(total);
    let offset = 0;
    for (const chunk of chunks) {
      bytes.set(chunk, offset);
      offset += chunk.byteLength;
    }
    return decode(bytes);
  }
  if (typeof response?.arrayBuffer === "function") {
    const bytes = new Uint8Array(
      await awaitStatusWithGuards(response.arrayBuffer(), {
        signal,
        timeoutMs: null,
      }),
    );
    return decode(bytes);
  }
  if (typeof response?.text === "function") {
    const text = await awaitStatusWithGuards(response.text(), {
      signal,
      timeoutMs: null,
    });
    checkLength(Buffer.byteLength(text, "utf8"));
    return text;
  }
  throw new Error(`${context} returned an unreadable response body`);
}

function normalizePublicPipelineStatus(payload, context) {
  if (payload === null || typeof payload !== "object" || Array.isArray(payload)) {
    throw new TypeError(`${context} must be an object`);
  }
  const rootFields = new Set(["hash", "status", "scope", "resolved_from"]);
  const unexpectedRootFields = Object.keys(payload).filter(
    (field) => !rootFields.has(field),
  );
  if (unexpectedRootFields.length > 0) {
    throw new TypeError(
      `${context} contains retired or unsupported fields: ${unexpectedRootFields.join(", ")}`,
    );
  }
  const hash = exactHashHex(
    payload.hash,
    `${context}.hash`,
    "invalid_transaction_hash",
  );
  if (
    payload.status === null ||
    typeof payload.status !== "object" ||
    Array.isArray(payload.status)
  ) {
    throw new TypeError(`${context}.status must be an object`);
  }
  const statusFields = new Set(["kind", "block_height"]);
  const unexpectedStatusFields = Object.keys(payload.status).filter(
    (field) => !statusFields.has(field),
  );
  if (unexpectedStatusFields.length > 0) {
    throw new TypeError(
      `${context}.status contains retired or unsupported fields: ${unexpectedStatusFields.join(", ")}`,
    );
  }
  if (
    typeof payload.status.kind !== "string" ||
    !PIPELINE_STATUS_KINDS.has(payload.status.kind)
  ) {
    throw new TypeError(`${context}.status.kind is missing or unsupported`);
  }
  const status = { kind: payload.status.kind };
  if (payload.status.block_height !== undefined ||
      (status.kind === "Applied" && payload.resolved_from === "state")) {
    if (
      !Number.isSafeInteger(payload.status.block_height) ||
      payload.status.block_height <= 0
    ) {
      throw new TypeError(
        `${context}.status.block_height must be a positive safe integer`,
      );
    }
    status.block_height = payload.status.block_height;
  }
  if (!["local", "global"].includes(payload.scope)) {
    throw new TypeError(`${context}.scope is unsupported`);
  }
  if (!PIPELINE_STATUS_SOURCES.has(payload.resolved_from)) {
    throw new TypeError(`${context}.resolved_from is unsupported`);
  }
  return Object.freeze({
    hash,
    status: Object.freeze(status),
    scope: payload.scope,
    resolved_from: payload.resolved_from,
  });
}

function requirePipelineStatusIdentity(payload, expectedHash, expectedScope, context) {
  if (payload.hash !== expectedHash) {
    throw new TypeError(`${context}.hash must match the requested transaction`);
  }
  if (payload.scope !== expectedScope) {
    throw new TypeError(`${context}.scope must be ${expectedScope}`);
  }
}

function classifyPipelineStatus(payload, expectedHash, context) {
  if (payload === null || typeof payload !== "object" || Array.isArray(payload)) {
    throw new TypeError(`${context} must be an object`);
  }
  requirePipelineStatusIdentity(payload, expectedHash, "global", context);
  if (
    payload.status === null ||
    typeof payload.status !== "object" ||
    Array.isArray(payload.status) ||
    typeof payload.status.kind !== "string" ||
    !PIPELINE_STATUS_KINDS.has(payload.status.kind)
  ) {
    throw new TypeError(`${context}.status.kind is missing or unsupported`);
  }
  const kind = payload.status.kind;
  const resolvedFrom = payload.resolved_from;
  if (!PIPELINE_STATUS_SOURCES.has(resolvedFrom)) {
    throw new TypeError(`${context}.resolved_from is unsupported`);
  }
  if (payload.status.block_height !== undefined || (kind === "Applied" && resolvedFrom === "state")) {
    if (
      !Number.isSafeInteger(payload.status.block_height) ||
      payload.status.block_height <= 0
    ) {
      throw new TypeError(
        `${context} ${kind} status must have a positive block height`,
      );
    }
  }
  return { kind, resolvedFrom };
}

function requireAuthoritativeAppliedStatus(snapshot, expectedHash, context) {
  const { kind, resolvedFrom } = classifyPipelineStatus(
    snapshot,
    expectedHash,
    context,
  );
  if (kind !== "Applied" || resolvedFrom !== "state") {
    throw new TypeError(
      `${context} must be state-resolved Applied finality`,
    );
  }
  Object.freeze(snapshot.status);
  return Object.freeze(snapshot);
}

function awaitStatusWithGuards(value, statusOptions, startedAt, observer) {
  const { signal, timeoutMs, snapshot, discard, preferReady } = statusOptions;
  if (!snapshot && signal === null && timeoutMs === null) return Promise.resolve(value);
  return new Promise((resolve, reject) => {
    let settled = false;
    let timeout = null;
    const deadline = timeoutMs === null ? null : (startedAt ?? performance.now()) + timeoutMs;
    const cleanup = () => {
      if (timeout !== null) clearTimeout(timeout);
      if (signal !== null) {
        try {
          removeAbortSignalListener(signal, listener);
        } catch {
          // Listener cleanup is best-effort after the wait has settled.
        }
      }
    };
    const finish = (callback, result) => {
      if (settled) return;
      settled = true;
      cleanup();
      callback(result);
    };
    const onAbort = () => {
      try {
        const { reason } = abortSignalState(signal);
        finish(reject, abortReasonOrDefault(reason));
      } catch (error) {
        finish(reject, error);
      }
    };
    const listener = preferReady ? () => queueMicrotask(onAbort) : onAbort;
    const expire = () => finish(reject, BrowserTransactionStatusTimeoutError.elapsed(timeoutMs));
    // Observe the underlying promise before any synchronous abort path can
    // settle this guard. A late rejection must never become unhandled merely
    // because cancellation won the race.
    const receive = (result) => {
      // Close progress in the first reaction, before even reading result getters.
      observer?.close();
      if (settled) {
        discard?.(result);
        return;
      }
      // Snapshot in the first reaction, before a transport can recycle the
      // record. Keep validation errors distinct from transport failures.
      if (deadline !== null && performance.now() >= deadline) expire();
      else if (!snapshot) finish(resolve, result);
      else {
        try {
          finish(resolve, { original: result, value: snapshot(result) });
        } catch (error) {
          finish(resolve, { original: result, error });
        }
      }
    };
    if (snapshot && typeof value?.then !== "function") {
      // A synchronous submitter can recycle its record in the next microtask.
      receive(value);
      return;
    }
    Promise.resolve(value).then(receive, (error) => {
      observer?.close();
      finish(reject, error);
    });
    if (signal !== null) {
      try {
        // An already returned acknowledgement still counts if the submitter
        // cancelled synchronously. A pending dispatch remains uncertain.
        addAbortSignalListener(signal, listener);
        if (preferReady && abortSignalState(signal).aborted) listener();
        else throwIfAbortSignalAborted(signal);
      } catch (error) {
        finish(reject, error);
        return;
      }
    }
    const scheduleTimeout = () => {
      if (deadline === null || settled) return;
      const remaining = deadline - performance.now();
      if (remaining <= 0) expire();
      else timeout = setTimeout(scheduleTimeout, Math.min(remaining, 2_147_483_647));
    };
    scheduleTimeout();
  });
}

class BrowserTransactionRejectedError extends Error {
  constructor(status, payload) {
    super(`transaction reached fixed failure status ${status}`);
    this.name = "BrowserTransactionRejectedError";
    this.status = status;
    this.payload = payload;
  }
}

class BrowserTransactionStatusTimeoutError extends Error {
  static elapsed(timeoutMs, attempts = null, payload = null) {
    return new BrowserTransactionStatusTimeoutError(
      `transaction status did not reach state-resolved Applied finality within ${timeoutMs}ms`,
      attempts,
      payload,
    );
  }

  constructor(message, attempts, payload) {
    super(message);
    this.name = "BrowserTransactionStatusTimeoutError";
    this.attempts = attempts;
    this.payload = payload;
  }
}

class BrowserToriiPipelineClient {
  constructor(baseUrl, fetchImpl, chainDiscriminant) {
    this.baseUrl = normalizeToriiBaseUrl(baseUrl);
    this.fetchImpl = fetchImpl ?? globalThis.fetch?.bind(globalThis);
    this.chainDiscriminant = chainDiscriminant;
    if (typeof this.fetchImpl !== "function") {
      throw new TypeError("browser Nexus Torii submission requires fetch");
    }
  }

  async _open(path, init, externalSignal) {
    const controller = new AbortController();
    if (externalSignal != null) abortSignalState(externalSignal);
    const signal = externalSignal == null ? controller.signal
      : followAbortSignals([externalSignal, controller.signal]);
    const timeout = setTimeout(
      () => controller.abort(new Error("Torii request timed out")),
      DEFAULT_TORII_REQUEST_TIMEOUT_MS,
    );
    try {
      throwIfAbortSignalAborted(signal);
      const url = new URL(`${this.baseUrl}${path}`).href;
      const response = await awaitStatusWithGuards(
        this.fetchImpl(url, {
          credentials: "omit",
          redirect: "error",
          referrerPolicy: "no-referrer",
          ...init,
          // Fetch listeners must not suppress the response deadline.
          signal: followAbortSignal(signal),
        }),
        { signal, timeoutMs: null, discard: (late) => { void cancelResponseBody(late, signal); } },
      );
      if (!response || !Number.isInteger(response.status)) {
        throw new Error("Torii fetch returned an invalid response");
      }
      if (response.redirected === true) {
        await cancelResponseBody(response, signal);
        throwIfAbortSignalAborted(signal);
        throw new Error("Torii refused a redirected response");
      }
      if (response.url && response.url !== url) {
        await cancelResponseBody(response, signal);
        throwIfAbortSignalAborted(signal);
        const context = init.method === "GET" ? "transaction status" : "transaction receipt";
        throw new TypeError(`${context} URL differs from the configured pipeline endpoint`);
      }
      return {
        response,
        signal,
        close: () => {
          clearTimeout(timeout);
          controller.abort(new Error("Torii response closed"));
        },
      };
    } catch (error) {
      clearTimeout(timeout);
      throw error;
    }
  }

  async submitTransaction(payload, { signal } = {}) {
    const signedTransaction = toBuffer(payload, "signed transaction", {
      maxBytes: MAX_SIGNED_TRANSACTION_BYTES,
    });
    const hash = canonicalSignedTransactionHashHex(signedTransaction, this.chainDiscriminant);
    const path = "/v1/pipeline/transactions";
    const request = await this._open(
      path,
      {
        method: "POST",
        cache: "no-store",
        headers: {
          Accept: "application/json",
          "Content-Type": "application/x-norito",
        },
        body: Buffer.from(signedTransaction),
      },
      signal,
    );
    try {
      const { response, signal } = request;
      if (response.status !== 202) {
        await cancelResponseBody(response, signal);
        throwIfAbortSignalAborted(signal);
        throw new Error(`Torii transaction submission returned HTTP ${response.status}`);
      }
      try {
        requireSubmissionReceiptHeaders((name) => responseHeader(response, name), hash);
      } catch (error) {
        await cancelResponseBody(response, signal);
        throwIfAbortSignalAborted(signal);
        throw error;
      }
      const text = await readBoundedResponseText(
        response,
        "Torii submission",
        signal,
      );
      return parseSubmissionReceiptJson(text, responseHeader(response, "content-type"), hash);
    } finally {
      request.close();
    }
  }

  async getTransactionStatus(hashHex, options = {}) {
    const hash = exactHashHex(
      hashHex,
      "transaction status hash",
      "invalid_transaction_hash",
    );
    if (options === null || typeof options !== "object" || Array.isArray(options)) {
      throw new TypeError("transaction status options must be an object");
    }
    const unsupported = Object.keys(options).find(
      (field) => !STATUS_READ_OPTION_FIELDS.has(field),
    );
    if (unsupported !== undefined) {
      throw new TypeError(
        `transaction status options contains unsupported field ${unsupported}`,
      );
    }
    const scope = normalizeStatusScope(options.scope);
    const query = new URLSearchParams({ hash, scope });
    const request = await this._open(
      `/v1/pipeline/transactions/status?${query.toString()}`,
      {
        method: "GET",
        cache: "no-store",
        headers: { Accept: "application/json" },
      },
      options.signal,
    );
    try {
      const { response, signal } = request;
      if (response.status === 404) {
        const text = await readBoundedResponseText(
          response,
          "Torii transaction status",
          signal,
          PIPELINE_STATUS_MISS_MAX_BYTES,
        );
        throwIfAbortSignalAborted(signal);
        assertPipelineTransactionStatusMiss(
          text,
          responseHeader(response, "content-type"),
          hash,
          scope,
          responseHeader(response, "x-iroha-reject-code"),
        );
        return null;
      }
      if (response.status !== 200) {
        await cancelResponseBody(response, signal);
        throwIfAbortSignalAborted(signal);
        throw new Error(`Torii transaction status returned HTTP ${response.status}`);
      }
      try {
        requireNoRejectionCode((name) => responseHeader(response, name), "Torii transaction status");
        if (!isExactJsonMediaType(responseHeader(response, "content-type"))) {
          throw new TypeError("Torii transaction status must use application/json");
        }
      } catch (error) {
        await cancelResponseBody(response, signal);
        throwIfAbortSignalAborted(signal);
        throw error;
      }
      const text = await readBoundedResponseText(
        response,
        "Torii transaction status",
        signal,
      );
      const payload = normalizePublicPipelineStatus(
        text === "" ? null : parseStrictLosslessIntegerJson(text, "Torii transaction status"),
        "Torii transaction status",
      );
      requirePipelineStatusIdentity(payload, hash, scope, "Torii transaction status");
      return payload;
    } finally {
      request.close();
    }
  }

  async waitForTransactionStatus(hashHex, options = {}) {
    const normalized = normalizeTransactionStatusOptions(options);
    return pollPipelineTransactionStatus({
      ...normalized,
      subscribeAbort: (signal, interrupt) => {
        throwIfAbortSignalAborted(signal);
        const onAbort = () => interrupt(abortReasonOrDefault(abortSignalState(signal).reason));
        addAbortSignalListener(signal, onAbort);
        return () => removeAbortSignalListener(signal, onAbort);
      },
      client: this, hash: hashHex,
      classify: (payload) => classifyPipelineStatus(payload, hashHex, "transaction status response"),
      statusError: (kind, payload) => new BrowserTransactionRejectedError(kind, payload),
      timeoutError: (attempts, payload, attemptsExhausted) => {
        if (!attemptsExhausted) {
          return BrowserTransactionStatusTimeoutError.elapsed(normalized.timeoutMs, attempts, payload);
        }
        return new BrowserTransactionStatusTimeoutError(
          `transaction status did not reach state-resolved Applied finality after ${attempts} attempts`,
          attempts,
          payload,
        );
      },
    });
  }
}

export class NexusAppError extends Error {
  constructor(code, message, cause, context = {}) {
    super(message);
    this.name = "NexusAppError";
    Object.defineProperties(this, {
      code: {
        value: code,
        enumerable: true,
      },
      ...(arguments.length >= 3
        ? {
            cause: {
              value: cause,
              enumerable: true,
            },
          }
        : {}),
      phase: {
        value: context.phase ?? "validation",
        enumerable: true,
      },
      submissionState: {
        value: context.submissionState ?? "not_submitted",
        enumerable: true,
      },
      ...(context.signedTransactionHashHex === undefined
        ? {}
        : {
            signedTransactionHashHex: {
              value: context.signedTransactionHashHex,
              enumerable: true,
            },
          }),
      ...(context.submission === undefined
        ? {}
        : {
            submission: {
              value: context.submission,
              enumerable: true,
            },
          }),
      ...(context.status === undefined
        ? {}
        : {
            status: {
              value: context.status,
              enumerable: true,
            },
          }),
    });
  }
}

export class NexusAppClient {
  constructor(config = {}) {
    config = snapshotDataFields(
      config,
      CONFIG_FIELDS,
      "config",
      "invalid_config",
    );
    normalizeAliasFamily(
      config,
      ["authority", "accountId"],
      "config",
      "invalid_config",
    );
    normalizeAccountChainDiscriminant(config.chainDiscriminant);
    this.config = config;
    this.connect = config.connectTransport ?? config.connect ?? null;
    this.transactionCodec = config.transactionCodec ?? null;
    this.toriiClient =
      config.toriiClient ??
      (config.toriiBaseUrl || config.baseUrl
        ? new BrowserToriiPipelineClient(
            config.toriiBaseUrl ?? config.baseUrl,
            config.fetchImpl,
            config.chainDiscriminant,
          )
        : null);
  }

  requireAccountChainDiscriminant() {
    if (this.config.chainDiscriminant === undefined) {
      throw new NexusAppError(
        "invalid_config",
        "config.chainDiscriminant is required for Nexus account operations",
      );
    }
    return normalizeAccountChainDiscriminant(this.config.chainDiscriminant);
  }

  async startConnect(options = {}) {
    options = snapshotDataFields(
      options,
      CONNECT_OPTION_FIELDS,
      "connect options",
      "invalid_connect_options",
    );
    let injected;
    try {
      const connect = this.connect;
      const startConnect = connect?.startConnect;
      injected = await maybeInvoke(
        startConnect,
        connect,
        options,
        this.config,
      );
    } catch (error) {
      throw new NexusAppError(
        "connect_start_failed",
        "Connect session registration failed",
        error,
      );
    }
    if (injected !== undefined) {
      return normalizeConnectSession(injected);
    }
    const baseUrl = requireNonEmptyString(
      this.config.connectBaseUrl ?? this.config.toriiBaseUrl ?? this.config.baseUrl,
      "config.baseUrl",
    );
    const networkId = options.networkId ?? this.config.networkId;
    networkIdBytes(networkId, "networkId");
    const node = options.node ?? this.config.node ?? null;
    const preview = createConnectSessionPreview({
      networkId,
      node,
      appKeyPair: options.appKeyPair,
      nonce: options.nonce,
      protocol: options.protocol,
    });
    const registered = await registerConnectSession(
      baseUrl,
      preview,
      { node, fetchImpl: this.config.fetchImpl },
    );
    const normalizedRegistered = normalizeConnectSession(registered);
    return normalizeConnectSession({
      ...normalizedRegistered,
      preview,
      walletLaunchUri: normalizedRegistered.walletLaunchUri ?? preview.walletUri,
      appLaunchUri: normalizedRegistered.appLaunchUri ?? preview.appUri,
    });
  }

  async awaitApproval(session) {
    const chainDiscriminant = this.requireAccountChainDiscriminant();
    const normalized = normalizeConnectSession(session);
    let injected;
    try {
      const connect = this.connect;
      const awaitApproval = connect?.awaitApproval;
      injected = await maybeInvoke(
        awaitApproval,
        connect,
        normalized,
        this.config,
      );
    } catch (error) {
      throw new NexusAppError(
        "connect_approval_failed",
        "Connect wallet approval failed",
        error,
      );
    }
    let approved = injected;
    if (approved === undefined) {
      const appSession =
        normalized.appSession ??
        createConnectAppSession({
          baseUrl: this.config.connectBaseUrl ?? this.config.toriiBaseUrl ?? this.config.baseUrl,
          preview: normalized.preview,
          session: {
            sid: normalized.sid,
            token_app: normalized.tokenApp,
            token_relay: normalized.tokenRelay,
          },
          appMeta: this.config.appMeta ?? this.config.appMetadata ?? null,
          permissions: this.config.permissions ?? null,
          webSocketImpl: this.config.webSocketImpl,
          allowInsecure: this.config.allowInsecure,
        });
      normalized.appSession = appSession;
      let waitForApproval;
      try {
        waitForApproval = appSession?.waitForApproval;
      } catch (error) {
        throw new NexusAppError(
          "connect_session_unapproved",
          "Connect approval capability could not be resolved",
          error,
        );
      }
      if (typeof waitForApproval !== "function") {
        throw new NexusAppError(
          "connect_session_unapproved",
          "Connect app session cannot await wallet approval",
        );
      }
      let browserApproval;
      try {
        browserApproval = await Reflect.apply(waitForApproval, appSession, []);
      } catch (error) {
        throw new NexusAppError(
          "connect_approval_failed",
          "Connect wallet approval failed",
          error,
        );
      }
      approved = projectBrowserConnectApproval(browserApproval, normalized.preview, this.config);
    }
    approved = snapshotDataFields(
      approved,
      APPROVAL_FIELDS,
      "wallet approval",
      "invalid_wallet_approval",
    );
    if (approved.session !== undefined && approved.session !== null) {
      throw new NexusAppError(
        "approval_session_mismatch",
        "wallet approval must not replace the caller's Connect session",
      );
    }
    const accountIdRaw = normalizeAliasFamily(
      approved,
      ["accountId", "account_id"],
      "wallet approval",
      "invalid_wallet_approval",
    );
    if (
      typeof accountIdRaw !== "string" ||
      accountIdRaw.length === 0 ||
      accountIdRaw.trim() !== accountIdRaw
    ) {
      throw new NexusAppError(
        "approval_missing_account",
        "wallet approval did not include an exact account",
      );
    }
    canonicalAccountAddress(
      accountIdRaw,
      chainDiscriminant,
      "wallet approval account",
    );
    const accountId = accountIdRaw;
    const configuredAuthority = normalizeAliasFamily(
      this.config,
      ["authority", "accountId"],
      "config",
      "invalid_config",
    );
    if (configuredAuthority !== null) {
      canonicalAccountAddress(
        configuredAuthority,
        chainDiscriminant,
        "configured authority",
      );
    }
    if (normalized.approvedAccountId !== null) {
      canonicalAccountAddress(
        normalized.approvedAccountId,
        chainDiscriminant,
        "Connect session approved account",
      );
    }
    for (const [context, assertedAccount] of [
      ["configured authority", configuredAuthority],
      ["Connect session approved account", normalized.approvedAccountId],
    ]) {
      if (assertedAccount !== null && assertedAccount !== accountId) {
        throw new NexusAppError(
          "approval_account_mismatch",
          `${context} does not match the wallet approval account`,
        );
      }
    }
    // The approval names its signing key; the key must control the account
    // (specs/account_id_commitment.md section 6.4). It is never read out of
    // the account ID.
    const accountBytes = canonicalAccountAddress(accountId, chainDiscriminant, "wallet approval account").canonicalBytes();
    if (!isSingleKeyAccountId(accountBytes)) throw new NexusAppError("missing_signing_public_key", "approval requires a single-key account");
    const accountCurve = singleKeyAccountCurve(accountBytes);
    const approvedSigningPublicKey = normalizeByteAliases(
      approved,
      ["signingPublicKey", "signing_public_key"],
      "wallet approval",
      "invalid_wallet_approval",
      { maxBytes: MAX_ACCOUNT_PUBLIC_KEY_BYTES },
    );
    const signingPublicKey = normalizeConsistentByteSources(
        [
          {
            value: this.config.signingPublicKey,
            context: "config.signingPublicKey",
          },
          {
            value: normalized.signingPublicKey,
            context: "connect session.signingPublicKey",
          },
          {
            value: approvedSigningPublicKey,
            context: "wallet approval.signingPublicKey",
          },
        ],
        "approval_account_mismatch",
        { maxBytes: MAX_ACCOUNT_PUBLIC_KEY_BYTES },
      );
    if (signingPublicKey === null) {
      throw new NexusAppError(
        "missing_signing_public_key",
        "wallet approval did not name the account's signing key",
      );
    }
    if (!accountIdBindsSingleKey(accountBytes, accountCurve, signingPublicKey)) {
      throw new NexusAppError(
        "approval_account_mismatch",
        "wallet approval signing key does not control the approved account",
      );
    }
    normalized.approvedAccountId = accountId;
    normalized.approvedAccount = accountId;
    normalized.signingPublicKey = Buffer.from(signingPublicKey);
    return {
      accountId,
      signingPublicKey: Buffer.from(signingPublicKey),
      session: normalized,
    };
  }

  buildTransferDraft(input = {}) {
    const chainDiscriminant = this.requireAccountChainDiscriminant();
    input = snapshotDataFields(
      input,
      TRANSFER_DRAFT_FIELDS,
      "transfer input",
      "invalid_transfer_input",
    );
    const inputAuthority = normalizeAliasFamily(
      input,
      ["authority", "accountId", "sourceAccountId"],
      "transfer input",
      "invalid_transfer_input",
    );
    const configuredAuthority = normalizeAliasFamily(
      this.config,
      ["authority", "accountId"],
      "config",
      "invalid_config",
    );
    if (configuredAuthority !== null) {
      canonicalAccountAddress(
        configuredAuthority,
        chainDiscriminant,
        "configured authority",
      );
    }
    const authority = inputAuthority ?? configuredAuthority;
    if (!authority) {
      throw new NexusAppError(
        "missing_authority",
        "transfer authority is required",
      );
    }
    const sourceAssetHoldingId = normalizeAliasFamily(
      input,
      ["sourceAssetHoldingId", "sourceAssetId", "assetId"],
      "transfer input",
      "invalid_transfer_input",
    );
    const destinationAccountId = normalizeAliasFamily(
      input,
      ["destinationAccountId", "destination", "to"],
      "transfer input",
      "invalid_transfer_input",
    );
    canonicalAccountAddress(
      authority,
      chainDiscriminant,
      "transfer authority",
    );
    canonicalAccountAddress(
      destinationAccountId,
      chainDiscriminant,
      "transfer destination account",
    );
    canonicalAccountAddress(
      transferSourceAccountId(sourceAssetHoldingId),
      chainDiscriminant,
      "transfer source asset owner",
    );
    const networkId = input.networkId ?? this.config.networkId;
    try {
      networkIdBytes(networkId, "networkId");
    } catch (error) {
      throw new NexusAppError(
        "invalid_transfer_input",
        error instanceof Error ? error.message : "networkId must be a NetworkId",
        error,
      );
    }
    const quantity = normalizeTransferQuantity(input.quantity);
    if (input.feePayment === undefined) {
      throw new NexusAppError(
        "missing_fee_payment",
        "transfer input requires a signature-bound feePayment intent",
      );
    }
    let transactionCodec;
    let payloadBuilder = null;
    let payloadHasher = null;
    try {
      transactionCodec = this.transactionCodec;
      if (transactionCodec !== null) {
        payloadBuilder = transactionCodec.buildTransferPayload ?? null;
        payloadHasher = transactionCodec.payloadHashHex ?? null;
      }
    } catch (error) {
      throw new NexusAppError(
        "invalid_transaction_codec",
        "transaction codec payload capabilities could not be resolved",
        error,
      );
    }
    if (transactionCodec !== null) {
      for (const [name, method] of [
        ["buildTransferPayload", payloadBuilder],
        ["payloadHashHex", payloadHasher],
      ]) {
        if (method !== null && typeof method !== "function") {
          throw new NexusAppError(
            "invalid_transaction_codec",
            `transaction codec ${name} must be a function`,
          );
        }
      }
    }
    let draftInput;
    let payloadResult;
    try {
      const timing = normalizeTransactionTiming(input);
      // Preserve explicit integers losslessly. Only the clock and default TTL
      // are converted back to numbers for the public draft input.
      draftInput = {
        networkId,
        authority,
        sourceAssetHoldingId,
        quantity,
        destinationAccountId,
        metadata: input.metadata ?? null,
        creationTimeMs: input.creationTimeMs ?? Number(timing.creationTimeMs),
        ttlMs: input.ttlMs ?? Number(timing.ttlMs),
        nonce: input.nonce ?? null,
        feePayment: input.feePayment,
      };
      const payloadInput = { ...draftInput, networkPrefix: chainDiscriminant };
      payloadResult =
        payloadBuilder === null
          ? defaultBuildTransferPayload(payloadInput)
          : Reflect.apply(payloadBuilder, transactionCodec, [payloadInput]);
    } catch (error) {
      throw new NexusAppError(
        "invalid_payload",
        "transaction payload construction failed",
        error,
      );
    }
    const { payloadBytes, assertedHashHex } = normalizePayloadBuildResult(payloadResult);
    if (payloadBytes.length === 0) {
      throw new NexusAppError("invalid_payload", "payloadBytes must not be empty");
    }
    const payloadHashHex = irohaPrehashHex(payloadBytes);
    if (assertedHashHex !== null && assertedHashHex !== payloadHashHex) {
      throw new NexusAppError(
        "payload_hash_mismatch",
        `transaction codec payload hash ${assertedHashHex} does not match canonical hash ${payloadHashHex}`,
      );
    }
    if (payloadHasher !== null) {
      let codecHash;
      try {
        codecHash = Reflect.apply(payloadHasher, transactionCodec, [
          Buffer.from(payloadBytes),
          chainDiscriminant,
        ]);
      } catch (error) {
        throw new NexusAppError(
          "invalid_payload_hash",
          "transaction codec payload hasher failed",
          error,
        );
      }
      const codecHashHex = exactHashHex(
        codecHash,
        "transactionCodec.payloadHashHex result",
        "invalid_payload_hash",
      );
      if (codecHashHex !== payloadHashHex) {
        throw new NexusAppError(
          "payload_hash_mismatch",
          `transaction codec payloadHashHex ${codecHashHex} does not match canonical hash ${payloadHashHex}`,
        );
      }
    }
    const account = singleKeyAccount(authority, chainDiscriminant);
    const signingPublicKey = requireAccountSigningKey(
      account,
      normalizeConsistentByteSources(
        [
          {
            value: input.signingPublicKey,
            context: "transfer input.signingPublicKey",
          },
          {
            value: this.config.signingPublicKey,
            context: "config.signingPublicKey",
          },
        ],
        "approval_account_mismatch",
        { maxBytes: MAX_ACCOUNT_PUBLIC_KEY_BYTES },
      ),
      "transfer signing public key",
    );
    return {
      input: { ...draftInput, signingPublicKey },
      signable: {
        networkId,
        networkPrefix: chainDiscriminant,
        payloadBytes,
        payloadHashHex,
        authority,
        signingPublicKey,
        signatureAlgorithm: account.algorithm,
      },
    };
  }

  async requestSignature(session, signable, options = {}) {
    const { signal = null } = snapshotDataFields(
      options, SIGNATURE_OPTION_FIELDS, "signature options", "invalid_signature_options",
    );
    const guard = { signal: followAbortSignal(signal), timeoutMs: null };
    throwIfStatusWaitAborted(guard, true);
    const chainDiscriminant = this.requireAccountChainDiscriminant();
    const normalizedSession = normalizeConnectSession(session);
    const configuredAuthority = normalizeAliasFamily(
      this.config,
      ["authority", "accountId"],
      "config",
      "invalid_config",
    );
    const approvedAccount = normalizedSession.approvedAccountId;
    if (configuredAuthority !== null) {
      canonicalAccountAddress(
        configuredAuthority,
        chainDiscriminant,
        "configured authority",
      );
    }
    if (approvedAccount !== null) {
      canonicalAccountAddress(
        approvedAccount,
        chainDiscriminant,
        "Connect session approved account",
      );
    }
    if (
      approvedAccount !== null &&
      configuredAuthority !== null &&
      approvedAccount !== configuredAuthority
    ) {
      throw new NexusAppError(
        "approval_account_mismatch",
        "Connect session approved account conflicts with the configured authority",
      );
    }
    const expectedSigningPublicKey = normalizeConsistentByteSources(
      [
        {
          value: normalizedSession.signingPublicKey,
          context: "connect session.signingPublicKey",
        },
        {
          value: this.config.signingPublicKey,
          context: "config.signingPublicKey",
        },
      ],
      "approval_account_mismatch",
      { maxBytes: MAX_ACCOUNT_PUBLIC_KEY_BYTES },
    );
    if (expectedSigningPublicKey !== null && (approvedAccount ?? configuredAuthority) !== null) {
      requireAccountSigningKey(
        singleKeyAccount(approvedAccount ?? configuredAuthority, chainDiscriminant),
        expectedSigningPublicKey,
        "the session or configured signing public key",
      );
    }
    const canonicalSignable = validateNexusTransferSignable(signable, {
      networkId: this.config.networkId ?? null,
      networkPrefix: chainDiscriminant,
      authority: approvedAccount ?? configuredAuthority,
      signingPublicKey: expectedSigningPublicKey,
    });
    canonicalAccountAddress(
      canonicalSignable.authority,
      chainDiscriminant,
      "signable authority",
    );
    requireAccountSigningKey(
      singleKeyAccount(canonicalSignable.authority, chainDiscriminant),
      normalizeConsistentByteSources(
        [
          {
            value: canonicalSignable.signingPublicKey,
            context: "signable.signingPublicKey",
          },
        ],
        "approval_account_mismatch",
        { maxBytes: MAX_ACCOUNT_PUBLIC_KEY_BYTES },
      ),
      "signable.signingPublicKey",
    );
    let injected;
    try {
      const connect = this.connect;
      const requestSignature = connect?.requestSignature;
      throwIfStatusWaitAborted(guard, true);
      injected = await awaitStatusWithGuards(maybeInvoke(
        requestSignature,
        connect,
        normalizedSession,
        copyValidatedSignable(canonicalSignable),
        this.config,
      ), guard);
    } catch (error) {
      throwIfStatusWaitAborted(guard, true);
      throw new NexusAppError(
        "wallet_signature_failed",
        "wallet signature request failed",
        error,
      );
    }
    throwIfStatusWaitAborted(guard, true);
    if (injected !== undefined) {
      return validateTransactionSignature(canonicalSignable, normalizeSignature(injected, canonicalSignable.signatureAlgorithm));
    }
    const appSession = normalizedSession.appSession;
    let signTransaction;
    try {
      signTransaction = appSession?.signTransaction;
    } catch (error) {
      throw new NexusAppError(
        "connect_session_unapproved",
        "Connect signing capability could not be resolved",
        error,
      );
    }
    if (typeof signTransaction !== "function") {
      throw new NexusAppError(
        "connect_session_unapproved",
        "Connect app session is not approved or cannot sign transactions",
      );
    }
    let signature;
    try {
      throwIfStatusWaitAborted(guard, true);
      signature = await awaitStatusWithGuards(Reflect.apply(signTransaction, appSession, [
        Buffer.from(canonicalSignable.payloadBytes),
      ]), guard);
    } catch (error) {
      throwIfStatusWaitAborted(guard, true);
      throw new NexusAppError(
        "wallet_signature_failed",
        "Connect wallet signature request failed",
        error,
      );
    }
    throwIfStatusWaitAborted(guard, true);
    return validateTransactionSignature(canonicalSignable, normalizeSignature(signature, canonicalSignable.signatureAlgorithm));
  }

  async finalizeAndSubmit(signable, signature, rawOptions = {}) {
    const { options, shouldWait, statusOptions } = normalizeFinalizeOptions(rawOptions);
    signable = snapshotDataFields(
      signable,
      SIGNABLE_FIELDS,
      "signable",
      "invalid_payload",
    );
    const signingPublicKey = normalizeConsistentByteSources(
      [
        {
          value: signable.signingPublicKey,
          context: "signable.signingPublicKey",
        },
        {
          value: options.signingPublicKey,
          context: "finalize options.signingPublicKey",
        },
        {
          value: this.config.signingPublicKey,
          context: "config.signingPublicKey",
        },
      ],
      "approval_account_mismatch",
      { maxBytes: MAX_ACCOUNT_PUBLIC_KEY_BYTES },
    );
    if (!signingPublicKey) {
      throw new NexusAppError(
        "missing_signing_public_key",
        "signing public key is required to finalize a wallet-signed transaction",
      );
    }
    requireAccountSigningKey(
      singleKeyAccount(signable.authority, this.config.chainDiscriminant),
      signingPublicKey,
      "the finalize signing public key",
    );
    const publicKey = signingPublicKey;
    const canonicalSignable = validateNexusTransferSignable(
      {
        ...signable,
        signingPublicKey: publicKey,
      },
      {
        networkId: this.config.networkId ?? null,
        networkPrefix: this.requireAccountChainDiscriminant(),
        signingPublicKey: publicKey,
      },
    );
    canonicalAccountAddress(
      canonicalSignable.authority,
      this.config.chainDiscriminant,
      "signable authority",
    );
    const normalizedSignature = normalizeSignature(signature, canonicalSignable.signatureAlgorithm);
    const expectedFinalized = finalizeNexusTransaction(
      canonicalSignable,
      normalizedSignature,
      publicKey,
    );
    let transactionCodec;
    let transactionFinalizer = null;
    try {
      transactionCodec = this.transactionCodec;
      if (transactionCodec !== null) {
        transactionFinalizer =
          transactionCodec.finalizeSignedTransaction ?? null;
      }
    } catch (error) {
      throw new NexusAppError(
        "invalid_transaction_codec",
        "transaction codec finalizer could not be resolved",
        error,
        { phase: "finalization" },
      );
    }
    if (transactionCodec !== null) {
      throwIfStatusWaitAborted(statusOptions, shouldWait);
      if (
        transactionFinalizer !== null &&
        typeof transactionFinalizer !== "function"
      ) {
        throw new NexusAppError(
          "invalid_transaction_codec",
          "transaction codec finalizer must be a function",
          undefined,
          { phase: "finalization" },
        );
      }
    }
    let finalizedResult;
    try {
      finalizedResult =
        transactionFinalizer === null
          ? expectedFinalized
          : Reflect.apply(transactionFinalizer, transactionCodec, [
              canonicalSignable,
              normalizedSignature,
              publicKey,
            ]);
    } catch (error) {
      throw new NexusAppError(
        "invalid_signed_transaction",
        "transaction finalization failed",
        error,
        { phase: "finalization" },
      );
    }
    throwIfStatusWaitAborted(statusOptions, shouldWait);
    let finalized;
    try {
      finalized = normalizeFinalizedTransaction(finalizedResult, canonicalSignable.networkPrefix);
    } catch (error) {
      let code = "invalid_signed_transaction";
      try {
        if (error instanceof NexusAppError) code = error.code;
      } catch {
        // Hostile thrown values remain opaque causes.
      }
      throw new NexusAppError(
        code,
        "transaction finalizer returned an invalid result",
        error,
        { phase: "finalization" },
      );
    }
    if (!finalized.signedTransaction.equals(expectedFinalized.signedTransaction)) {
      throw new NexusAppError(
        "signed_transaction_mismatch",
        "transaction finalizer bytes do not match the independently finalized canonical transfer",
        undefined,
        { phase: "finalization" },
      );
    }
    if (finalized.hashHex !== expectedFinalized.hashHex) {
      throw new NexusAppError(
        "transaction_hash_mismatch",
        "transaction finalizer hash does not match the independently finalized canonical transfer",
        undefined,
        { phase: "finalization" },
      );
    }
    throwIfStatusWaitAborted(statusOptions, shouldWait);
    const toriiClient = options.toriiClient ?? this.toriiClient;
    let submitTransaction;
    let waitForTransactionStatus = null;
    try {
      submitTransaction = toriiClient?.submitTransaction;
    } catch (error) {
      throw new NexusAppError(
        "torii_client_unavailable",
        "Torii client capabilities could not be resolved",
        error,
        { phase: "submission" },
      );
    }
    if (typeof submitTransaction !== "function") {
      throw new NexusAppError(
        "torii_client_unavailable",
        "Torii client is required to submit the signed transaction",
        undefined,
        { phase: "submission" },
      );
    }
    throwIfStatusWaitAborted(statusOptions, shouldWait);
    if (shouldWait) {
      try {
        waitForTransactionStatus = toriiClient?.waitForTransactionStatus;
      } catch (error) {
        throw new NexusAppError(
          "status_wait_unavailable",
          "Torii status-wait capability could not be resolved",
          error,
          { phase: "submission" },
        );
      }
    }
    if (shouldWait && typeof waitForTransactionStatus !== "function") {
      throw new NexusAppError(
        "status_wait_unavailable",
        "wait-enabled submission requires a Torii status waiter",
        undefined,
        { phase: "submission" },
      );
    }
    throwIfStatusWaitAborted(statusOptions, shouldWait);
    let acknowledgement;
    try {
      const signal = statusOptions?.signal ?? null;
      const args = [Buffer.from(finalized.signedTransaction)];
      if (signal) args.push({ signal: followAbortSignal(signal) });
      acknowledgement = await awaitStatusWithGuards(Reflect.apply(submitTransaction, toriiClient, args), {
        signal, timeoutMs: null, snapshot: snapshotSubmission, preferReady: true,
      });
    } catch (error) {
      throw new NexusAppError(
        "submission_outcome_unknown",
        "Torii transaction submission did not return a confirmed outcome",
        error,
        {
          phase: "submission",
          submissionState: "unknown",
          signedTransactionHashHex: finalized.hashHex,
        },
      );
    }
    const { original: submission, value: receipt } = acknowledgement;
    const submittedContext = {
      phase: "submission",
      submissionState: "submitted",
      signedTransactionHashHex: finalized.hashHex,
      submission,
    };
    let submittedHashHex;
    try {
      if (Object.hasOwn(acknowledgement, "error")) throw acknowledgement.error;
      submittedHashHex = submissionHashHex(receipt, finalized.hashHex);
    } catch (error) {
      throw new NexusAppError(
        "invalid_submission_response",
        "Torii returned an invalid transaction submission receipt",
        error,
        submittedContext,
      );
    }
    if (submittedHashHex && submittedHashHex !== finalized.hashHex) {
      throw new NexusAppError(
        "invalid_submission_response",
        `Torii returned transaction hash ${submittedHashHex} but local hash is ${finalized.hashHex}`,
        undefined,
        submittedContext,
      );
    }
    let status = null;
    if (shouldWait) {
      const waitContext = {
        phase: "status_wait",
        submissionState: "submitted",
        signedTransactionHashHex: finalized.hashHex,
        submission,
      };
      const startedAt = performance.now();
      const { timeoutMs } = statusOptions;
      const deadlineController = timeoutMs === null ? null : new AbortController();
      // The waiter can run synchronously. Snapshotting and validating its
      // result also count against the original budget.
      const checkWait = () => {
        throwIfStatusWaitAborted(statusOptions, true, waitContext);
        if (timeoutMs !== null && performance.now() - startedAt >= timeoutMs) {
          const timeout = BrowserTransactionStatusTimeoutError.elapsed(timeoutMs);
          deadlineController.abort(timeout);
          throw new NexusAppError(
            "status_wait_timeout",
            "transaction status wait timed out",
            timeout,
            waitContext,
          );
        }
      };
      checkWait();
      // Keep the guard's signal private. A delegated waiter can stop event
      // propagation, and a local deadline should also stop its pending read.
      const signals = [statusOptions.signal, deadlineController?.signal].filter(Boolean);
      const signal = signals.length ? followAbortSignals(signals) : null;
      const observer = createStatusObserver(
        statusOptions.onStatus,
        () => (signal === null || !abortSignalState(signal).aborted) &&
          (timeoutMs === null || performance.now() - startedAt < timeoutMs),
        (payload) => classifyPipelineStatus(payload, finalized.hashHex, "transaction status callback"),
      );
      const waiterOptions = Object.freeze({
        ...statusOptions,
        signal,
        onStatus: observer.notify,
      });
      let observation;
      try {
        const pendingStatus = Reflect.apply(waitForTransactionStatus, toriiClient, [
          finalized.hashHex,
          waiterOptions,
        ]);
        observation = await awaitStatusWithGuards(
          pendingStatus,
          { ...statusOptions, snapshot: structuredClone },
          startedAt,
          observer,
        );
      } catch (error) {
        throwIfStatusWaitAborted(statusOptions, true, waitContext);
        let code = "status_wait_failed";
        let message = "failed while waiting for Torii pipeline status";
        let observedStatus;
        try {
          const failure = pipelineWaitFailure(error, finalized.hashHex);
          if (failure?.status) {
            code = "transaction_rejected";
            message = "transaction reached a fixed failure status";
            observedStatus = failure.status;
          } else if (failure || error instanceof BrowserTransactionStatusTimeoutError) {
            deadlineController?.abort(error);
            code = "status_wait_timeout";
            message = "transaction status wait timed out";
            observedStatus = failure ? failure.payload : error.payload;
          }
        } catch {
          // Hostile rejection values remain opaque causes.
        }
        // Keep the original timeout payload when the poller supplied one.
        if (code !== "status_wait_timeout") checkWait();
        throw new NexusAppError(
          code,
          message,
          error,
          {
            ...waitContext,
            ...(observedStatus === undefined
              ? {}
              : { status: observedStatus }),
          },
        );
      } finally {
        observer.close();
      }
      checkWait();
      try {
        if (Object.hasOwn(observation, "error")) throw observation.error;
        status = requireAuthoritativeAppliedStatus(
          observation.value,
          finalized.hashHex,
          "Torii status waiter response",
        );
      } catch (error) {
        checkWait();
        throw new NexusAppError(
          "status_wait_non_applied",
          "Torii status waiter returned before exact Applied execution finality",
          error,
          { ...waitContext, status: observation.value ?? observation.original },
        );
      }
      checkWait();
    }
    return {
      signedTransaction: finalized.signedTransaction,
      signedTransactionHashHex: finalized.hashHex,
      submission: receipt,
      status,
    };
  }

  async transferWithWallet(session, input, rawOptions = {}) {
    const { options, shouldWait, statusOptions } = normalizeFinalizeOptions(rawOptions);
    const chainDiscriminant = this.requireAccountChainDiscriminant();
    input = snapshotDataFields(
      input,
      TRANSFER_DRAFT_FIELDS,
      "transfer input",
      "invalid_transfer_input",
    );
    const normalizedSession = session ? normalizeConnectSession(session) : {};
    const approvedAccount =
      normalizedSession.approvedAccountId ??
      normalizedSession.approvedAccount ??
      null;
    const inputAuthority = normalizeAliasFamily(
      input,
      ["authority", "accountId", "sourceAccountId"],
      "transfer input",
      "invalid_transfer_input",
    );
    const configuredAuthority = normalizeAliasFamily(
      this.config,
      ["authority", "accountId"],
      "config",
      "invalid_config",
    );
    for (const [context, accountId] of [
      ["Connect session approved account", approvedAccount],
      ["transfer authority", inputAuthority],
      ["configured authority", configuredAuthority],
    ]) {
      if (accountId !== null) {
        canonicalAccountAddress(accountId, chainDiscriminant, context);
      }
    }
    if (approvedAccount && inputAuthority && approvedAccount !== inputAuthority) {
      throw new NexusAppError(
        "approval_account_mismatch",
        "transfer authority does not match the approved wallet account",
      );
    }
    if (
      approvedAccount &&
      configuredAuthority &&
      approvedAccount !== configuredAuthority
    ) {
      throw new NexusAppError(
        "approval_account_mismatch",
        "configured authority does not match the approved wallet account",
      );
    }
    const authority = inputAuthority ?? approvedAccount ?? configuredAuthority;
    const signingPublicKey = normalizeConsistentByteSources(
      [
        {
          value: input.signingPublicKey,
          context: "transfer input.signingPublicKey",
        },
        {
          value: normalizedSession.signingPublicKey,
          context: "connect session.signingPublicKey",
        },
        {
          value: this.config.signingPublicKey,
          context: "config.signingPublicKey",
        },
      ],
      "approval_account_mismatch",
      { maxBytes: MAX_ACCOUNT_PUBLIC_KEY_BYTES },
    );
    const draft = this.buildTransferDraft({
      ...input,
      authority,
      signingPublicKey,
    });
    throwIfStatusWaitAborted(statusOptions, shouldWait);
    const signal = statusOptions?.signal ?? null;
    const signable = draft.signable;
    let signature;
    try {
      const sign = this.requestSignature;
      throwIfStatusWaitAborted(statusOptions, shouldWait);
      const pending = Reflect.apply(sign, this, [normalizedSession, signable, { signal: followAbortSignal(signal) }]);
      signature = await awaitStatusWithGuards(pending, { signal, timeoutMs: null });
    } catch (error) {
      throwIfStatusWaitAborted(statusOptions, shouldWait);
      throw error;
    }
    throwIfStatusWaitAborted(statusOptions, shouldWait);
    const finalize = this.finalizeAndSubmit;
    throwIfStatusWaitAborted(statusOptions, shouldWait);
    return Reflect.apply(finalize, this, [signable, signature, options]);
  }
}

export {
  ALGORITHM_ED25519 as NexusSignatureAlgorithmEd25519,
  irohaPrehashHex as nexusPayloadHashHex,
  validateBrowserTransferSignable,
};
