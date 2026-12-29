import { parseAssetBalanceScope } from "./normalizers.js";
import {
  connectSignatureLength, connectSignatureTag, verifyConnectSignature,
  MAX_ACCOUNT_PUBLIC_KEY_BYTES, MAX_ACCOUNT_SIGNATURE_BYTES, MAX_SIGNED_ENVELOPE_OVERHEAD,
} from "./connectApproval.js";
import { getCurveEntryById } from "./curveRegistry.js";
import { Buffer } from "buffer";
import {
  BASE58_ALPHABET_TEXT,
  HEX_ENCODING,
  JS_TYPE_BIGINT,
  JS_TYPE_NUMBER,
  JS_TYPE_OBJECT,
  JS_TYPE_STRING,
  UTF8_ENCODING,
} from "./commonLiterals.js";
import { blake3 } from "@noble/hashes/blake3.js";
import { AccountIdBytes } from "./accountIdCommitment.js";
import { requireToriiNativeIdentity } from "./nativeAccountInspection.js";
import {
  AccountIdLayoutError,
  accountIdBindsSingleKey,
  accountIdBytes,
  isSingleKeyAccountId,
  singleKeyAccountCurve,
} from "./accountId.js";
import {
  AuthorityWitnessError,
  checkAuthorityWitnessStructure,
  decodeAuthorityWitness,
  encodeAuthorityWitness,
  singleAuthorityWitness,
} from "./authorityWitness.js";
import { blake2b256 } from "./blake2b.js";
import { crc64Xz } from "./crc64Xz.js";
import { getNoritoWireLayout, withNoritoWireLayout } from "./noritoValueCodecs.js";
import { parseCanonicalContractAddress } from "./contractAddress.js";
import {
  decodeGameInstructionArchiveV1,
  encodeGameInstructionArchiveV1,
  validateSignedGameArchiveV1,
  encodeAccountIdNoritoValue,
  noritoDecodeInstructionBoxArchive,
  noritoEncodeInstructionBoxArchive,
} from "./norito.js";
import {
  KotodamaQuantity,
  NumericV1,
  NumericV1Error,
} from "./numericV1.js";
import { networkIdBytes } from "./networkId.js";
import { NFT_MARKET_INSTRUCTION_WIRE_IDS_V1 } from "./noritoNftMarketCodecs.js";
import { GAME_INSTRUCTION_WIRE_IDS_V1, EXECUTION_PROOF_MAX_ENVELOPE_BYTES_V1 } from "./noritoGameRegistry.js";

const TEXT_MUST_CONTAIN_2 = " must contain ";
const TEXT_CANONICAL = " canonical ";
const TEXT_CONTRACT_ADDRESS = "contractAddress";
const TEXT_DOES_NOT_MATCH = "does not match ";
const TEXT_CREATION_TIME_MS_MUST_BE_A_U64 = "creationTimeMs must be a u64";
const TEXT_INSTRUCTION = "instruction";
const TEXT_EXECUTABLE = "executable";
const TEXT_SIGNABLE_AUTHORITY = "signable.authority";
const TEXT_MUST_BE_EXACTLY_32_BYTES = "must be exactly 32 bytes";
const TEXT_PROGRAM_REVISION = "programRevision";


const TEXT_VERIFYING_KEY_TRANSACTION = "verifying-key transaction ";
const TEXT_TRANSACTION_PAYLOAD = "transaction payload.";
const TEXT_IROHA_INSTRUCTION_V1_SMART_CONTRACT_CODE = "iroha.instruction.v1::smart_contract_code::";
const TEXT_INSTRUCTIONS = ".instructions[";
const TEXT_FEE_PAYMENT_CHARGE_LIMITS = "feePayment.chargeLimits[";
const TEXT_LARGER_PAYLOADS_REQUIRE_ONE_NATIVE_EXECUTION_PROOF_INSTRUCTION = ("larger payloads require one native execution-proof " + TEXT_INSTRUCTION);
const TEXT_MUST_BE_A_PLAIN_OBJECT = " must be a plain object";
const TEXT_TRANSACTION_PAYLOAD_2 = "transaction payload ";
const TEXT_MUST_CONTAIN = TEXT_MUST_CONTAIN_2;
const TEXT_EXECUTION_TRANSACTION = "execution transaction ";
const TEXT_SIGNABLE_SIGNING_PUBLIC_KEY = "signable.signingPublicKey ";
const TEXT_ENTRIES = "entries[";
const TEXT_UTF_8_BYTES = " UTF-8 bytes";
const TEXT_METADATA_EXCEEDS = "metadata exceeds ";
const TEXT_EXCEEDS = " exceeds ";
const TEXT_MUST_BE_A_CANONICAL_UNSIGNED_INTEGER = (" must be a" + TEXT_CANONICAL + "unsigned integer");
const TEXT_REFERENCES_DETACHED_OR_INVALID_BYTES = " references detached or invalid bytes";


// Reuse exact wire names and diagnostic fields throughout this module.
const FIELD_NETWORK_ID = "networkId";
const FIELD_AUTHORITY = "authority";
const FIELD_METADATA = "metadata";
const FIELD_CREATION_TIME_MS = "creationTimeMs";
const FIELD_FEE_PAYMENT = "feePayment";
const FIELD_NETWORK_PREFIX = "networkPrefix";
const FIELD_INSTRUCTIONS = "instructions";
const FIELD_INSTRUCTION = TEXT_INSTRUCTION;
const FIELD_SIGNING_PUBLIC_KEY = "signingPublicKey";
const FIELD_SIGNATURE = "signature";
const WIRE_ID_IROHA_TRANSFER = "iroha.transfer";
const CONTEXT_TRANSACTION_PAYLOAD_EXECUTABLE = (TEXT_TRANSACTION_PAYLOAD + TEXT_EXECUTABLE);
const CONTEXT_TRANSACTION_PAYLOAD = "transaction payload";

const COMPACT_LEN_FLAG = 0x02;
const MALFORMED_PAYLOAD = "malformed_payload";
const AUTHORITY_MISMATCH = "authority_mismatch";
const INVALID_FEE_PAYMENT = "invalid_fee_payment";
const INVALID_METADATA = "invalid_metadata";
const UNSUPPORTED_INSTRUCTION = ("unsupported_" + TEXT_INSTRUCTION);
const UNSUPPORTED_EXECUTABLE = ("unsupported_" + TEXT_EXECUTABLE);
const UNSUPPORTED_ALGORITHM = "unsupported_algorithm";
const INVALID_PUBLIC_KEY = "invalid_public_key";
const PAYLOAD_HASH_MISMATCH = "payload_hash_mismatch";
const UNSUPPORTED_PAYLOAD = "unsupported_payload";
const INVALID_SIGNATURE = "invalid_signature";
const MALFORMED_SIGNED_TRANSACTION = "malformed_signed_transaction";
const MALFORMED_INSTRUCTION = ("malformed_" + TEXT_INSTRUCTION);
const INVALID_QUANTITY = "invalid_quantity";
const UNSUPPORTED_AUTHORITY = "unsupported_authority";
const BOUNDS_EXCEEDED = "bounds_exceeded";
const INVALID_INPUT = "invalid_input";
const INVALID_ASSET = "invalid_asset";
const INVALID_BYTES = "invalid_bytes";
const INVALID_INTEGER = "invalid_integer";
const INVALID_ACCOUNT = "invalid_account";
const SIGNABLE_PAYLOAD_HASH_MISMATCH_MESSAGE = ("signable.payloadHashHex " + TEXT_DOES_NOT_MATCH + "payloadBytes");
const SIGNABLE_ALGORITHM_MESSAGE = "signable.signatureAlgorithm must match its authority";
const SIGNABLE_NETWORK_ID_CONTEXT = "signable.networkId";
const SIGNABLE_PUBLIC_KEY_CONTEXT = "signable.signingPublicKey";
const PROOF_ATTACHMENT_UNSUPPORTED_MESSAGE = (TEXT_TRANSACTION_PAYLOAD_2 + "proof attachments are not supported by the browser codec");
const APPROVED_SIGNER_MISMATCH_MESSAGE = (TEXT_SIGNABLE_SIGNING_PUBLIC_KEY + TEXT_DOES_NOT_MATCH + "the expected approved signing key");
const SIGNABLE_PAYLOAD_HASH_CONTEXT = "signable.payloadHashHex";
const SIGNABLE_PAYLOAD_BYTES_CONTEXT = "signable.payloadBytes";
const APPROVED_AUTHORITY_MISMATCH_MESSAGE = ("signable.authority " + TEXT_DOES_NOT_MATCH + "the expected approved authority");
const SIGNATURE_VERIFY_MESSAGE = "signature does not verify over the Iroha payload hash";
const SIGNABLE_CONTROLLER_MISMATCH_MESSAGE = (TEXT_SIGNABLE_SIGNING_PUBLIC_KEY + "does not control " + TEXT_SIGNABLE_AUTHORITY);
const PUBLIC_KEY_ARGUMENT_MISMATCH_MESSAGE = (TEXT_SIGNABLE_SIGNING_PUBLIC_KEY + TEXT_DOES_NOT_MATCH + "signingPublicKey");
const ARGUMENT_CONTROLLER_MISMATCH_MESSAGE = ("signingPublicKey does not control " + TEXT_SIGNABLE_AUTHORITY);
const SIGNABLE_AUTHORITY_PAYLOAD_MISMATCH_MESSAGE = ("signable.authority " + TEXT_DOES_NOT_MATCH + "payloadBytes");
const UINT32_MAX = 0xffff_ffffn;
const UINT64_MAX = 0xffff_ffff_ffff_ffffn;
const MAX_METADATA_JSON_BYTES = 64 * 1024;
const MAX_METADATA_ENTRIES = 64;
const MAX_METADATA_DEPTH = 32;
const MAX_METADATA_NODES = 4096;
const MAX_METADATA_KEY_BYTES = 255;
const MAX_PAYLOAD_BYTES = 1024 * 1024;
const MAX_EXECUTION_PAYLOAD_BYTES = EXECUTION_PROOF_MAX_ENVELOPE_BYTES_V1;
const MAX_EXECUTION_SIGNED_TRANSACTION_BYTES = MAX_EXECUTION_PAYLOAD_BYTES + MAX_SIGNED_ENVELOPE_OVERHEAD;
const LARGE_EXECUTION_WIRE_IDS = new Set([
  "iroha.instruction.v1::game::SettleGameSessionV1",
  "iroha.instruction.v1::game::SettleStockSessionV1",
  "iroha.instruction.v1::game::VerifyExecutionProofV1",
]);
const MAX_VERIFYING_KEY_DRAFT_PAYLOAD_BYTES = 16 * 1024 * 1024;
const MAX_VERIFYING_KEY_DRAFT_INSTRUCTION_FIELDS = 256;
const MAX_SIGNED_TRANSACTION_BYTES = MAX_PAYLOAD_BYTES + MAX_SIGNED_ENVELOPE_OVERHEAD;
const MAX_NUMERIC_SCALE = 28;
// Rust BigInt permits at most 64 signed two's-complement bytes. Transfers are
// positive, so the interoperable upper bound is 2^511 - 1, not 2^512 - 1.
const MAX_NUMERIC_BITS = 511;
const MAX_NUMERIC_MANTISSA_BYTES = 64;
const MAX_NUMERIC_DECIMAL_DIGITS = 154;
const MAX_QUANTITY_LITERAL_CODE_UNITS = MAX_NUMERIC_DECIMAL_DIGITS + 1;
const ASSET_DEFINITION_ADDRESS_VERSION = 1;
const BASE58_ALPHABET =
  BASE58_ALPHABET_TEXT;
const BASE58_LOOKUP = new Map(
  Array.from(BASE58_ALPHABET, (character, index) => [character, BigInt(index)]),
);
const TRANSFER_SCHEMA_HASH = Buffer.from(
  "a4174c78d6341f8f98fc2adae8ed67b9",
  HEX_ENCODING,
);
const MAX_BROWSER_INSTRUCTIONS = 64;
const MAX_CONTRACT_ARGUMENT_RECORD_BYTES = 1024 * 1024;
const MAX_CONTRACT_ENTRYPOINT_BYTES = 1024;
const DEFAULT_TRANSACTION_TTL_MS = 100_000;
const MAX_BROWSER_PAYOUT_AGE_MS = 120_000;
const GAME_PAYOUT_WIRE_ID = "iroha.instruction.v1::game::ClaimGamePayoutV1";
const SUPPORTED_BROWSER_INSTRUCTION_WIRE_IDS = new Set([
  ...GAME_INSTRUCTION_WIRE_IDS_V1,
  ...NFT_MARKET_INSTRUCTION_WIRE_IDS_V1,
  (TEXT_IROHA_INSTRUCTION_V1_SMART_CONTRACT_CODE + "UploadSmartContractCodeChunk"),
  (TEXT_IROHA_INSTRUCTION_V1_SMART_CONTRACT_CODE + "FinalizeSmartContractCodeUpload"),
  (TEXT_IROHA_INSTRUCTION_V1_SMART_CONTRACT_CODE + "CancelSmartContractCodeUpload"),
  (TEXT_IROHA_INSTRUCTION_V1_SMART_CONTRACT_CODE + "RegisterSmartContractCode"),
  (TEXT_IROHA_INSTRUCTION_V1_SMART_CONTRACT_CODE + "CommitContractDeployment"),
]);
const TRANSFER_INPUT_FIELDS = new Set([
  FIELD_NETWORK_ID,
  FIELD_AUTHORITY,
  "sourceAssetHoldingId",
  "sourceAssetId",
  "quantity",
  "destinationAccountId",
  FIELD_METADATA,
  FIELD_CREATION_TIME_MS,
  "ttlMs",
  "nonce",
  FIELD_FEE_PAYMENT,
  FIELD_NETWORK_PREFIX,
]);
const INSTRUCTION_INPUT_FIELDS = new Set([
  "nativeIdentity", "baseUrl", "payoutIdentity", "sponsorIdentity",
  FIELD_NETWORK_ID,
  FIELD_AUTHORITY,
  FIELD_INSTRUCTIONS,
  FIELD_METADATA,
  FIELD_CREATION_TIME_MS,
  "ttlMs",
  "nonce",
  FIELD_FEE_PAYMENT,
  FIELD_NETWORK_PREFIX,
]);
const EXECUTABLE_BATCH_INPUT_FIELDS = new Set([
  FIELD_NETWORK_ID,
  FIELD_AUTHORITY,
  "entries",
  FIELD_METADATA,
  FIELD_CREATION_TIME_MS,
  "ttlMs",
  "nonce",
  FIELD_FEE_PAYMENT,
  FIELD_NETWORK_PREFIX,
]);
const BATCH_INSTRUCTION_ENTRY_FIELDS = new Set(["kind", FIELD_INSTRUCTION]);
const BATCH_CONTRACT_CALL_ENTRY_FIELDS = new Set([
  "kind",
  TEXT_CONTRACT_ADDRESS,
  "expectedCodeHash",
  "entrypoint",
  "arguments",
]);
const FEE_PAYMENT_FIELDS = new Set([
  "payer",
  "programId",
  TEXT_PROGRAM_REVISION,
  "chargeLimits",
  "gasLimit",
]);
const STOCK_FEE_SPONSOR_FIELDS = new Set(["programId", TEXT_PROGRAM_REVISION]);
const FEE_CHARGE_LIMIT_FIELDS = new Set([
  "kind",
  "assetDefinitionId",
  "maxAmount",
]);
const FEE_CHARGE_KIND_TAG = Object.freeze({
  nexus: 0,
  pipelineGas: 1,
});
const LEGACY_FEE_METADATA_KEYS = Object.freeze([
  "fee_sponsor",
  "gas_limit",
  "gas_asset_id",
]);
const SIGNABLE_FIELDS = new Set([
  "nativeIdentity", "baseUrl", "payoutIdentity", "sponsorIdentity",
  FIELD_NETWORK_ID,
  FIELD_NETWORK_PREFIX,
  "payloadBytes",
  "payloadHashHex",
  FIELD_AUTHORITY,
  FIELD_SIGNING_PUBLIC_KEY,
  "signatureAlgorithm",
]);
const SIGNABLE_CONSTRAINT_FIELDS = new Set([
  FIELD_NETWORK_ID,
  FIELD_NETWORK_PREFIX,
  FIELD_AUTHORITY,
  FIELD_SIGNING_PUBLIC_KEY,
]);
const SIGNATURE_FIELDS = new Set([
  "algorithm",
  "alg",
  FIELD_SIGNATURE,
  "bytes",
  "payload",
]);

class BrowserTransactionCodecError extends TypeError {
  constructor(code, message) {
    super(message);
    this.name = "BrowserTransactionCodecError";
    this.code = code;
  }
}

class Reader {
  constructor(bytes, context, compactLengths = true) {
    this.bytes = bytes;
    this.context = context;
    this.compactLengths = compactLengths;
    this.layout = getNoritoWireLayout();
    this.offset = 0;
  }

  readU8(field) {
    return this.readBytes(1, field)[0];
  }

  readU32(field) {
    return this.readBytes(4, field).readUInt32LE(0);
  }

  readU64(field) {
    return this.readBytes(8, field).readBigUInt64LE(0);
  }

  readCount(field) {
    return this.layout === "dense" ? BigInt(this.readLength(field)) : this.readU64(field);
  }

  readEnumTag(field) {
    const value = this.layout === "dense" ? this.readLength(field) : this.readU32(field);
    if (value > 0xffff_ffff) fail(MALFORMED_PAYLOAD, `${this.context}.${field} exceeds u32`);
    return value;
  }

  readLength(field) {
    if (!this.compactLengths) {
      const value = this.readU64(field);
      if (value > BigInt(Number.MAX_SAFE_INTEGER)) {
        fail(MALFORMED_PAYLOAD, `${this.context}.${field} is too large`);
      }
      return Number(value);
    }
    const start = this.offset;
    let value = 0n;
    let shift = 0n;
    for (let index = 0; index < 10; index += 1) {
      const byte = this.readU8(field);
      value |= BigInt(byte & 0x7f) << shift;
      if ((byte & 0x80) === 0) {
        if (value > BigInt(Number.MAX_SAFE_INTEGER)) {
          fail(MALFORMED_PAYLOAD, `${this.context}.${field} is too large`);
        }
        const canonical = encodeCompactLength(value);
        const consumed = this.bytes.subarray(start, this.offset);
        if (!consumed.equals(canonical)) {
          fail(
            MALFORMED_PAYLOAD,
            `${this.context}.${field} uses a non-canonical length prefix`,
          );
        }
        return Number(value);
      }
      shift += 7n;
    }
    fail(MALFORMED_PAYLOAD, `${this.context}.${field} length prefix is invalid`);
  }

  readField(field) {
    return this.readBytes(this.readLength(`${field}.length`), `${field}.value`);
  }

  readBytes(length, field) {
    if (!Number.isSafeInteger(length) || length < 0) {
      fail(MALFORMED_PAYLOAD, `${this.context}.${field} has an invalid length`);
    }
    const end = this.offset + length;
    if (end > this.bytes.length) {
      fail(MALFORMED_PAYLOAD, `${this.context}.${field} is truncated`);
    }
    const value = this.bytes.subarray(this.offset, end);
    this.offset = end;
    return value;
  }

  assertEof() {
    if (this.offset !== this.bytes.length) {
      fail(
        MALFORMED_PAYLOAD,
        `${this.context} contains ${this.bytes.length - this.offset} trailing bytes`,
      );
    }
  }
}

function fail(code, message) {
  throw new BrowserTransactionCodecError(code, message);
}

function exactNetworkId(value, context = FIELD_NETWORK_ID) {
  try {
    return Buffer.from(networkIdBytes(value, context));
  } catch (error) {
    fail(
      INVALID_INPUT,
      error instanceof Error ? error.message : `${context} must be a NetworkId`,
    );
  }
}

function requireExpectedNetworkId(actual, expected, context) {
  if (!actual.equals(expected)) {
    fail(
      "network_id_mismatch",
      `${context} ${TEXT_DOES_NOT_MATCH}the application-pinned NetworkId`,
    );
  }
}

function isPlainDataObject(value) {
  if (value === null || typeof value !== JS_TYPE_OBJECT || Array.isArray(value)) {
    return false;
  }
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

function assertPlainDataObject(value, context) {
  if (value === null || typeof value !== JS_TYPE_OBJECT || Array.isArray(value)) {
    fail(INVALID_INPUT, `${context}${TEXT_MUST_BE_A_PLAIN_OBJECT}`);
  }
  const prototype = Object.getPrototypeOf(value);
  if (prototype !== Object.prototype && prototype !== null) {
    fail(INVALID_INPUT, `${context}${TEXT_MUST_BE_A_PLAIN_OBJECT}`);
  }
  for (const key of Reflect.ownKeys(value)) {
    const descriptor = Object.getOwnPropertyDescriptor(value, key);
    if (
      typeof key !== JS_TYPE_STRING ||
      !descriptor ||
      !descriptor.enumerable ||
      !Object.prototype.hasOwnProperty.call(descriptor, "value")
    ) {
      fail(INVALID_INPUT, `${context}${TEXT_MUST_CONTAIN}only enumerable data fields`);
    }
  }
  return value;
}

function snapshotAllowedFields(value, allowed, context) {
  if (value === null || typeof value !== JS_TYPE_OBJECT || Array.isArray(value)) {
    fail(INVALID_INPUT, `${context}${TEXT_MUST_BE_A_PLAIN_OBJECT}`);
  }
  const prototype = Object.getPrototypeOf(value);
  if (prototype !== Object.prototype && prototype !== null) {
    fail(INVALID_INPUT, `${context}${TEXT_MUST_BE_A_PLAIN_OBJECT}`);
  }
  const snapshot = Object.create(null);
  for (const key of Reflect.ownKeys(value)) {
    const descriptor = Object.getOwnPropertyDescriptor(value, key);
    if (
      typeof key !== JS_TYPE_STRING ||
      !descriptor ||
      !descriptor.enumerable ||
      !Object.prototype.hasOwnProperty.call(descriptor, "value")
    ) {
      fail(INVALID_INPUT, `${context}${TEXT_MUST_CONTAIN}only enumerable data fields`);
    }
    if (!allowed.has(key)) {
      fail(INVALID_INPUT, `${context}.${key} is not supported`);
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

function isWellFormedUnicode(value) {
  for (let index = 0; index < value.length; index += 1) {
    const codeUnit = value.charCodeAt(index);
    if (codeUnit >= 0xd800 && codeUnit <= 0xdbff) {
      if (index + 1 >= value.length) return false;
      const next = value.charCodeAt(index + 1);
      if (!(next >= 0xdc00 && next <= 0xdfff)) return false;
      index += 1;
    } else if (codeUnit >= 0xdc00 && codeUnit <= 0xdfff) {
      return false;
    }
  }
  return true;
}

function exactString(value, context, { maxBytes, allowControls = false } = {}) {
  if (typeof value !== JS_TYPE_STRING || value.length === 0) {
    fail(INVALID_INPUT, `${context} must be a non-empty exact string`);
  }
  if (maxBytes !== undefined && value.length > maxBytes) {
    fail(BOUNDS_EXCEEDED, `${context}${TEXT_EXCEEDS}${maxBytes}${TEXT_UTF_8_BYTES}`);
  }
  if (!isWellFormedUnicode(value)) {
    fail(INVALID_INPUT, `${context}${TEXT_MUST_CONTAIN}only Unicode scalar values`);
  }
  if (value.trim() !== value) {
    fail(INVALID_INPUT, `${context} must be a non-empty exact string`);
  }
  const length = Buffer.byteLength(value, UTF8_ENCODING);
  if (maxBytes !== undefined && length > maxBytes) {
    fail(BOUNDS_EXCEEDED, `${context}${TEXT_EXCEEDS}${maxBytes}${TEXT_UTF_8_BYTES}`);
  }
  if (!allowControls && /[\u0000-\u001f\u007f-\u009f]/u.test(value)) {
    fail(INVALID_INPUT, `${context} must not contain control characters`);
  }
  if (value.normalize("NFC") !== value) {
    fail(INVALID_INPUT, `${context} must use NFC normalization`);
  }
  return value;
}

function normalizeNetworkPrefix(value, context) {
  if (!Number.isInteger(value) || value < 0 || value > 65535) {
    fail(INVALID_INPUT, `${context} must be an integer in 0..65535`);
  }
  return value;
}

// Torii's native parser checks the I105 discriminant for its configured network.
// Use only the SDK's opaque receipt for this exact ID, NetworkId and HTTPS URL.
// The transaction must still carry the matching ID and prove key control.
function accountInfo(value, context, expectedDiscriminant, inspection) {
  const literal = exactString(value, context, { maxBytes: 32 * 1024 });
  if (inspection?.nativeIdentity !== undefined || inspection?.baseUrl !== undefined ||
      inspection?.payoutIdentity !== undefined || inspection?.sponsorIdentity !== undefined) {
    let admitted, id;
    try {
      admitted = requireToriiNativeIdentity(inspection.nativeIdentity, {
        accountId: literal, networkId: inspection.networkId, baseUrl: inspection.baseUrl,
      });
      id = Buffer.from(accountIdBytes(Buffer.from(admitted.canonicalHex.slice(2), "hex")));
    } catch (error) {
      fail(INVALID_ACCOUNT, `${context} native inspection failed: ${error.message}`);
    }
    if (admitted.kind !== "single_key" || !isSingleKeyAccountId(id)) {
      fail(UNSUPPORTED_AUTHORITY, `${context} must be a single-key account`);
    }
    const single = singleKeyAccountOfId(id, context);
    if (admitted.curveId !== single.curve || admitted.algorithm !== single.algorithm) {
      fail(INVALID_ACCOUNT, `${context} native inspection has inconsistent account fields`);
    }
    const receipt = {
      nativeIdentity: inspection.nativeIdentity, networkId: inspection.networkId, baseUrl: admitted.baseUrl,
    };
    const info = { ...single, literal, discriminant: expectedDiscriminant, inspectedAtMs: admitted.inspectedAtMs, inspection: receipt };
    if (inspection.sponsorIdentity !== undefined) receipt.sponsorIdentity = inspection.sponsorIdentity;
    if (inspection.payoutIdentity !== undefined) {
      if (inspection.payoutIdentity === inspection.nativeIdentity) {
        fail(INVALID_ACCOUNT, "game payout requires an independent destination inspection");
      }
      const destination = Object.getOwnPropertyDescriptor(inspection.payoutIdentity ?? {}, "accountId")?.value;
      const payout = accountInfo(destination, "game payout destination", expectedDiscriminant, {
        ...receipt, nativeIdentity: inspection.payoutIdentity, sponsorIdentity: undefined,
      });
      if (single.algorithm !== "ml-dsa" || payout.algorithm !== "ml-dsa") {
        fail(UNSUPPORTED_ALGORITHM, "browser Stock payout requires ML-DSA-65 accounts");
      }
      const age = Date.now() - payout.inspectedAtMs;
      if (!Number.isSafeInteger(age) || age < 0 || age >= MAX_BROWSER_PAYOUT_AGE_MS) {
        fail(INVALID_ACCOUNT, "stale game payout destination inspection");
      }
      info.payout = payout;
      receipt.payoutIdentity = inspection.payoutIdentity;
    }
    return info;
  }
  let parsed;
  try {
    parsed = expectedDiscriminant == null
      ? AccountIdBytes.fromI105(literal)
      : {
        discriminant: expectedDiscriminant,
        id: AccountIdBytes.fromI105ForDiscriminant(literal, expectedDiscriminant),
      };
  } catch (error) {
    fail(INVALID_ACCOUNT, `${context} is not a${TEXT_CANONICAL}I105 account: ${error.message}`);
  }
  const { discriminant } = parsed;
  if (!Number.isInteger(discriminant)) {
    fail(INVALID_ACCOUNT, `${context} does not advertise a chain discriminant`);
  }
  let canonical;
  try {
    canonical = parsed.id.toI105(discriminant);
  } catch (error) {
    fail(INVALID_ACCOUNT, `${context} could not be rendered canonically: ${error.message}`);
  }
  if (canonical !== literal) {
    fail(INVALID_ACCOUNT, `${context} must use its exact${TEXT_CANONICAL}I105 form`);
  }
  // The ID carries the curve, not the key (specs/account_id_commitment.md
  // section 2): a signing key binds it by recomputation.
  const id = Buffer.from(parsed.id.bytes);
  const curve = isSingleKeyAccountId(id) ? singleKeyAccountCurve(id) : undefined;
  const algorithm = curve === undefined ? undefined : getCurveEntryById(curve)?.algorithm;
  if (!algorithm) {
    fail(UNSUPPORTED_AUTHORITY, `${context} must be a registered single-key I105 account`);
  }
  return {
    algorithm,
    curve,
    canonical: id,
    literal,
    discriminant,
  };
}

// The single-key account facts of canonical ID bytes read from a payload.
function singleKeyAccountOfId(id, context) {
  const curve = singleKeyAccountCurve(id);
  const algorithm = getCurveEntryById(curve)?.algorithm;
  if (!algorithm) {
    fail(UNSUPPORTED_ALGORITHM, `${context} has an unknown account curve`);
  }
  return { algorithm, curve, canonical: Buffer.from(id) };
}

// Whether `publicKey` of the authority's algorithm controls it: Rust
// `AccountId::new(key) == authority` (specs/account_id_commitment.md section 6.2).
function keyBindsAccount(authority, publicKey) {
  return accountIdBindsSingleKey(authority.canonical, authority.curve, publicKey);
}

function normalizeUnsigned(value, maximum, context) {
  let result;
  if (typeof value === JS_TYPE_BIGINT) {
    result = value;
  } else if (typeof value === JS_TYPE_NUMBER) {
    if (!Number.isSafeInteger(value)) {
      fail(INVALID_INTEGER, `${context} must be a safe integer, bigint, or decimal string`);
    }
    result = BigInt(value);
  } else if (typeof value === JS_TYPE_STRING) {
    const maximumDigits = maximum.toString(10).length;
    if (value.length > maximumDigits) {
      fail(BOUNDS_EXCEEDED, `${context} is outside its${TEXT_CANONICAL}range`);
    }
    if (!/^(?:0|[1-9]\d*)$/u.test(value)) {
      fail(INVALID_INTEGER, `${context}${TEXT_MUST_BE_A_CANONICAL_UNSIGNED_INTEGER}`);
    }
    result = BigInt(value);
  } else {
    fail(INVALID_INTEGER, `${context}${TEXT_MUST_BE_A_CANONICAL_UNSIGNED_INTEGER}`);
  }
  if (result < 0n || result > maximum) {
    fail(BOUNDS_EXCEEDED, `${context} is outside its${TEXT_CANONICAL}range`);
  }
  return result;
}

function normalizeOptionalUnsigned(value, maximum, context, { nonZero = false } = {}) {
  if (value === undefined || value === null) {
    return null;
  }
  const result = normalizeUnsigned(value, maximum, context);
  if (nonZero && result === 0n) {
    fail(INVALID_INTEGER, `${context} must be non-zero when provided`);
  }
  return result;
}

function normalizeQuantity(value) {
  let quantity;
  try {
    if (value instanceof KotodamaQuantity) {
      quantity = new KotodamaQuantity(value.mantissa, value.scale);
    } else if (typeof value === JS_TYPE_STRING) {
      if (value.length > MAX_QUANTITY_LITERAL_CODE_UNITS) {
        fail(BOUNDS_EXCEEDED, ("quantity exceeds the" + TEXT_CANONICAL + "511-bit positive bound"));
      }
      quantity = NumericV1.decodeQuantityJson(value);
    } else if (typeof value === JS_TYPE_BIGINT) {
      quantity = new KotodamaQuantity(value, 0);
    } else {
      fail(
        INVALID_QUANTITY,
        ("quantity must be a KotodamaQuantity," + TEXT_CANONICAL + "quantity string, or bigint; JavaScript numbers are rejected"),
      );
    }
  } catch (error) {
    if (!(error instanceof NumericV1Error)) throw error;
    if (error.code === "mantissa_overflow" || error.code === "invalid_scale") {
      fail(BOUNDS_EXCEEDED, `quantity is outside the bounded Kotodama V1 domain (${error.code})`);
    }
    fail(INVALID_QUANTITY, `quantity must be${TEXT_CANONICAL}and non-negative (${error.code})`);
  }
  const literal = quantity.toString();
  const mantissa = quantity.mantissa;
  if (mantissa === 0n) {
    fail(INVALID_QUANTITY, "quantity must be greater than zero");
  }
  return { literal, mantissa, scale: quantity.scale };
}

function normalizeFeeProgramName(value, context) {
  const name = exactString(value, context, { maxBytes: MAX_METADATA_KEY_BYTES });
  if (
    name.normalize("NFC") !== name ||
    isRustUnicodeWhitespace(name) ||
    /[@#$]/u.test(name)
  ) {
    fail(INVALID_FEE_PAYMENT, `${context} is not a${TEXT_CANONICAL}program Name`);
  }
  return name;
}

function normalizeFeeProgramId(value, authority, context) {
  const literal = exactString(value, context, { maxBytes: 33 * 1024 });
  const separator = literal.indexOf("/");
  if (separator <= 0 || separator === literal.length - 1) {
    fail(
      INVALID_FEE_PAYMENT,
      `${context} must use <canonical-sponsor-account>/<program-name>`,
    );
  }
  // A browser has no native address parser. It needs a Torii inspection of the
  // sponsor under the same network and URL as the inspected signer.
  const { networkId, baseUrl, sponsorIdentity } = authority.inspection ?? {};
  if (authority.inspection?.nativeIdentity !== undefined && sponsorIdentity === undefined) {
    fail(INVALID_ACCOUNT, `${context}.sponsor is not a Torii-inspected account`);
  }
  const sponsor = accountInfo(
    literal.slice(0, separator),
    `${context}.sponsor`,
    authority.discriminant,
    sponsorIdentity === undefined ? undefined : { networkId, baseUrl, nativeIdentity: sponsorIdentity },
  );
  const name = normalizeFeeProgramName(
    literal.slice(separator + 1),
    `${context}.name`,
  );
  if (`${sponsor.literal}/${name}` !== literal) {
    fail(INVALID_FEE_PAYMENT, `${context} must use its exact${TEXT_CANONICAL}form`);
  }
  return { literal, sponsor, name };
}

function normalizeFeeChargeLimits(value) {
  if (!Array.isArray(value)) {
    fail(INVALID_FEE_PAYMENT, "feePayment.chargeLimits must be an array");
  }
  if (value.length > Object.keys(FEE_CHARGE_KIND_TAG).length) {
    fail(INVALID_FEE_PAYMENT, "feePayment.chargeLimits contains too many entries");
  }
  let previousTag = -1;
  return value.map((entry, index) => {
    entry = snapshotAllowedFields(
      entry,
      FEE_CHARGE_LIMIT_FIELDS,
      `${TEXT_FEE_PAYMENT_CHARGE_LIMITS}${index}]`,
    );
    const kind = exactString(
      entry.kind,
      `${TEXT_FEE_PAYMENT_CHARGE_LIMITS}${index}].kind`,
      { maxBytes: 32 },
    );
    const tag = FEE_CHARGE_KIND_TAG[kind];
    if (tag === undefined) {
      fail(
        INVALID_FEE_PAYMENT,
        `${TEXT_FEE_PAYMENT_CHARGE_LIMITS}${index}].kind must be nexus or pipelineGas`,
      );
    }
    if (tag <= previousTag) {
      fail(
        INVALID_FEE_PAYMENT,
        "feePayment.chargeLimits must be unique and ordered nexus before pipelineGas",
      );
    }
    previousTag = tag;
    const assetDefinitionId = exactString(
      entry.assetDefinitionId,
      `${TEXT_FEE_PAYMENT_CHARGE_LIMITS}${index}].assetDefinitionId`,
      { maxBytes: 128 },
    );
    assetDefinitionArchive(assetDefinitionId);
    const maxAmount = normalizeQuantity(entry.maxAmount);
    return { kind, tag, assetDefinitionId, maxAmount };
  });
}

function normalizeFeePayment(value, authority) {
  value = snapshotAllowedFields(value, FEE_PAYMENT_FIELDS, FIELD_FEE_PAYMENT);
  const payer = exactString(value.payer, "feePayment.payer", { maxBytes: 16 });
  if (payer !== FIELD_AUTHORITY && payer !== "sponsor") {
    fail(INVALID_FEE_PAYMENT, "feePayment.payer must be authority or sponsor");
  }
  const chargeLimits = normalizeFeeChargeLimits(value.chargeLimits);
  const gasLimit = normalizeOptionalUnsigned(
    value.gasLimit,
    UINT64_MAX,
    "feePayment.gasLimit",
    { nonZero: true },
  );
  if (payer === FIELD_AUTHORITY) {
    if (value.programId !== undefined || value.programRevision !== undefined) {
      fail(
        INVALID_FEE_PAYMENT,
        ("authority feePayment must not include programId or " + TEXT_PROGRAM_REVISION),
      );
    }
    return { payer, tag: 0, chargeLimits, gasLimit };
  }
  if (value.programId === undefined || value.programRevision === undefined) {
    fail(
      INVALID_FEE_PAYMENT,
      ("sponsor feePayment requires programId and " + TEXT_PROGRAM_REVISION),
    );
  }
  const programRevision = normalizeUnsigned(
    value.programRevision,
    UINT64_MAX,
    ("feePayment." + TEXT_PROGRAM_REVISION),
  );
  if (programRevision === 0n) {
    fail(INVALID_FEE_PAYMENT, "feePayment.programRevision must be non-zero");
  }
  return {
    payer,
    tag: 1,
    program: normalizeFeeProgramId(value.programId, authority, "feePayment.programId"),
    programRevision,
    chargeLimits,
    gasLimit,
  };
}

function rejectLegacyFeeMetadata(metadata) {
  for (const key of LEGACY_FEE_METADATA_KEYS) {
    if (Object.prototype.hasOwnProperty.call(metadata, key)) {
      fail(
        INVALID_FEE_PAYMENT,
        `metadata.${key} is retired; use the signature-bound feePayment field`,
      );
    }
  }
}

function normalizeMetadata(input) {
  let value = input;
  let suppliedJson = null;
  if (value === undefined || value === null) {
    return Object.create(null);
  }
  if (typeof value === JS_TYPE_STRING) {
    if (
      value.length > MAX_METADATA_JSON_BYTES ||
      Buffer.byteLength(value, UTF8_ENCODING) > MAX_METADATA_JSON_BYTES
    ) {
      fail(BOUNDS_EXCEEDED, "metadata JSON exceeds 65536 UTF-8 bytes");
    }
    suppliedJson = value;
    try {
      value = JSON.parse(value);
    } catch (error) {
      fail(INVALID_METADATA, `metadata is not valid JSON: ${error.message}`);
    }
  }
  assertPlainDataObject(value, FIELD_METADATA);
  const state = { nodes: 0, stack: new Set() };
  const normalized = normalizeMetadataValue(value, FIELD_METADATA, 0, state);
  if (Object.keys(normalized).length > MAX_METADATA_ENTRIES) {
    fail(BOUNDS_EXCEEDED, `${TEXT_METADATA_EXCEEDS}${MAX_METADATA_ENTRIES} top-level entries`);
  }
  const json = canonicalJsonStringify(normalized);
  if (suppliedJson !== null && suppliedJson !== json) {
    fail(
      INVALID_METADATA,
      ("metadata JSON strings must already use the exact" + TEXT_CANONICAL + "encoding"),
    );
  }
  if (Buffer.byteLength(json, UTF8_ENCODING) > MAX_METADATA_JSON_BYTES) {
    fail(BOUNDS_EXCEEDED, "canonical metadata JSON exceeds 65536 UTF-8 bytes");
  }
  return normalized;
}

function compareUtf8Strings(left, right) {
  return Buffer.compare(Buffer.from(left, UTF8_ENCODING), Buffer.from(right, UTF8_ENCODING));
}

function normalizeMetadataValue(value, context, depth, state) {
  state.nodes += 1;
  if (state.nodes > MAX_METADATA_NODES) {
    fail(BOUNDS_EXCEEDED, `${TEXT_METADATA_EXCEEDS}${MAX_METADATA_NODES} values`);
  }
  if (depth > MAX_METADATA_DEPTH) {
    fail(BOUNDS_EXCEEDED, `metadata nesting exceeds ${MAX_METADATA_DEPTH}`);
  }
  if (value === null || typeof value === "boolean") {
    return value;
  }
  if (typeof value === JS_TYPE_STRING) {
    if (
      value.length > MAX_METADATA_JSON_BYTES ||
      Buffer.byteLength(value, UTF8_ENCODING) > MAX_METADATA_JSON_BYTES
    ) {
      fail(
        BOUNDS_EXCEEDED,
        `${context} string exceeds ${MAX_METADATA_JSON_BYTES}${TEXT_UTF_8_BYTES}`,
      );
    }
    if (!isWellFormedUnicode(value)) {
      fail(INVALID_METADATA, `${context}${TEXT_MUST_CONTAIN}only Unicode scalar values`);
    }
    return value;
  }
  if (typeof value === JS_TYPE_NUMBER) {
    if (!Number.isSafeInteger(value)) {
      fail(
        INVALID_METADATA,
        `${context} numbers must be safe integers; encode decimals as strings`,
      );
    }
    return value;
  }
  if (typeof value !== JS_TYPE_OBJECT || value instanceof Date) {
    fail(INVALID_METADATA, `${context} contains unsupported ${typeof value}`);
  }
  if (state.stack.has(value)) {
    fail(INVALID_METADATA, `${context} contains a cycle`);
  }
  state.stack.add(value);
  try {
    if (Array.isArray(value)) {
      return normalizeMetadataArray(value, context, depth, state);
    }
    assertPlainDataObject(value, context);
    const keys = Object.keys(value);
    if (keys.length > MAX_METADATA_NODES - state.nodes) {
      fail(BOUNDS_EXCEEDED, `${TEXT_METADATA_EXCEEDS}${MAX_METADATA_NODES} values`);
    }
    for (let index = 0; index < keys.length; index += 1) {
      validateMetadataKey(keys[index], `${context} key ${index}`);
    }
    const output = Object.create(null);
    for (const key of keys.sort(compareUtf8Strings)) {
      const descriptor = Object.getOwnPropertyDescriptor(value, key);
      if (!descriptor || !Object.prototype.hasOwnProperty.call(descriptor, "value")) {
        fail(INVALID_METADATA, `${context} changed during normalization`);
      }
      output[key] = normalizeMetadataValue(
        descriptor.value,
        `${context}.${key}`,
        depth + 1,
        state,
      );
    }
    return output;
  } finally {
    state.stack.delete(value);
  }
}

function normalizeMetadataArray(value, context, depth, state) {
  if (Object.getPrototypeOf(value) !== Array.prototype) {
    fail(INVALID_METADATA, `${context} arrays must use Array.prototype`);
  }
  const lengthDescriptor = Object.getOwnPropertyDescriptor(value, "length");
  const length = lengthDescriptor?.value;
  if (
    !lengthDescriptor ||
    !Object.prototype.hasOwnProperty.call(lengthDescriptor, "value") ||
    !Number.isSafeInteger(length) ||
    length < 0
  ) {
    fail(INVALID_METADATA, `${context} has an invalid array length`);
  }
  if (length > MAX_METADATA_NODES - state.nodes) {
    fail(BOUNDS_EXCEEDED, `${TEXT_METADATA_EXCEEDS}${MAX_METADATA_NODES} values`);
  }
  const ownKeys = Reflect.ownKeys(value);
  if (ownKeys.length !== length + 1) {
    fail(
      INVALID_METADATA,
      `${context} arrays must be dense and contain no custom properties`,
    );
  }
  const output = new Array(length);
  for (let index = 0; index < length; index += 1) {
    const descriptor = Object.getOwnPropertyDescriptor(value, String(index));
    if (
      !descriptor ||
      !descriptor.enumerable ||
      !Object.prototype.hasOwnProperty.call(descriptor, "value")
    ) {
      fail(
        INVALID_METADATA,
        `${context} arrays${TEXT_MUST_CONTAIN_2}only dense data elements`,
      );
    }
    output[index] = normalizeMetadataValue(
      descriptor.value,
      `${context}[${index}]`,
      depth + 1,
      state,
    );
  }
  return output;
}

function isRustUnicodeWhitespace(value) {
  for (const character of value) {
    const codePoint = character.codePointAt(0);
    if (
      (codePoint >= 0x0009 && codePoint <= 0x000d) ||
      codePoint === 0x0020 ||
      codePoint === 0x0085 ||
      codePoint === 0x00a0 ||
      codePoint === 0x1680 ||
      (codePoint >= 0x2000 && codePoint <= 0x200a) ||
      codePoint === 0x2028 ||
      codePoint === 0x2029 ||
      codePoint === 0x202f ||
      codePoint === 0x205f ||
      codePoint === 0x3000
    ) {
      return true;
    }
  }
  return false;
}

function validateMetadataKey(key, context) {
  if (
    key.length === 0 ||
    key.length > MAX_METADATA_KEY_BYTES ||
    !isWellFormedUnicode(key) ||
    key.normalize("NFC") !== key ||
    isRustUnicodeWhitespace(key) ||
    /[@#$]/u.test(key) ||
    Buffer.byteLength(key, UTF8_ENCODING) > MAX_METADATA_KEY_BYTES
  ) {
    fail(INVALID_METADATA, `${context} is not a${TEXT_CANONICAL}metadata Name`);
  }
}

function canonicalJsonStringify(value) {
  if (Array.isArray(value)) {
    return `[${value.map(canonicalJsonStringify).join(",")}]`;
  }
  if (value && typeof value === JS_TYPE_OBJECT) {
    return `{${Object.keys(value)
      .sort(compareUtf8Strings)
      .map((key) => `${rustPlainJsonString(key)}:${canonicalJsonStringify(value[key])}`)
      .join(",")}}`;
  }
  if (typeof value === JS_TYPE_STRING) {
    return rustPlainJsonString(value);
  }
  if (value === null) return "null";
  if (typeof value === "boolean") return value ? "true" : "false";
  if (typeof value === JS_TYPE_NUMBER && Number.isSafeInteger(value)) {
    return Object.is(value, -0) ? "0" : String(value);
  }
  fail(INVALID_METADATA, "metadata contains a non-canonical JSON value");
}

function rustPlainJsonString(value) {
  let output = '"';
  for (const character of value) {
    const codePoint = character.codePointAt(0);
    switch (character) {
      case '"':
        output += '\\"';
        break;
      case "\\":
        output += "\\\\";
        break;
      case "\b":
      case "\f":
      case "\n":
      case "\r":
      case "\t":
        output += `\\${"bfnrt"["\b\f\n\r\t".indexOf(character)]}`;
        break;
      default:
        if (codePoint < 0x20) {
          output += `\\u00${codePoint.toString(16).padStart(2, "0")}`;
        } else {
          output += character;
        }
    }
  }
  return `${output}"`;
}

function encodeCompactLength(value) {
  let remaining = BigInt(value);
  if (remaining < 0n) {
    fail("internal_codec_error", "cannot encode a negative length");
  }
  const bytes = [];
  do {
    let byte = Number(remaining & 0x7fn);
    remaining >>= 7n;
    if (remaining !== 0n) {
      byte |= 0x80;
    }
    bytes.push(byte);
  } while (remaining !== 0n);
  return Buffer.from(bytes);
}

function u32(value) {
  const output = Buffer.allocUnsafe(4);
  output.writeUInt32LE(Number(value), 0);
  return output;
}

function u64(value) {
  const output = Buffer.allocUnsafe(8);
  output.writeBigUInt64LE(BigInt(value), 0);
  return output;
}

const LAYOUT_OPTION_FIELDS = new Set(["layout"]);
const SIGNED_LAYOUT_OPTION_FIELDS = new Set(["layout", "format"]);

function withBrowserWireOptions(options, signed, callback) {
  options = snapshotAllowedFields(options, signed ? SIGNED_LAYOUT_OPTION_FIELDS : LAYOUT_OPTION_FIELDS, "codec options");
  const layout = options.layout === undefined ? "current" : options.layout;
  if (layout !== "current" && layout !== "dense") {
    fail(INVALID_INPUT, "codec options.layout must be current or dense");
  }
  const format = signed ? (options.format === undefined ? "versioned" : options.format) : null;
  if (signed && format !== "versioned" && format !== "bare") {
    fail(INVALID_INPUT, "codec options.format must be versioned or bare");
  }
  if (signed && layout === "dense" && format !== "bare") {
    fail(INVALID_INPUT, "dense has no governed versioned transaction mapping; request format: bare for an offline archive");
  }
  return withNoritoWireLayout(layout, () => callback(format));
}

function enumTag(value) {
  return getNoritoWireLayout() === "dense" ? encodeCompactLength(value) : u32(value);
}

function sequenceCount(value) {
  return getNoritoWireLayout() === "dense" ? encodeCompactLength(value) : u64(value);
}

function field(payload) {
  return Buffer.concat([encodeCompactLength(payload.length), payload]);
}

function fieldU64(payload) {
  return Buffer.concat([u64(payload.length), payload]);
}

function stringValue(value) {
  return field(Buffer.from(value, UTF8_ENCODING));
}

function networkTransactionDomainArchive(value) {
  return Buffer.concat([enumTag(0), field(Buffer.from(value))]);
}

function struct(fields) {
  return Buffer.concat(fields.map(field));
}

function option(value) {
  return value === null ? Buffer.of(0) : Buffer.concat([Buffer.of(1), field(value)]);
}

function vector(values) {
  return Buffer.concat([sequenceCount(values.length), ...values.map(field)]);
}

function constVecBytes(bytes) {
  if (getNoritoWireLayout() === "dense") return Buffer.concat([sequenceCount(bytes.length), bytes]);
  return Buffer.concat([u64(bytes.length), ...Array.from(bytes, (byte) => field(Buffer.of(byte)))]);
}

// The Norito AccountId: the byte string of its 50 ID bytes, the active layout's
// count then the raw bytes (specs/account_id_commitment.md section 2.3).
function accountArchive(info) {
  return Buffer.concat([sequenceCount(info.canonical.length), info.canonical]);
}

function decodeBase58(value, context) {
  let numeric = 0n;
  for (const character of value) {
    const digit = BASE58_LOOKUP.get(character);
    if (digit === undefined) {
      fail(INVALID_ASSET, `${context} contains a non-Base58 character`);
    }
    numeric = numeric * 58n + digit;
  }
  const reversed = [];
  while (numeric > 0n) {
    reversed.push(Number(numeric & 0xffn));
    numeric >>= 8n;
  }
  let leadingZeroes = 0;
  while (value[leadingZeroes] === "1") {
    leadingZeroes += 1;
  }
  return Buffer.concat([
    Buffer.alloc(leadingZeroes),
    Buffer.from(reversed.reverse()),
  ]);
}

function assetDefinitionArchive(literal) {
  const bytes = decodeBase58(literal, "source asset definition");
  if (bytes.length !== 21 || bytes[0] !== ASSET_DEFINITION_ADDRESS_VERSION) {
    fail(INVALID_ASSET, ("source asset definition is not a" + TEXT_CANONICAL + "v1 address"));
  }
  const expectedChecksum = Buffer.from(blake3(bytes.subarray(0, 17))).subarray(0, 4);
  if (!bytes.subarray(17).equals(expectedChecksum)) {
    fail(INVALID_ASSET, "source asset definition checksum is invalid");
  }
  if (getNoritoWireLayout() === "dense") return bytes.subarray(1, 17);
  return Buffer.concat(Array.from(bytes.subarray(1, 17), (byte) => field(Buffer.of(byte))));
}

function assetScopeArchive(scope) {
  if (scope === null) {
    return enumTag(0);
  }
  const value = parseAssetBalanceScope(scope);
  if (value === null) {
    fail(INVALID_ASSET, ("asset scope must use" + TEXT_CANONICAL + "dataspace:<u64> syntax"));
  }
  return Buffer.concat([enumTag(1), field(field(u64(value)))]);
}

function assetArchive(definition, owner, scope) {
  return struct([
    accountArchive(owner),
    assetDefinitionArchive(definition),
    assetScopeArchive(scope),
  ]);
}

function bigintToTwosBytes(value) {
  if (value === 0n) {
    return Buffer.alloc(0);
  }
  const bytes = [];
  let remaining = value;
  while (remaining > 0n) {
    bytes.push(Number(remaining & 0xffn));
    remaining >>= 8n;
  }
  if ((bytes[bytes.length - 1] & 0x80) !== 0) {
    bytes.push(0);
  }
  return Buffer.from(bytes);
}

function numericArchive(quantity) {
  const mantissaBytes = bigintToTwosBytes(quantity.mantissa);
  return struct([
    Buffer.concat([u32(mantissaBytes.length), mantissaBytes]),
    u32(quantity.scale),
  ]);
}

function metadataArchive(metadata) {
  const entries = Object.keys(metadata)
    .sort(compareUtf8Strings)
    .map((key) =>
      struct([
        stringValue(key),
        struct([stringValue(canonicalJsonStringify(metadata[key]))]),
      ]),
    );
  return vector(entries);
}

function feeChargeLimitsArchive(chargeLimits) {
  return vector(
    chargeLimits.map((limit) =>
      struct([
        enumTag(limit.tag),
        assetDefinitionArchive(limit.assetDefinitionId),
        numericArchive(limit.maxAmount),
      ]),
    ),
  );
}

function feePaymentArchive(feePayment) {
  const chargeLimits = feeChargeLimitsArchive(feePayment.chargeLimits);
  const gasLimit = option(
    feePayment.gasLimit === null ? null : u64(feePayment.gasLimit),
  );
  if (feePayment.tag === 0) {
    return Buffer.concat([
      enumTag(0),
      field(struct([chargeLimits, gasLimit])),
    ]);
  }
  const programId = struct([
    accountArchive(feePayment.program.sponsor),
    stringValue(feePayment.program.name),
  ]);
  return Buffer.concat([
    enumTag(1),
    field(
      struct([
        programId,
        u64(feePayment.programRevision),
        chargeLimits,
        gasLimit,
      ]),
    ),
  ]);
}

function frameTransferPayload(payload) {
  return Buffer.concat([
    Buffer.from("NRT0", "ascii"),
    Buffer.of(0, 0),
    TRANSFER_SCHEMA_HASH,
    Buffer.of(0),
    u64(payload.length),
    u64(crc64Xz(payload)),
    Buffer.of(COMPACT_LEN_FLAG),
    payload,
  ]);
}

function transferInstructionArchive(source, quantity, destination) {
  const body = struct([
    assetArchive(source.definition, source.owner, source.scope),
    numericArchive(quantity),
    accountArchive(destination),
  ]);
  const innerPayload = Buffer.concat([enumTag(2), field(body)]);
  if (getNoritoWireLayout() === "dense") {
    return struct([stringValue(WIRE_ID_IROHA_TRANSFER), field(innerPayload)]);
  }
  const innerFrame = frameTransferPayload(innerPayload);
  return Buffer.concat([
    field(stringValue(WIRE_ID_IROHA_TRANSFER)),
    field(fieldU64(innerFrame)),
  ]);
}

function normalizeTransactionInputAuthority(input) {
  const networkId = exactNetworkId(input.networkId);
  const networkPrefix = normalizeNetworkPrefix(input.networkPrefix, FIELD_NETWORK_PREFIX);
  const authority = accountInfo(input.authority, FIELD_AUTHORITY, networkPrefix, input);
  return { networkId, authority };
}

function normalizeTransactionInputTail(
  input,
  authority,
  validateFeePayment,
) {
  const metadata = normalizeMetadata(input.metadata);
  rejectLegacyFeeMetadata(metadata);
  const feePayment = normalizeFeePayment(input.feePayment, authority);
  validateFeePayment?.(feePayment);
  return { feePayment, metadata, ...normalizeTransactionTiming(input) };
}

/** Resolve timing once for the wire encoder and Nexus draft builders. */
export function normalizeTransactionTiming(input) {
  const creationTimeMs = normalizeUnsigned(
    input.creationTimeMs ?? Date.now(),
    UINT64_MAX,
    FIELD_CREATION_TIME_MS,
  );
  const ttlMs = normalizeOptionalUnsigned(
    input.ttlMs ?? DEFAULT_TRANSACTION_TTL_MS,
    UINT64_MAX,
    "ttlMs",
    { nonZero: true },
  );
  const nonce = normalizeOptionalUnsigned(input.nonce, UINT32_MAX, "nonce", {
    nonZero: true,
  });
  return { creationTimeMs, ttlMs, nonce };
}

function encodeCanonicalInstructionBox(instruction, context, networkPrefix, authority) {
  try {
    if (authority?.inspection) {
      if (Object.hasOwn(instruction, "ClaimGamePayoutV1") && !authority.payout) {
        fail(INVALID_ACCOUNT, "game payout requires its independently inspected destination");
      }
      return encodeGameInstructionArchiveV1(instruction, authority.payout);
    }
    return Buffer.from(noritoEncodeInstructionBoxArchive(instruction, networkPrefix));
  } catch (error) {
    fail(
      UNSUPPORTED_INSTRUCTION,
      `${context} cannot be encoded canonically: ${error.message}`,
    );
  }
}

function normalizeTransferInput(input) {
  input = snapshotAllowedFields(input, TRANSFER_INPUT_FIELDS, "transfer input");
  const { networkId, authority } = normalizeTransactionInputAuthority(input);
  const destination = accountInfo(
    input.destinationAccountId,
    "destinationAccountId",
    authority.discriminant,
  );
  if (
    input.sourceAssetHoldingId !== undefined &&
    input.sourceAssetId !== undefined &&
    input.sourceAssetHoldingId !== input.sourceAssetId
  ) {
    fail(
      INVALID_ASSET,
      "sourceAssetHoldingId and sourceAssetId must not disagree",
    );
  }
  const sourceLiteral = exactString(
    input.sourceAssetHoldingId ?? input.sourceAssetId,
    "sourceAssetHoldingId",
    { maxBytes: 33 * 1024 },
  );
  const sourceParts = sourceLiteral.split("#");
  if (sourceParts.length < 2 || sourceParts.length > 3) {
    fail(
      INVALID_ASSET,
      "sourceAssetHoldingId must use <asset-definition>#<owner> with an optional #dataspace:<u64> suffix",
    );
  }
  const sourceOwner = accountInfo(
    sourceParts[1],
    "sourceAssetHoldingId owner",
    authority.discriminant,
  );
  if (sourceOwner.literal !== authority.literal) {
    fail(
      AUTHORITY_MISMATCH,
      "transparent browser transfers require the source asset owner to equal authority",
    );
  }
  const source = {
    definition: exactString(sourceParts[0], "source asset definition", {
      maxBytes: 128,
    }),
    owner: sourceOwner,
    scope: sourceParts[2] ?? null,
  };
  // Decode eagerly so checksum/version failures occur before any large archive allocation.
  assetDefinitionArchive(source.definition);
  assetScopeArchive(source.scope);
  const quantity = normalizeQuantity(input.quantity);
  const tail = normalizeTransactionInputTail(input, authority);
  return {
    networkId,
    authority,
    source,
    quantity,
    destination,
    ...tail,
  };
}

// The ordinary bound remains unchanged. Only one canonical native execution-proof instruction
// can enter the larger corridor; batches, attachments and unrelated instructions cannot.
function assertTransactionPayloadByteBound(payload, networkPrefix) {
  normalizeNetworkPrefix(networkPrefix, FIELD_NETWORK_PREFIX);
  if (payload.length === 0 || payload.length > MAX_EXECUTION_PAYLOAD_BYTES) {
    fail(BOUNDS_EXCEEDED, (TEXT_TRANSACTION_PAYLOAD_2 + "exceeds the compiled browser payload limit"));
  }
  if (payload.length <= MAX_PAYLOAD_BYTES) return;
  if (getNoritoWireLayout() === "dense") {
    fail(BOUNDS_EXCEEDED, "dense transfer payload exceeds one MiB; dense native instructions are not supported");
  }
  try {
    const outer = new Reader(payload, (TEXT_EXECUTION_TRANSACTION + "payload"));
    for (const name of ["domain", FIELD_AUTHORITY, FIELD_CREATION_TIME_MS]) outer.readField(name);
    const executable = new Reader(outer.readField(TEXT_EXECUTABLE), (TEXT_EXECUTION_TRANSACTION + TEXT_EXECUTABLE));
    if (executable.readU32("variant") !== 0) fail(BOUNDS_EXCEEDED, TEXT_LARGER_PAYLOADS_REQUIRE_ONE_NATIVE_EXECUTION_PROOF_INSTRUCTION);
    const instructions = new Reader(executable.readField(FIELD_INSTRUCTIONS), (TEXT_EXECUTION_TRANSACTION + "instructions"));
    if (instructions.readU64("count") !== 1n) fail(BOUNDS_EXCEEDED, TEXT_LARGER_PAYLOADS_REQUIRE_ONE_NATIVE_EXECUTION_PROOF_INSTRUCTION);
    const archive = instructions.readField("item[0]");
    const instruction = new Reader(archive, (TEXT_EXECUTION_TRANSACTION + TEXT_INSTRUCTION));
    const wireId = validateStringArchive(instruction.readField("wireId"), "execution instruction wireId", { maxBytes: 256 });
    if (!LARGE_EXECUTION_WIRE_IDS.has(wireId)) fail(BOUNDS_EXCEEDED, "ordinary transaction payload exceeds one MiB");
    instructions.assertEof(); executable.assertEof();
    validateCanonicalInstructionBox(archive, (TEXT_EXECUTION_TRANSACTION + TEXT_INSTRUCTION), networkPrefix);
  } catch (error) {
    if (error instanceof BrowserTransactionCodecError && error.code === BOUNDS_EXCEEDED) throw error;
    fail(BOUNDS_EXCEEDED, ("larger payloads require one" + TEXT_CANONICAL + "native execution-proof instruction"));
  }
}

function assertTransferPayloadByteBound(payload) {
  if (payload.length === 0 || payload.length > MAX_PAYLOAD_BYTES) {
    fail(BOUNDS_EXCEEDED, `payloadBytes${TEXT_MUST_CONTAIN_2}1..=${MAX_PAYLOAD_BYTES} bytes`);
  }
}

function encodeTransactionPayload(normalized, executable, validatePayloadBound) {
  const payload = struct([
    networkTransactionDomainArchive(normalized.networkId),
    accountArchive(normalized.authority),
    u64(normalized.creationTimeMs),
    executable,
    option(normalized.ttlMs === null ? null : u64(normalized.ttlMs)),
    option(normalized.nonce === null ? null : u32(normalized.nonce)),
    feePaymentArchive(normalized.feePayment),
    metadataArchive(normalized.metadata),
    Buffer.of(0),
  ]);
  validatePayloadBound(payload, normalized.authority.discriminant);
  return payload;
}

function encodeTransferPayload(normalized) {
  const instruction = transferInstructionArchive(
    normalized.source,
    normalized.quantity,
    normalized.destination,
  );
  return encodeTransactionPayload(
    normalized,
    Buffer.concat([enumTag(0), field(vector([instruction]))]),
    assertTransferPayloadByteBound,
  );
}

function normalizeInstructionTransactionInput(input) {
  input = snapshotAllowedFields(
    input,
    INSTRUCTION_INPUT_FIELDS,
    "instruction transaction input",
  );
  const { networkId, authority } = normalizeTransactionInputAuthority(input);
  if (!Array.isArray(input.instructions)) {
    fail(INVALID_INPUT, "instructions must be an array");
  }
  if (
    input.instructions.length === 0 ||
    input.instructions.length > MAX_BROWSER_INSTRUCTIONS
  ) {
    fail(
      BOUNDS_EXCEEDED,
      `instructions${TEXT_MUST_CONTAIN_2}1..=${MAX_BROWSER_INSTRUCTIONS} items`,
    );
  }
  const instructions = input.instructions.map((instruction, index) =>
    encodeCanonicalInstructionBox(instruction, `instructions[${index}]`, authority.discriminant, authority),
  );
  const tail = normalizeTransactionInputTail(input, authority);
  return {
    networkId,
    authority,
    instructions,
    ...tail,
  };
}

function encodeInstructionTransactionPayload(normalized) {
  return encodeTransactionPayload(
    normalized,
    Buffer.concat([u32(0), field(vector(normalized.instructions))]),
    assertTransactionPayloadByteBound,
  );
}

function normalizeExecutableBatchTransactionInput(input) {
  input = snapshotAllowedFields(
    input,
    EXECUTABLE_BATCH_INPUT_FIELDS,
    "executable batch input",
  );
  const { networkId, authority } = normalizeTransactionInputAuthority(input);
  if (!Array.isArray(input.entries)) {
    fail(INVALID_INPUT, "entries must be an array");
  }
  if (
    input.entries.length === 0 ||
    input.entries.length > MAX_BROWSER_INSTRUCTIONS
  ) {
    fail(
      BOUNDS_EXCEEDED,
      `entries${TEXT_MUST_CONTAIN_2}1..=${MAX_BROWSER_INSTRUCTIONS} items`,
    );
  }
  let containsContractCall = false;
  const entries = input.entries.map((source, index) => {
    source = assertPlainDataObject(source, `${TEXT_ENTRIES}${index}]`);
    if (source.kind === FIELD_INSTRUCTION) {
      const entry = snapshotAllowedFields(
        source,
        BATCH_INSTRUCTION_ENTRY_FIELDS,
        `${TEXT_ENTRIES}${index}]`,
      );
      const instruction = encodeCanonicalInstructionBox(
        entry.instruction,
        `${TEXT_ENTRIES}${index}].${TEXT_INSTRUCTION}`,
        authority.discriminant,
      );
      return { kind: FIELD_INSTRUCTION, instruction };
    }
    if (source.kind !== "contractCall") {
      fail(
        INVALID_INPUT,
        `${TEXT_ENTRIES}${index}].kind must be instruction or contractCall`,
      );
    }
    const entry = snapshotAllowedFields(
      source,
      BATCH_CONTRACT_CALL_ENTRY_FIELDS,
      `${TEXT_ENTRIES}${index}]`,
    );
    containsContractCall = true;
    const contractAddressLiteral = exactString(
      entry.contractAddress,
      `${TEXT_ENTRIES}${index}].${TEXT_CONTRACT_ADDRESS}`,
      { maxBytes: 256 },
    );
    let contractAddress;
    try {
      contractAddress = parseCanonicalContractAddress(
        contractAddressLiteral,
        `${TEXT_ENTRIES}${index}].${TEXT_CONTRACT_ADDRESS}`,
      ).literal;
    } catch (error) {
      fail(
        INVALID_INPUT,
        error instanceof Error
          ? error.message
          : `${TEXT_ENTRIES}${index}].contractAddress is invalid`,
      );
    }
    const expectedCodeHash = bytes(
      entry.expectedCodeHash,
      `${TEXT_ENTRIES}${index}].expectedCodeHash`,
      { hex: true, maxBytes: 32 },
    );
    if (expectedCodeHash.length !== 32) {
      fail(
        INVALID_BYTES,
        `${TEXT_ENTRIES}${index}].expectedCodeHash ${TEXT_MUST_BE_EXACTLY_32_BYTES}`,
      );
    }
    if ((expectedCodeHash[31] & 1) === 0) {
      fail(
        INVALID_BYTES,
        `${TEXT_ENTRIES}${index}].expectedCodeHash must carry the${TEXT_CANONICAL}Iroha hash marker bit`,
      );
    }
    const entrypoint = exactString(
      entry.entrypoint,
      `${TEXT_ENTRIES}${index}].entrypoint`,
      { maxBytes: MAX_CONTRACT_ENTRYPOINT_BYTES },
    );
    const argumentBytes =
      entry.arguments === undefined || entry.arguments === null
        ? null
        : bytes(entry.arguments, `${TEXT_ENTRIES}${index}].arguments`, {
            maxBytes: MAX_CONTRACT_ARGUMENT_RECORD_BYTES,
          });
    return {
      kind: "contractCall",
      contractAddress,
      expectedCodeHash,
      entrypoint,
      arguments: argumentBytes,
    };
  });
  const tail = normalizeTransactionInputTail(input, authority, (feePayment) => {
    if (containsContractCall && feePayment.gasLimit === null) {
      fail(
        INVALID_FEE_PAYMENT,
        "feePayment.gasLimit is required when entries contain a contract call",
      );
    }
  });
  return {
    networkId,
    authority,
    entries,
    ...tail,
  };
}

function contractInvocationArchive(invocation) {
  const argumentsArchive =
    invocation.arguments === null
      ? null
      : Buffer.concat([u64(invocation.arguments.length), invocation.arguments]);
  return struct([
    stringValue(invocation.contractAddress),
    invocation.expectedCodeHash,
    stringValue(invocation.entrypoint),
    option(argumentsArchive),
  ]);
}

function executableBatchEntryArchive(entry) {
  if (entry.kind === FIELD_INSTRUCTION) {
    return Buffer.concat([u32(0), field(entry.instruction)]);
  }
  return Buffer.concat([u32(1), field(contractInvocationArchive(entry))]);
}

function encodeExecutableBatchTransactionPayload(normalized) {
  return encodeTransactionPayload(
    normalized,
    Buffer.concat([
      u32(4),
      field(vector(normalized.entries.map(executableBatchEntryArchive))),
    ]),
    assertTransactionPayloadByteBound,
  );
}

function bytes(value, context, { hex = false, maxBytes } = {}) {
  if (Buffer.isBuffer(value)) {
    if (maxBytes !== undefined && value.length > maxBytes) {
      fail(BOUNDS_EXCEEDED, `${context}${TEXT_EXCEEDS}${maxBytes} bytes`);
    }
    return Buffer.from(value);
  }
  if (ArrayBuffer.isView(value)) {
    if (maxBytes !== undefined && value.byteLength > maxBytes) {
      fail(BOUNDS_EXCEEDED, `${context}${TEXT_EXCEEDS}${maxBytes} bytes`);
    }
    try {
      return Buffer.from(
        new Uint8Array(value.buffer, value.byteOffset, value.byteLength),
      );
    } catch {
      fail(INVALID_BYTES, `${context}${TEXT_REFERENCES_DETACHED_OR_INVALID_BYTES}`);
    }
  }
  if (value instanceof ArrayBuffer) {
    if (maxBytes !== undefined && value.byteLength > maxBytes) {
      fail(BOUNDS_EXCEEDED, `${context}${TEXT_EXCEEDS}${maxBytes} bytes`);
    }
    try {
      return Buffer.from(new Uint8Array(value));
    } catch {
      fail(INVALID_BYTES, `${context}${TEXT_REFERENCES_DETACHED_OR_INVALID_BYTES}`);
    }
  }
  if (hex && typeof value === JS_TYPE_STRING) {
    const maximum = maxBytes ?? MAX_SIGNED_TRANSACTION_BYTES;
    if (value.length > maximum * 2 + 2) {
      fail(BOUNDS_EXCEEDED, `${context} hexadecimal input is too large`);
    }
    const literal = value.startsWith("0x") ? value.slice(2) : value;
    if (/^(?:[0-9a-fA-F]{2})+$/u.test(literal)) {
      return Buffer.from(literal, HEX_ENCODING);
    }
  }
  fail(INVALID_BYTES, `${context} must be bytes${hex ? " or exact hexadecimal" : ""}`);
}

function irohaHash(value) {
  const digest = Buffer.from(blake2b256(value));
  digest[digest.length - 1] |= 1;
  return digest;
}

function exactHashHex(value, context) {
  if (typeof value !== JS_TYPE_STRING || !/^[0-9a-f]{63}[13579bdf]$/u.test(value)) {
    fail("invalid_hash", `${context} must be an exact${TEXT_CANONICAL}lowercase 32-byte Iroha hash`);
  }
  return value;
}

function validateStringArchive(payload, context, { maxBytes } = {}) {
  const reader = new Reader(payload, context);
  const value = reader.readField(UTF8_ENCODING);
  reader.assertEof();
  if (maxBytes !== undefined && value.length > maxBytes) {
    fail(BOUNDS_EXCEEDED, `${context}${TEXT_EXCEEDS}${maxBytes}${TEXT_UTF_8_BYTES}`);
  }
  let decoded;
  try {
    decoded = new TextDecoder("utf-8", { fatal: true }).decode(value);
  } catch {
    fail(MALFORMED_PAYLOAD, `${context} contains invalid UTF-8`);
  }
  if (!stringValue(decoded).equals(payload)) {
    fail(MALFORMED_PAYLOAD, `${context} is not canonical`);
  }
  return decoded;
}

function validateNetworkTransactionDomainArchive(payload, context) {
  const reader = new Reader(payload, context);
  const variant = reader.readEnumTag("variant");
  if (variant !== 0) {
    fail(
      UNSUPPORTED_PAYLOAD,
      `${context} must be TransactionDomain::Network`,
    );
  }
  const networkId = reader.readField(FIELD_NETWORK_ID);
  if (networkId.length !== 32 || (networkId[31] & 1) === 0) {
    fail(
      MALFORMED_PAYLOAD,
      `${context}.networkId${TEXT_MUST_CONTAIN_2}exactly 32 marked Iroha hash bytes`,
    );
  }
  reader.assertEof();
  if (!networkTransactionDomainArchive(networkId).equals(payload)) {
    fail(MALFORMED_PAYLOAD, `${context} is not canonical`);
  }
  return networkId;
}

function validateConstVecBytes(payload, context, maximum) {
  const reader = new Reader(payload, context);
  const count = reader.readCount("count");
  if (count === 0n || count > BigInt(maximum)) {
    fail(MALFORMED_PAYLOAD, `${context} must contain between 1 and ${maximum} bytes`);
  }
  const expectedLength = Number(count);
  if (getNoritoWireLayout() === "dense") {
    const output = reader.readBytes(expectedLength, "bytes");
    reader.assertEof();
    return Buffer.from(output);
  }
  const output = Buffer.alloc(expectedLength);
  for (let index = 0; index < expectedLength; index += 1) {
    const item = reader.readField(`item[${index}]`);
    if (item.length !== 1) {
      fail(MALFORMED_PAYLOAD, `${context}.item[${index}]${TEXT_MUST_CONTAIN_2}one byte`);
    }
    output[index] = item[0];
  }
  reader.assertEof();
  return output;
}

// A Norito AccountId: the counted bytes go to the section 2.3 parser, so any
// count other than 50 gets the parser's error. This codec admits single-key
// accounts only. Returns the canonical ID bytes.
function validateAccountArchive(payload, context) {
  const reader = new Reader(payload, context);
  const count = reader.readCount("count");
  if (count > BigInt(payload.length)) {
    fail(MALFORMED_PAYLOAD, `${context} is truncated`);
  }
  const counted = reader.readBytes(Number(count), "id");
  reader.assertEof();
  let id;
  try {
    id = Buffer.from(accountIdBytes(counted));
  } catch (error) {
    if (error instanceof AccountIdLayoutError) {
      fail(INVALID_ACCOUNT, `${context} is not an account ID: ${error.message}`);
    }
    throw error;
  }
  if (!isSingleKeyAccountId(id)) {
    fail(UNSUPPORTED_AUTHORITY, `${context} must be a single-key account`);
  }
  return id;
}

function validateFixedByteArchive(payload, length, context) {
  if (getNoritoWireLayout() === "dense") {
    if (payload.length !== length) fail(MALFORMED_PAYLOAD, `${context} must contain exactly ${length} bytes`);
    return Buffer.from(payload);
  }
  const reader = new Reader(payload, context);
  const output = Buffer.alloc(length);
  for (let index = 0; index < length; index += 1) {
    const item = reader.readField(`item[${index}]`);
    if (item.length !== 1) {
      fail(MALFORMED_PAYLOAD, `${context}.item[${index}]${TEXT_MUST_CONTAIN_2}one byte`);
    }
    output[index] = item[0];
  }
  reader.assertEof();
  return output;
}

function validateScopeArchive(payload, context) {
  const reader = new Reader(payload, context);
  const tag = reader.readEnumTag("tag");
  if (tag === 0) {
    reader.assertEof();
    return;
  }
  if (tag !== 1) {
    fail(MALFORMED_PAYLOAD, `${context} uses unsupported tag ${tag}`);
  }
  const outer = new Reader(reader.readField("dataspace"), `${context}.dataspace`);
  const inner = outer.readField("value");
  outer.assertEof();
  if (inner.length !== 8) {
    fail(MALFORMED_PAYLOAD, `${context}.dataspace${TEXT_MUST_CONTAIN_2}a u64`);
  }
  reader.assertEof();
}

function validateAssetArchive(payload, context) {
  const reader = new Reader(payload, context);
  const owner = validateAccountArchive(reader.readField("owner"), `${context}.owner`);
  validateFixedByteArchive(reader.readField("definition"), 16, `${context}.definition`);
  validateScopeArchive(reader.readField("scope"), `${context}.scope`);
  reader.assertEof();
  return owner;
}

function twosBytesToBigint(payload) {
  if (payload.length === 0) {
    return 0n;
  }
  let value = 0n;
  for (let index = payload.length - 1; index >= 0; index -= 1) {
    value = (value << 8n) | BigInt(payload[index]);
  }
  if ((payload[payload.length - 1] & 0x80) !== 0) {
    value -= 1n << BigInt(payload.length * 8);
  }
  return value;
}

function validateNumericArchive(payload, context) {
  const reader = new Reader(payload, context);
  const mantissaPayload = reader.readField("mantissa");
  const scalePayload = reader.readField("scale");
  reader.assertEof();
  const mantissaReader = new Reader(mantissaPayload, `${context}.mantissa`);
  const byteLength = mantissaReader.readU32("byteLength");
  if (byteLength > MAX_NUMERIC_MANTISSA_BYTES) {
    fail(
      BOUNDS_EXCEEDED,
      `${context}.mantissa exceeds ${MAX_NUMERIC_BITS} bits`,
    );
  }
  const mantissaBytes = mantissaReader.readBytes(byteLength, "bytes");
  mantissaReader.assertEof();
  const mantissa = twosBytesToBigint(mantissaBytes);
  if (mantissa <= 0n || !bigintToTwosBytes(mantissa).equals(mantissaBytes)) {
    fail(MALFORMED_PAYLOAD, `${context}.mantissa is not${TEXT_CANONICAL}and positive`);
  }
  if (mantissa.toString(2).length > MAX_NUMERIC_BITS) {
    fail(BOUNDS_EXCEEDED, `${context}.mantissa exceeds ${MAX_NUMERIC_BITS} bits`);
  }
  if (scalePayload.length !== 4 || scalePayload.readUInt32LE(0) > MAX_NUMERIC_SCALE) {
    fail(MALFORMED_PAYLOAD, `${context}.scale is outside the supported range`);
  }
  const scale = scalePayload.readUInt32LE(0);
  if (scale > 0 && mantissa % 10n === 0n) {
    fail(
      MALFORMED_PAYLOAD,
      `${context} has a non-canonical fractional trailing zero`,
    );
  }
}

function validateFeeChargeLimitsArchive(payload, context) {
  const reader = new Reader(payload, context);
  const count = reader.readCount("count");
  if (count > BigInt(Object.keys(FEE_CHARGE_KIND_TAG).length)) {
    fail(MALFORMED_PAYLOAD, `${context} contains too many charge limits`);
  }
  let previousTag = -1;
  for (let index = 0; index < Number(count); index += 1) {
    const entry = new Reader(
      reader.readField(`item[${index}]`),
      `${context}[${index}]`,
    );
    const kind = new Reader(entry.readField("kind"), `${context}[${index}].kind`);
    const tag = kind.readEnumTag("tag");
    kind.assertEof();
    if (tag > 1 || tag <= previousTag) {
      fail(
        MALFORMED_PAYLOAD,
        `${context} must be uniquely ordered by charge kind`,
      );
    }
    previousTag = tag;
    validateFixedByteArchive(
      entry.readField("assetDefinitionId"),
      16,
      `${context}[${index}].assetDefinitionId`,
    );
    validateNumericArchive(
      entry.readField("maxAmount"),
      `${context}[${index}].maxAmount`,
    );
    entry.assertEof();
  }
  reader.assertEof();
}

function validateFeeProgramIdArchive(payload, context) {
  const reader = new Reader(payload, context);
  validateAccountArchive(reader.readField("sponsor"), `${context}.sponsor`);
  const name = validateStringArchive(
    reader.readField("name"),
    `${context}.name`,
    { maxBytes: MAX_METADATA_KEY_BYTES },
  );
  normalizeFeeProgramName(name, `${context}.name`);
  reader.assertEof();
}

function validateFeePaymentArchive(payload, context) {
  const reader = new Reader(payload, context);
  const tag = reader.readEnumTag("payer");
  if (tag > 1) {
    fail(MALFORMED_PAYLOAD, `${context} uses unsupported payer tag ${tag}`);
  }
  const body = new Reader(reader.readField("value"), `${context}.value`);
  reader.assertEof();
  if (tag === 1) {
    validateFeeProgramIdArchive(
      body.readField("programId"),
      `${context}.programId`,
    );
    const revision = body.readField(TEXT_PROGRAM_REVISION);
    if (revision.length !== 8 || revision.readBigUInt64LE(0) === 0n) {
      fail(MALFORMED_PAYLOAD, `${context}.programRevision must be non-zero u64`);
    }
  }
  validateFeeChargeLimitsArchive(
    body.readField("chargeLimits"),
    `${context}.chargeLimits`,
  );
  const gasLimit = validateOption(body.readField("gasLimit"), 8, `${context}.gasLimit`, {
    nonZero: true,
  });
  body.assertEof();
  return { gasLimit };
}

function validateFrame(frame, context) {
  if (frame.length < 40 || frame.subarray(0, 4).toString("ascii") !== "NRT0") {
    fail(MALFORMED_PAYLOAD, `${context} is not an NRT0 frame`);
  }
  const reader = new Reader(frame, context, false);
  reader.readBytes(4, "magic");
  if (reader.readU8("major") !== 0 || reader.readU8("minor") !== 0) {
    fail(MALFORMED_PAYLOAD, `${context} uses an unsupported NRT0 version`);
  }
  if (!reader.readBytes(16, "schemaHash").equals(TRANSFER_SCHEMA_HASH)) {
    fail(MALFORMED_PAYLOAD, `${context} has the wrong transfer schema hash`);
  }
  if (reader.readU8("reserved") !== 0) {
    fail(MALFORMED_PAYLOAD, `${context} has a non-zero reserved byte`);
  }
  const length = reader.readU64("payloadLength");
  const expectedCrc = reader.readU64("crc64");
  if (reader.readU8("flags") !== COMPACT_LEN_FLAG) {
    fail(MALFORMED_PAYLOAD, `${context} must advertise compact-length layout only`);
  }
  if (length > BigInt(Number.MAX_SAFE_INTEGER)) {
    fail(MALFORMED_PAYLOAD, `${context} payload length is too large`);
  }
  const payload = reader.readBytes(Number(length), "payload");
  reader.assertEof();
  if (crc64Xz(payload) !== expectedCrc) {
    fail(MALFORMED_PAYLOAD, `${context} CRC64 does not match`);
  }
  return payload;
}

function validateTransferExecutable(payload, context) {
  const executable = new Reader(payload, context);
  if (executable.readEnumTag("variant") !== 0) {
    fail(UNSUPPORTED_EXECUTABLE, `${context} must use Executable::Instructions`);
  }
  const instructions = new Reader(executable.readField(FIELD_INSTRUCTIONS), `${context}.instructions`);
  if (instructions.readCount("count") !== 1n) {
    fail(UNSUPPORTED_EXECUTABLE, `${context}${TEXT_MUST_CONTAIN}exactly one ${TEXT_INSTRUCTION}`);
  }
  const instruction = new Reader(
    instructions.readField("item[0]"),
    `${context}${TEXT_INSTRUCTIONS}0]`,
  );
  const wireId = validateStringArchive(
    instruction.readField("wireId"),
    `${context}${TEXT_INSTRUCTIONS}0].wireId`,
    { maxBytes: Buffer.byteLength(WIRE_ID_IROHA_TRANSFER, UTF8_ENCODING) },
  );
  if (wireId !== WIRE_ID_IROHA_TRANSFER) {
    fail(UNSUPPORTED_INSTRUCTION, `${context}${TEXT_MUST_CONTAIN}iroha.transfer`);
  }
  const dense = getNoritoWireLayout() === "dense";
  const frameContainer = new Reader(
    instruction.readField("frameContainer"),
    `${context}${TEXT_INSTRUCTIONS}0].frameContainer`,
    dense,
  );
  const frame = frameContainer.readField("frame");
  frameContainer.assertEof();
  instruction.assertEof();
  instructions.assertEof();
  executable.assertEof();
  const transferPayload = dense ? frame : validateFrame(frame, `${context}${TEXT_INSTRUCTIONS}0].frame`);
  const transfer = new Reader(transferPayload, `${context}.transfer`);
  if (transfer.readEnumTag("variant") !== 2) {
    fail(UNSUPPORTED_INSTRUCTION, `${context}${TEXT_MUST_CONTAIN}Transfer::Asset`);
  }
  const body = new Reader(transfer.readField("body"), `${context}.transfer.body`);
  const sourceOwner = validateAssetArchive(
    body.readField("source"),
    `${context}.transfer.source`,
  );
  validateNumericArchive(body.readField("quantity"), `${context}.transfer.quantity`);
  validateAccountArchive(body.readField("destination"), `${context}.transfer.destination`);
  body.assertEof();
  transfer.assertEof();
  return sourceOwner;
}

function validateBrowserInstructionExecutable(payload, context, networkPrefix, authority) {
  const executable = new Reader(payload, context);
  if (executable.readU32("variant") !== 0) {
    fail(UNSUPPORTED_EXECUTABLE, `${context} must use Executable::Instructions`);
  }
  const instructions = new Reader(
    executable.readField(FIELD_INSTRUCTIONS),
    `${context}.instructions`,
  );
  const count = instructions.readU64("count");
  if (count === 0n || count > BigInt(MAX_BROWSER_INSTRUCTIONS)) {
    fail(
      BOUNDS_EXCEEDED,
      `${context}${TEXT_MUST_CONTAIN}1..=${MAX_BROWSER_INSTRUCTIONS} instructions`,
    );
  }
  for (let index = 0; index < Number(count); index += 1) {
    const instructionArchive = instructions.readField(`item[${index}]`);
    const instruction = new Reader(
      instructionArchive,
      `${context}${TEXT_INSTRUCTIONS}${index}]`,
    );
    const wireId = validateStringArchive(
      instruction.readField("wireId"),
      `${context}${TEXT_INSTRUCTIONS}${index}].wireId`,
      { maxBytes: 256 },
    );
    if (!SUPPORTED_BROWSER_INSTRUCTION_WIRE_IDS.has(wireId)) {
      fail(
        UNSUPPORTED_INSTRUCTION,
        `${context}${TEXT_INSTRUCTIONS}${index}] uses unsupported browser instruction ${wireId}`,
      );
    }
    const frameContainer = new Reader(
      instruction.readField("frameContainer"),
      `${context}${TEXT_INSTRUCTIONS}${index}].frameContainer`,
      false,
    );
    frameContainer.readField("frame");
    frameContainer.assertEof();
    instruction.assertEof();
    if (authority?.inspection && !GAME_INSTRUCTION_WIRE_IDS_V1.includes(wireId)) {
      fail(UNSUPPORTED_INSTRUCTION, "inspected game transactions require game instructions");
    }
    if (authority?.inspection && (wireId === GAME_PAYOUT_WIRE_ID || authority.payout) &&
        (!authority.payout || wireId !== GAME_PAYOUT_WIRE_ID || count !== 1n)) {
      fail(UNSUPPORTED_INSTRUCTION, "browser payout requires exactly one claim and its inspected destination");
    }
    try {
      if (!GAME_INSTRUCTION_WIRE_IDS_V1.includes(wireId)) {
        noritoDecodeInstructionBoxArchive(instructionArchive, networkPrefix);
      } else if (authority === null) {
        validateSignedGameArchiveV1(instructionArchive);
      } else {
        decodeGameInstructionArchiveV1(instructionArchive, authority.payout);
      }
    } catch (error) {
      fail(
        MALFORMED_INSTRUCTION,
        `${context}${TEXT_INSTRUCTIONS}${index}] has an invalid inner frame: ${error.message}`,
      );
    }
  }
  instructions.assertEof();
  executable.assertEof();
}

function validateCanonicalInstructionBox(payload, context, networkPrefix) {
  try {
    noritoDecodeInstructionBoxArchive(payload, networkPrefix);
  } catch (error) {
    fail(
      MALFORMED_INSTRUCTION,
      `${context} has an invalid inner frame: ${error.message}`,
    );
  }
}

function validateContractArgumentOption(payload, context) {
  const optionReader = new Reader(payload, context);
  const tag = optionReader.readU8("tag");
  if (tag === 0) {
    optionReader.assertEof();
    return;
  }
  if (tag !== 1) {
    fail(MALFORMED_PAYLOAD, `${context} uses invalid option tag ${tag}`);
  }
  const record = new Reader(optionReader.readField("value"), `${context}.value`);
  optionReader.assertEof();
  const length = record.readU64("length");
  if (length > BigInt(MAX_CONTRACT_ARGUMENT_RECORD_BYTES)) {
    fail(
      BOUNDS_EXCEEDED,
      `${context}${TEXT_EXCEEDS}${MAX_CONTRACT_ARGUMENT_RECORD_BYTES} bytes`,
    );
  }
  record.readBytes(Number(length), "bytes");
  record.assertEof();
}

function validateContractInvocationArchive(payload, context) {
  const invocation = new Reader(payload, context);
  const contractAddress = validateStringArchive(
    invocation.readField(TEXT_CONTRACT_ADDRESS),
    `${context}.${TEXT_CONTRACT_ADDRESS}`,
    { maxBytes: 256 },
  );
  exactString(contractAddress, `${context}.${TEXT_CONTRACT_ADDRESS}`, { maxBytes: 256 });
  try {
    parseCanonicalContractAddress(contractAddress, `${context}.${TEXT_CONTRACT_ADDRESS}`);
  } catch (error) {
    fail(
      MALFORMED_PAYLOAD,
      error instanceof Error
        ? error.message
        : `${context}.contractAddress is invalid`,
    );
  }
  const expectedCodeHash = invocation.readField("expectedCodeHash");
  if (expectedCodeHash.length !== 32 || (expectedCodeHash[31] & 1) === 0) {
    fail(
      MALFORMED_PAYLOAD,
      `${context}.expectedCodeHash must be a${TEXT_CANONICAL}32-byte Iroha hash`,
    );
  }
  const entrypoint = validateStringArchive(
    invocation.readField("entrypoint"),
    `${context}.entrypoint`,
    { maxBytes: MAX_CONTRACT_ENTRYPOINT_BYTES },
  );
  exactString(entrypoint, `${context}.entrypoint`, {
    maxBytes: MAX_CONTRACT_ENTRYPOINT_BYTES,
  });
  validateContractArgumentOption(
    invocation.readField("arguments"),
    `${context}.arguments`,
  );
  invocation.assertEof();
}

function validateExecutableBatch(payload, context, networkPrefix) {
  const executable = new Reader(payload, context);
  if (executable.readU32("variant") !== 4) {
    fail(UNSUPPORTED_EXECUTABLE, `${context} must use Executable::Batch`);
  }
  const entries = new Reader(
    executable.readField("entries"),
    `${context}.entries`,
  );
  const count = entries.readU64("count");
  if (count === 0n || count > BigInt(MAX_BROWSER_INSTRUCTIONS)) {
    fail(
      BOUNDS_EXCEEDED,
      `${context}${TEXT_MUST_CONTAIN}1..=${MAX_BROWSER_INSTRUCTIONS} entries`,
    );
  }
  let containsContractCall = false;
  for (let index = 0; index < Number(count); index += 1) {
    const entry = new Reader(
      entries.readField(`item[${index}]`),
      `${context}.entries[${index}]`,
    );
    const tag = entry.readU32("variant");
    const value = entry.readField("value");
    entry.assertEof();
    if (tag === 0) {
      validateCanonicalInstructionBox(
        value,
        `${context}.entries[${index}].${TEXT_INSTRUCTION}`,
        networkPrefix,
      );
    } else if (tag === 1) {
      containsContractCall = true;
      validateContractInvocationArchive(
        value,
        `${context}.entries[${index}].contractCall`,
      );
    } else {
      fail(
        UNSUPPORTED_EXECUTABLE,
        `${context}.entries[${index}] uses unsupported variant ${tag}`,
      );
    }
  }
  entries.assertEof();
  executable.assertEof();
  return { containsContractCall };
}

function validateOption(payload, expectedLength, context, { nonZero = false } = {}) {
  const reader = new Reader(payload, context);
  const tag = reader.readU8("tag");
  if (tag === 0) {
    reader.assertEof();
    return null;
  }
  if (tag !== 1) {
    fail(MALFORMED_PAYLOAD, `${context} uses invalid option tag ${tag}`);
  }
  const value = reader.readField("value");
  reader.assertEof();
  if (value.length !== expectedLength) {
    fail(MALFORMED_PAYLOAD, `${context} has the wrong integer width`);
  }
  const numeric = expectedLength === 8 ? value.readBigUInt64LE(0) : BigInt(value.readUInt32LE(0));
  if (nonZero && numeric === 0n) {
    fail(MALFORMED_PAYLOAD, `${context} must be non-zero when present`);
  }
  return numeric;
}

function validateRequiredTtlOption(payload, context) {
  const ttl = validateOption(payload, 8, context, { nonZero: true });
  if (ttl === null) fail(MALFORMED_PAYLOAD, `${context} is required`);
  return ttl;
}

function validateMetadataArchive(payload, context) {
  const reader = new Reader(payload, context);
  const count = reader.readCount("count");
  if (count > BigInt(MAX_METADATA_ENTRIES)) {
    fail(BOUNDS_EXCEEDED, `${context}${TEXT_EXCEEDS}${MAX_METADATA_ENTRIES} entries`);
  }
  const state = { nodes: 1, stack: new Set() };
  const normalizedMetadata = Object.create(null);
  let previousKey = null;
  for (let index = 0; index < Number(count); index += 1) {
    const entry = new Reader(reader.readField(`entry[${index}]`), `${context}[${index}]`);
    const key = validateStringArchive(
      entry.readField("key"),
      `${context}[${index}].key`,
      { maxBytes: MAX_METADATA_KEY_BYTES },
    );
    validateMetadataKey(key, `${context}[${index}].key`);
    if (previousKey !== null && compareUtf8Strings(previousKey, key) >= 0) {
      fail(MALFORMED_PAYLOAD, `${context} keys must be unique and sorted`);
    }
    previousKey = key;
    const json = new Reader(entry.readField("json"), `${context}[${index}].json`);
    const jsonText = validateStringArchive(
      json.readField("value"),
      `${context}[${index}].json.value`,
      { maxBytes: MAX_METADATA_JSON_BYTES },
    );
    if (Buffer.byteLength(jsonText, UTF8_ENCODING) > MAX_METADATA_JSON_BYTES) {
      fail(
        BOUNDS_EXCEEDED,
        `${context}[${index}] JSON exceeds ${MAX_METADATA_JSON_BYTES}${TEXT_UTF_8_BYTES}`,
      );
    }
    json.assertEof();
    entry.assertEof();
    let parsed;
    try {
      parsed = JSON.parse(jsonText);
    } catch {
      fail(MALFORMED_PAYLOAD, `${context}[${index}] contains invalid JSON`);
    }
    const normalized = normalizeMetadataValue(
      parsed,
      `${context}.${key}`,
      1,
      state,
    );
    if (canonicalJsonStringify(normalized) !== jsonText) {
      fail(MALFORMED_PAYLOAD, `${context}[${index}] JSON is not canonical`);
    }
    normalizedMetadata[key] = normalized;
  }
  reader.assertEof();
  if (
    Buffer.byteLength(canonicalJsonStringify(normalizedMetadata), UTF8_ENCODING) >
    MAX_METADATA_JSON_BYTES
  ) {
    fail(
      BOUNDS_EXCEEDED,
      `${context}${TEXT_CANONICAL}JSON exceeds ${MAX_METADATA_JSON_BYTES}${TEXT_UTF_8_BYTES}`,
    );
  }
  return normalizedMetadata;
}

function validateTransactionPayload(
  payload,
  authorityLiteral,
  expectedNetworkId,
  networkPrefix,
) {
  normalizeNetworkPrefix(networkPrefix, FIELD_NETWORK_PREFIX);
  return validateTransactionPayloadEnvelope(
    payload,
    authorityLiteral,
    expectedNetworkId,
    networkPrefix,
    assertTransferPayloadByteBound,
    (executable, authorityId) => {
      const sourceOwner = validateTransferExecutable(
        executable,
        CONTEXT_TRANSACTION_PAYLOAD_EXECUTABLE,
      );
      if (!sourceOwner.equals(authorityId)) {
        fail(
          AUTHORITY_MISMATCH,
          ("source asset owner " + TEXT_DOES_NOT_MATCH + "transaction authority"),
        );
      }
    },
  );
}

function validateInstructionTransactionPayload(
  payload,
  authorityLiteral,
  expectedNetworkId,
  networkPrefix,
  inspection,
  allowStandaloneCall = false,
) {
  normalizeNetworkPrefix(networkPrefix, FIELD_NETWORK_PREFIX);
  return validateTransactionPayloadEnvelope(
    payload,
    authorityLiteral,
    expectedNetworkId,
    networkPrefix,
    assertTransactionPayloadByteBound,
    (executable, _authorityId, authority) => {
      if (executable.length < 4) {
        fail(MALFORMED_PAYLOAD, (TEXT_TRANSACTION_PAYLOAD + "executable is truncated"));
      }
      // Only inspect already signed Torii calls. Keep instruction and batch
      // builders, signable validation and finalizers on their existing inputs.
      if (allowStandaloneCall && executable.readUInt32LE(0) === 1) {
        const call = new Reader(executable, CONTEXT_TRANSACTION_PAYLOAD_EXECUTABLE);
        call.readU32("variant");
        validateContractInvocationArchive(
          call.readField("contractCall"),
          `${CONTEXT_TRANSACTION_PAYLOAD_EXECUTABLE}.contractCall`,
        );
        call.assertEof();
        return { containsContractCall: true };
      }
      if (executable.readUInt32LE(0) === 4) {
        if (authority?.inspection) fail(UNSUPPORTED_EXECUTABLE, "inspected game transactions require direct instructions");
        return validateExecutableBatch(
          executable,
          CONTEXT_TRANSACTION_PAYLOAD_EXECUTABLE,
          networkPrefix,
        );
      }
      validateBrowserInstructionExecutable(
        executable,
        CONTEXT_TRANSACTION_PAYLOAD_EXECUTABLE,
        networkPrefix,
        authority,
      );
      return { containsContractCall: false };
    },
    (batchValidation, feePayment) => {
      if (batchValidation.containsContractCall && feePayment.gasLimit === null) {
        fail(
          INVALID_FEE_PAYMENT,
          (TEXT_TRANSACTION_PAYLOAD_2 + "feePayment.gasLimit is required for contract calls"),
        );
      }
    },
    inspection,
  );
}

function validateTransactionPayloadEnvelope(
  payload,
  authorityLiteral,
  expectedNetworkId,
  networkPrefix,
  validatePayloadBound,
  validateExecutable,
  validateFeePayment,
  inspection,
) {
  validatePayloadBound(payload, networkPrefix);
  const assertedAuthority =
    authorityLiteral === null
      ? null
      : accountInfo(authorityLiteral, TEXT_SIGNABLE_AUTHORITY, networkPrefix, inspection);
  const reader = new Reader(payload, CONTEXT_TRANSACTION_PAYLOAD);
  const networkId = validateNetworkTransactionDomainArchive(
    reader.readField("domain"),
    (TEXT_TRANSACTION_PAYLOAD + "domain"),
  );
  if (expectedNetworkId !== null) {
    requireExpectedNetworkId(
      networkId,
      expectedNetworkId,
      (TEXT_TRANSACTION_PAYLOAD_2 + "NetworkId"),
    );
  }
  const authorityArchive = reader.readField(FIELD_AUTHORITY);
  const authorityId = validateAccountArchive(
    authorityArchive,
    (TEXT_TRANSACTION_PAYLOAD + "authority"),
  );
  if (
    assertedAuthority !== null &&
    !authorityArchive.equals(accountArchive(assertedAuthority))
  ) {
    fail(AUTHORITY_MISMATCH, SIGNABLE_AUTHORITY_PAYLOAD_MISMATCH_MESSAGE);
  }
  const creationTime = reader.readField(FIELD_CREATION_TIME_MS);
  if (creationTime.length !== 8) {
    fail(MALFORMED_PAYLOAD, (TEXT_TRANSACTION_PAYLOAD + TEXT_CREATION_TIME_MS_MUST_BE_A_U64));
  }
  const executableValidation = validateExecutable(
    reader.readField(TEXT_EXECUTABLE),
    authorityId,
    assertedAuthority,
  );
  const ttl = validateRequiredTtlOption(
    reader.readField("ttlMs"),
    (TEXT_TRANSACTION_PAYLOAD + "ttlMs"),
  );
  if (assertedAuthority?.payout) {
    const age = BigInt(Date.now()) - creationTime.readBigUInt64LE();
    if (age < 0n || age >= ttl || ttl > BigInt(MAX_BROWSER_PAYOUT_AGE_MS)) {
      fail(MALFORMED_PAYLOAD, "future, expired or overlong browser game payout");
    }
  }
  validateOption(reader.readField("nonce"), 4, (TEXT_TRANSACTION_PAYLOAD + "nonce"), {
    nonZero: true,
  });
  const feePayment = validateFeePaymentArchive(
    reader.readField(FIELD_FEE_PAYMENT),
    (TEXT_TRANSACTION_PAYLOAD + "feePayment"),
  );
  validateFeePayment?.(executableValidation, feePayment);
  rejectLegacyFeeMetadata(
    validateMetadataArchive(
      reader.readField(FIELD_METADATA),
      (TEXT_TRANSACTION_PAYLOAD + "metadata"),
    ),
  );
  if (!reader.readField("attachments").equals(Buffer.of(0))) {
    fail(
      UNSUPPORTED_PAYLOAD,
      PROOF_ATTACHMENT_UNSUPPORTED_MESSAGE,
    );
  }
  reader.assertEof();
  return assertedAuthority ?? singleKeyAccountOfId(authorityId, (TEXT_TRANSACTION_PAYLOAD + "authority"));
}

/**
 * Inspect the signature-bound fields shared by every canonical transaction
 * payload without interpreting its executable.
 *
 * This is internal Torii response-validation plumbing. It deliberately keeps
 * the fee archive opaque so callers can compare it byte-for-byte with the
 * exact response DTO encoding.
 *
 * @param {ArrayBufferView | ArrayBuffer | Buffer} payloadBytes
 * @param {string | null} expectedAuthority
 * @param {number} networkPrefix Caller-selected I105 deployment prefix (u16).
 * @returns {{
 *   networkId: Buffer,
 *   creationTimeMs: bigint,
 *   ttlMs: bigint,
 *   executableArchive: Buffer,
 *   feePaymentArchive: Buffer,
 *   metadataArchive: Buffer,
 * }}
 */
export function inspectCanonicalTransactionPayloadBindings(
  payloadBytes,
  expectedAuthority,

  networkPrefix,
) {
  normalizeNetworkPrefix(networkPrefix, FIELD_NETWORK_PREFIX);
  return inspectTransactionPayloadBindings(
    payloadBytes,
    expectedAuthority,

    MAX_EXECUTION_PAYLOAD_BYTES,
    (payload) => assertTransactionPayloadByteBound(payload, networkPrefix),
  );
}

/**
 * @internal Multisig and contract-call drafts retain the ordinary payload bound;
 * their complete canonical fields remain bound to the caller's explicit expectation.
 */
export function _inspectOrdinaryCanonicalTransactionPayloadBindings(
  payloadBytes,
  expectedAuthority,

) {
  return inspectTransactionPayloadBindings(
    payloadBytes,
    expectedAuthority,

    MAX_PAYLOAD_BYTES,
    assertTransferPayloadByteBound,
  );
}

function inspectTransactionPayloadBindings(
  payloadBytes,
  expectedAuthority,

  maximumBytes,
  validatePayloadBound,
) {
  const payload = bytes(payloadBytes, CONTEXT_TRANSACTION_PAYLOAD, {
    maxBytes: maximumBytes,
  });
  validatePayloadBound(payload);
  const reader = new Reader(payload, CONTEXT_TRANSACTION_PAYLOAD);
  const networkId = validateNetworkTransactionDomainArchive(
    reader.readField("domain"),
    (TEXT_TRANSACTION_PAYLOAD + "domain"),
  );
  const authorityArchive = reader.readField(FIELD_AUTHORITY);
  if (expectedAuthority !== null) {
    const expectedAuthorityArchive = Buffer.from(
      encodeAccountIdNoritoValue(
        expectedAuthority,
        (TEXT_TRANSACTION_PAYLOAD_2 + "expected authority"),
      ),
    );
    if (!authorityArchive.equals(expectedAuthorityArchive)) {
      fail(
        AUTHORITY_MISMATCH,
        (TEXT_TRANSACTION_PAYLOAD_2 + "authority " + TEXT_DOES_NOT_MATCH + "the requested signer"),
      );
    }
  }
  const creationTimeArchive = reader.readField(FIELD_CREATION_TIME_MS);
  if (creationTimeArchive.length !== 8) {
    fail(MALFORMED_PAYLOAD, (TEXT_TRANSACTION_PAYLOAD + TEXT_CREATION_TIME_MS_MUST_BE_A_U64));
  }
  const executableArchive = reader.readField(TEXT_EXECUTABLE);
  const ttlMs = validateOption(
    reader.readField("ttlMs"),
    8,
    (TEXT_TRANSACTION_PAYLOAD + "ttlMs"),
    { nonZero: true },
  );
  if (validateOption(reader.readField("nonce"), 4, (TEXT_TRANSACTION_PAYLOAD + "nonce"), {
    nonZero: true,
  }) !== null) {
    fail(UNSUPPORTED_PAYLOAD, (TEXT_TRANSACTION_PAYLOAD + "nonce must be absent"));
  }
  const feePaymentArchive = reader.readField(FIELD_FEE_PAYMENT);
  const metadataArchive = reader.readField(FIELD_METADATA);
  rejectLegacyFeeMetadata(
    validateMetadataArchive(metadataArchive, (TEXT_TRANSACTION_PAYLOAD + "metadata")),
  );
  if (!reader.readField("attachments").equals(Buffer.of(0))) {
    fail(UNSUPPORTED_PAYLOAD, PROOF_ATTACHMENT_UNSUPPORTED_MESSAGE);
  }
  reader.assertEof();
  return {
    networkId: Buffer.from(networkId),
    creationTimeMs: creationTimeArchive.readBigUInt64LE(0),
    ttlMs,
    executableArchive: Buffer.from(executableArchive),
    feePaymentArchive: Buffer.from(feePaymentArchive),
    metadataArchive: Buffer.from(metadataArchive),
  };
}

/**
 * @internal Restrict a validated Stock signable to one direct native Stock operation
 * with the wallet's exact, independently chosen fee and payer. Canonical
 * re-encoding of the whole fee archive excludes gas, additional charges and any
 * other payer. Without `feeSponsor` the signer pays.
 */
export function _inspectStockWalletPayloadV1(signable, assetDefinitionId, maxAmount, operation, owner, feeSponsor) {
  const bindings = inspectCanonicalTransactionPayloadBindings(
    signable.payloadBytes,
    null, // validateBrowserInstructionTransactionSignable already bound this authority.
    signable.networkPrefix,
  );
  const expectedFee = normalizeFeePayment({
    ...(feeSponsor === undefined ? { payer: "authority" } : {
      payer: "sponsor",
      ...snapshotAllowedFields(feeSponsor, STOCK_FEE_SPONSOR_FIELDS, "feeSponsor"),
    }),
    chargeLimits: [{ kind: "nexus", assetDefinitionId, maxAmount }],
  }, { discriminant: signable.networkPrefix, inspection: signable });
  if (!feePaymentArchive(expectedFee).equals(bindings.feePaymentArchive)) {
    fail(INVALID_FEE_PAYMENT, "Stock settlement requires the exact approved Nexus fee");
  }
  if (!metadataArchive({}).equals(bindings.metadataArchive)) {
    fail(UNSUPPORTED_PAYLOAD, "Stock settlement must not contain metadata");
  }
  const executable = new Reader(bindings.executableArchive, "Stock executable");
  if (executable.readU32("variant") !== 0) {
    fail(UNSUPPORTED_EXECUTABLE, "Stock settlement requires direct native instructions");
  }
  const instructions = new Reader(executable.readField(FIELD_INSTRUCTIONS), "Stock instructions");
  executable.assertEof();
  if (instructions.readU64("count") !== 1n) {
    fail(UNSUPPORTED_INSTRUCTION, "Stock settlement requires exactly one instruction");
  }
  const archive = instructions.readField("item[0]");
  instructions.assertEof();
  let destination;
  if (operation === "ClaimGamePayoutV1") {
    destination = accountInfo(owner, "Stock payout owner", signable.networkPrefix,
      signable.nativeIdentity === undefined ? undefined : {
        nativeIdentity: signable.payoutIdentity, networkId: signable.networkId, baseUrl: signable.baseUrl,
      });
    if (destination.algorithm !== "ml-dsa") {
      fail(UNSUPPORTED_ALGORITHM, "Stock payout owner must use ML-DSA-65");
    }
  } else if (!["SettleStockSessionV1", "OpenGameSessionV1", "JoinGameSessionV1", "StartGameSessionV1", "CommitStockCheckpointV1",
    "AdvanceGameDeadlineV1", "ExpireGameSessionV1", "ChallengeGameSessionV1", "CommitGameInputsV1", "RevealGameInputsV1"].includes(operation)) {
    fail(UNSUPPORTED_INSTRUCTION, "Unsupported Stock wallet operation");
  }
  const instruction = decodeGameInstructionArchiveV1(archive, destination);
  if (!Object.hasOwn(instruction, operation) || Object.keys(instruction).length !== 1) {
    fail(UNSUPPORTED_INSTRUCTION, `Stock review requires ${operation}`);
  }
  return {
    body: instruction[operation],
    creationTimeMs: bindings.creationTimeMs,
    ttlMs: bindings.ttlMs,
  };
}

/**
 * Decode and bind one canonical unsigned verifying-key registry transaction.
 *
 * This is deliberately narrower than the general browser transaction decoder:
 * the payload must target the immutable network and authority supplied by the
 * caller and contain exactly one requested registry instruction. The returned
 * instruction has already passed a byte-for-byte canonical Norito round trip.
 *
 * @param {ArrayBufferView | ArrayBuffer | Buffer} payloadBytes
 * @param {{
 *   expectedNetworkId: import("./networkId.js").NetworkId,
 *   expectedAuthority: string,
 *   operation: "register" | "update",
 * }} constraints
 * @returns {object}
 */
export function decodeCanonicalVerifyingKeyTransactionPayload(
  payloadBytes,
  constraints,
) {
  const payload = bytes(payloadBytes, (TEXT_VERIFYING_KEY_TRANSACTION + "payload"), {
    maxBytes: MAX_VERIFYING_KEY_DRAFT_PAYLOAD_BYTES,
  });
  if (
    payload.length === 0 ||
    payload.length > MAX_VERIFYING_KEY_DRAFT_PAYLOAD_BYTES
  ) {
    fail(
      BOUNDS_EXCEEDED,
      `${TEXT_VERIFYING_KEY_TRANSACTION}payload${TEXT_MUST_CONTAIN_2}1..=${MAX_VERIFYING_KEY_DRAFT_PAYLOAD_BYTES} bytes`,
    );
  }
  const expectedNetworkId = exactNetworkId(
    constraints?.expectedNetworkId,
    "verifying-key signing context.networkId",
  );
  const networkPrefix = normalizeNetworkPrefix(constraints?.networkPrefix, FIELD_NETWORK_PREFIX);
  const expectedAuthority = accountInfo(
    constraints?.expectedAuthority,
    "verifying-key request.authority",
    networkPrefix,
  );
  const operation = constraints?.operation;
  if (operation !== "register" && operation !== "update") {
    fail(
      INVALID_INPUT,
      "verifying-key signing context.operation must be register or update",
    );
  }

  const reader = new Reader(payload, (TEXT_VERIFYING_KEY_TRANSACTION + "payload"));
  const networkId = validateNetworkTransactionDomainArchive(
    reader.readField("domain"),
    (TEXT_VERIFYING_KEY_TRANSACTION + "payload.domain"),
  );
  if (!networkId.equals(expectedNetworkId)) {
    fail(
      "network_mismatch",
      (TEXT_VERIFYING_KEY_TRANSACTION + "payload changed the configured NetworkId"),
    );
  }
  const authorityArchive = reader.readField(FIELD_AUTHORITY);
  validateAccountArchive(
    authorityArchive,
    (TEXT_VERIFYING_KEY_TRANSACTION + "payload.authority"),
  );
  if (!authorityArchive.equals(accountArchive(expectedAuthority))) {
    fail(
      AUTHORITY_MISMATCH,
      (TEXT_VERIFYING_KEY_TRANSACTION + "payload changed the requested authority"),
    );
  }
  const creationTime = reader.readField(FIELD_CREATION_TIME_MS);
  if (creationTime.length !== 8) {
    fail(
      MALFORMED_PAYLOAD,
      (TEXT_VERIFYING_KEY_TRANSACTION + "payload." + TEXT_CREATION_TIME_MS_MUST_BE_A_U64),
    );
  }

  const executable = new Reader(
    reader.readField(TEXT_EXECUTABLE),
    (TEXT_VERIFYING_KEY_TRANSACTION + "payload." + TEXT_EXECUTABLE),
  );
  if (executable.readU32("variant") !== 0) {
    fail(
      UNSUPPORTED_EXECUTABLE,
      (TEXT_VERIFYING_KEY_TRANSACTION + "payload" + TEXT_MUST_CONTAIN_2 + "native instructions"),
    );
  }
  const instructions = new Reader(
    executable.readField(FIELD_INSTRUCTIONS),
    (TEXT_VERIFYING_KEY_TRANSACTION + "payload.instructions"),
  );
  const instructionCount = instructions.readU64("count");
  if (
    instructionCount >
    BigInt(MAX_VERIFYING_KEY_DRAFT_INSTRUCTION_FIELDS)
  ) {
    fail(
      BOUNDS_EXCEEDED,
      (TEXT_VERIFYING_KEY_TRANSACTION + "payload contains too many instructions"),
    );
  }
  const instructionArchives = [];
  for (let index = 0; index < Number(instructionCount); index += 1) {
    instructionArchives.push(instructions.readField(`item[${index}]`));
  }
  instructions.assertEof();
  executable.assertEof();
  if (instructionCount !== 1n) {
    fail(
      UNSUPPORTED_INSTRUCTION,
      (TEXT_VERIFYING_KEY_TRANSACTION + "payload" + TEXT_MUST_CONTAIN_2 + "exactly one instruction"),
    );
  }
  const [instructionArchive] = instructionArchives;

  let instruction;
  try {
    instruction = noritoDecodeInstructionBoxArchive(instructionArchive, networkPrefix);
  } catch (error) {
    fail(
      MALFORMED_INSTRUCTION,
      `${TEXT_VERIFYING_KEY_TRANSACTION}payload contains a non-canonical instruction: ${error.message}`,
    );
  }

  validateRequiredTtlOption(
    reader.readField("ttlMs"),
    (TEXT_VERIFYING_KEY_TRANSACTION + "payload.ttlMs"),
  );
  validateOption(
    reader.readField("nonce"),
    4,
    (TEXT_VERIFYING_KEY_TRANSACTION + "payload.nonce"),
    { nonZero: true },
  );
  validateFeePaymentArchive(
    reader.readField(FIELD_FEE_PAYMENT),
    (TEXT_VERIFYING_KEY_TRANSACTION + "payload.feePayment"),
  );
  rejectLegacyFeeMetadata(
    validateMetadataArchive(
      reader.readField(FIELD_METADATA),
      (TEXT_VERIFYING_KEY_TRANSACTION + "payload.metadata"),
    ),
  );
  if (!reader.readField("attachments").equals(Buffer.of(0))) {
    fail(
      UNSUPPORTED_PAYLOAD,
      (TEXT_VERIFYING_KEY_TRANSACTION + "payload must not contain proof attachments"),
    );
  }
  reader.assertEof();

  const variant =
    operation === "register" ? "RegisterVerifyingKey" : "UpdateVerifyingKey";
  const verifyingKeys = instruction?.verifying_keys;
  if (
    !isPlainDataObject(verifyingKeys) ||
    !isPlainDataObject(verifyingKeys[variant]) ||
    Object.keys(verifyingKeys).length !== 1
  ) {
    fail(
      UNSUPPORTED_INSTRUCTION,
      `${TEXT_VERIFYING_KEY_TRANSACTION}payload${TEXT_MUST_CONTAIN_2}exactly one ${variant} ${TEXT_INSTRUCTION}`,
    );
  }
  return verifyingKeys[variant];
}

function normalizeSignature(signature, expectedAlgorithm) {
  const maxBytes = connectSignatureLength(expectedAlgorithm);
  if (
    Buffer.isBuffer(signature) ||
    ArrayBuffer.isView(signature) ||
    signature instanceof ArrayBuffer
  ) {
    return bytes(signature, FIELD_SIGNATURE, { maxBytes });
  }
  signature = snapshotAllowedFields(signature, SIGNATURE_FIELDS, FIELD_SIGNATURE);
  if (signature.algorithm !== undefined && signature.alg !== undefined) {
    fail(INVALID_INPUT, "signature must not provide both algorithm and alg");
  }
  const byteAliases = [FIELD_SIGNATURE, "bytes", "payload"].filter(
    (field) => signature[field] !== undefined,
  );
  if (byteAliases.length !== 1) {
    fail(
      INVALID_INPUT,
      "signature must provide exactly one of signature, bytes, or payload",
    );
  }
  const algorithm = signature.algorithm ?? signature.alg ?? expectedAlgorithm;
  if (algorithm !== expectedAlgorithm) {
    fail(UNSUPPORTED_ALGORITHM, "signature algorithm must match the transaction authority");
  }
  return bytes(
    signature.signature ?? signature.bytes ?? signature.payload,
    "signature.signature",
    { hex: true, maxBytes },
  );
}

function signatureArchive(signature) {
  return field(constVecBytes(signature));
}

// The fourth and last field is the authority witness (specs/account_id_commitment.md
// section 5.2). Callers pass only a witness that binds the payload authority.
function bareSignedTransaction(payload, signature, witness) {
  return struct([
    signatureArchive(signature),
    payload,
    Buffer.of(0),
    encodeAuthorityWitness(witness, { layout: getNoritoWireLayout() }),
  ]);
}

function transactionHashFromPayload(payload) {
  return irohaHash(Buffer.concat([enumTag(0), field(payload)]));
}

/**
 * Build one canonical transparent `Transfer::Asset` transaction payload.
 *
 * The returned bare adaptive-Norito bytes are the bytes hashed and presented
 * to the single-key account controller. Delegated and multisig transfers
 * are intentionally outside this narrow browser surface.
 *
 * @param {object} input
 * @param {{layout?: "current" | "dense"}} [options] Explicit bare archive layout; current compact by default.
 * @returns {Buffer}
 */
export function buildBrowserTransferPayload(input, options = {}) {
  return withBrowserWireOptions(options, false, () => buildTransferPayloadWithLayout(input));
}

function buildTransferPayloadWithLayout(input) {
  const normalized = normalizeTransferInput(input);
  const payload = encodeTransferPayload(normalized);
  validateTransactionPayload(
    payload,
    normalized.authority.literal,
    normalized.networkId,
    normalized.authority.discriminant,
  );
  return payload;
}

/**
 * Build a canonical browser-safe transaction payload containing only current
 * explicitly supported native instructions. No private key is accepted or
 * retained; the returned payload is intended for a local/external signer.
 *
 * @param {object} input
 * @returns {Buffer}
 */
export function buildBrowserInstructionTransactionPayload(input) {
  const normalized = normalizeInstructionTransactionInput(input);
  const payload = encodeInstructionTransactionPayload(normalized);
  validateInstructionTransactionPayload(
    payload,
    normalized.authority.literal,
    normalized.networkId,
    normalized.authority.discriminant,
    normalized.authority.inspection,
  );
  return payload;
}

/**
 * Build one canonical transaction payload containing exactly one verifying-key
 * registry instruction. This narrow builder is useful for offline signing and
 * for independently checking server-produced drafts.
 *
 * @param {object} input
 * @param {"register" | "update"} operation
 * @returns {Buffer}
 */
export function buildBrowserVerifyingKeyTransactionPayload(input, operation) {
  const normalized = normalizeInstructionTransactionInput(input);
  if (normalized.instructions.length !== 1) {
    fail(
      UNSUPPORTED_INSTRUCTION,
      (TEXT_VERIFYING_KEY_TRANSACTION + "must contain exactly one " + TEXT_INSTRUCTION),
    );
  }
  const payload = encodeInstructionTransactionPayload(normalized);
  decodeCanonicalVerifyingKeyTransactionPayload(payload, {
    expectedNetworkId: input.networkId,
    expectedAuthority: normalized.authority.literal,
    networkPrefix: normalized.authority.discriminant,
    operation,
  });
  return payload;
}

/**
 * Build a canonical ordered `Executable::Batch` payload containing native
 * instructions and/or deployed-contract calls.
 *
 * @param {object} input
 * @returns {Buffer}
 */
export function buildBrowserExecutableBatchPayload(input) {
  const normalized = normalizeExecutableBatchTransactionInput(input);
  const payload = encodeExecutableBatchTransactionPayload(normalized);
  validateInstructionTransactionPayload(
    payload,
    normalized.authority.literal,
    normalized.networkId,
    normalized.authority.discriminant,
  );
  return payload;
}

/**
 * Return the marked Iroha Blake2b-256 prehash for exact bare transaction bytes.
 * Layout is explicit for resource checks; hashing does not perform typed admission.
 * @param {ArrayBufferView | ArrayBuffer | Buffer} payloadBytes
 * @param {number} networkPrefix
 * @param {{layout?: "current" | "dense"}} [options]
 * @returns {string}
 */
export function browserTransactionPayloadHashHex(payloadBytes, networkPrefix, options = {}) {
  return withBrowserWireOptions(options, false, () => transactionPayloadHashHexWithLayout(payloadBytes, networkPrefix));
}

/**
 * Compute the external entrypoint ID directly from an unsigned transaction
 * payload. Callers must separately validate the payload and prove execution.
 * This is never the digest to present for a controller signature.
 * @param {ArrayBufferView | ArrayBuffer | Buffer} payloadBytes
 * @param {number} networkPrefix
 * @param {{layout?: "current" | "dense"}} [options]
 * @returns {string}
 */
export function browserTransactionIntentHashHex(payloadBytes, networkPrefix, options = {}) {
  return withBrowserWireOptions(options, false, () => {
    const payload = bytes(payloadBytes, "payloadBytes", { maxBytes: MAX_EXECUTION_PAYLOAD_BYTES });
    assertTransactionPayloadByteBound(payload, networkPrefix);
    return transactionHashFromPayload(payload).toString(HEX_ENCODING);
  });
}

function transactionPayloadHashHexWithLayout(payloadBytes, networkPrefix) {
  const payload = bytes(payloadBytes, "payloadBytes", {
    maxBytes: MAX_EXECUTION_PAYLOAD_BYTES,
  });
  assertTransactionPayloadByteBound(payload, networkPrefix);
  return irohaHash(payload).toString(HEX_ENCODING);
}

/**
 * Snapshot and validate one exact canonical Transfer::Asset signable.
 *
 * This is intended for wallet and hardware-signer trust boundaries: the
 * returned buffers are detached copies, the payload hash is recomputed, and
 * the application-pinned nominal NetworkId and both the asserted and optional
 * expected authority/public key are bound to the payload.
 *
 * @param {object} signable
 * @param {{networkId?: import("./networkId.js").NetworkId | null, authority?: string | null, signingPublicKey?: ArrayBufferView | ArrayBuffer | Buffer | string | null}} constraints
 * @param {{layout?: "current" | "dense"}} [options] Declared bare payload layout.
 * @returns {{networkId: import("./networkId.js").NetworkId, payloadBytes: Buffer, payloadHashHex: string, authority: string, signingPublicKey: Buffer, signatureAlgorithm: string}}
 */
export function validateBrowserTransferSignable(signable, constraints = {}, options = {}) {
  return withBrowserWireOptions(options, false, () => validateBrowserTransactionSignable(
    signable,
    constraints,
    validateTransactionPayload,
  ));
}

function validateBrowserTransactionSignable(
  signable,
  constraints,
  validatePayload,
) {
  signable = snapshotAllowedFields(signable, SIGNABLE_FIELDS, "signable");
  constraints = snapshotAllowedFields(
    constraints,
    SIGNABLE_CONSTRAINT_FIELDS,
    "signable constraints",
  );
  const payload = bytes(signable.payloadBytes, SIGNABLE_PAYLOAD_BYTES_CONTEXT, {
    maxBytes: MAX_EXECUTION_PAYLOAD_BYTES,
  });
  const expectedNetworkId = exactNetworkId(
    signable.networkId,
    SIGNABLE_NETWORK_ID_CONTEXT,
  );
  const authorityLiteral = exactString(signable.authority, TEXT_SIGNABLE_AUTHORITY, {
    maxBytes: 32 * 1024,
  });
  const authority = validatePayload(
    payload,
    authorityLiteral,
    expectedNetworkId,
    signable.networkPrefix,
    signable,
  );
  if (signable.signatureAlgorithm !== undefined && signable.signatureAlgorithm !== authority.algorithm) {
    fail(UNSUPPORTED_ALGORITHM, SIGNABLE_ALGORITHM_MESSAGE);
  }
  const payloadHashHex = irohaHash(payload).toString(HEX_ENCODING);
  const assertedPayloadHashHex = exactHashHex(
    signable.payloadHashHex,
    SIGNABLE_PAYLOAD_HASH_CONTEXT,
  );
  if (assertedPayloadHashHex !== payloadHashHex) {
    fail(PAYLOAD_HASH_MISMATCH, SIGNABLE_PAYLOAD_HASH_MISMATCH_MESSAGE);
  }
  const signingPublicKey = bytes(
    signable.signingPublicKey,
    SIGNABLE_PUBLIC_KEY_CONTEXT,
    { hex: true, maxBytes: MAX_ACCOUNT_PUBLIC_KEY_BYTES },
  );
  if (!keyBindsAccount(authority, signingPublicKey)) {
    fail(
      AUTHORITY_MISMATCH,
      SIGNABLE_CONTROLLER_MISMATCH_MESSAGE,
    );
  }
  if (constraints.networkId !== undefined && constraints.networkId !== null) {
    requireExpectedNetworkId(
      expectedNetworkId,
      exactNetworkId(
        constraints.networkId,
        "signable constraints.networkId",
      ),
      SIGNABLE_NETWORK_ID_CONTEXT,
    );
  }
  if (constraints.networkPrefix !== undefined &&
      normalizeNetworkPrefix(constraints.networkPrefix, "signable constraints.networkPrefix") !== signable.networkPrefix) {
    fail(INVALID_ACCOUNT, "signable networkPrefix does not match the selected network");
  }
  if (constraints.authority !== undefined && constraints.authority !== null) {
    const expectedAuthority = accountInfo(
      constraints.authority,
      "signable constraints.authority",
      signable.networkPrefix,
      authority.inspection,
    );
    if (expectedAuthority.literal !== authorityLiteral) {
      fail(
        AUTHORITY_MISMATCH,
        APPROVED_AUTHORITY_MISMATCH_MESSAGE,
      );
    }
  }
  if (
    constraints.signingPublicKey !== undefined &&
    constraints.signingPublicKey !== null
  ) {
    const expectedPublicKey = bytes(
      constraints.signingPublicKey,
      "signable constraints.signingPublicKey",
      { hex: true, maxBytes: MAX_ACCOUNT_PUBLIC_KEY_BYTES },
    );
    if (!expectedPublicKey.equals(signingPublicKey)) {
      fail(
        AUTHORITY_MISMATCH,
        APPROVED_SIGNER_MISMATCH_MESSAGE,
      );
    }
  }
  return Object.freeze({
    networkId: signable.networkId,
    networkPrefix: signable.networkPrefix,
    payloadBytes: payload,
    payloadHashHex,
    authority: authorityLiteral,
    signingPublicKey,
    signatureAlgorithm: authority.algorithm,
    ...authority.inspection,
  });
}

/** Snapshot and validate a smart-contract deployment transaction signable. */
export function validateBrowserInstructionTransactionSignable(
  signable,
  constraints = {},
) {
  return validateBrowserTransactionSignable(
    signable,
    constraints,
    validateInstructionTransactionPayload,
  );
}

/**
 * Verify and finalize an externally signed transparent transfer.
 * Dense requires `{layout: "dense", format: "bare"}` and returns an offline
 * archive, because no governed headerless transaction version selects dense.
 *
 * @param {object} signable
 * @param {object | ArrayBufferView | ArrayBuffer | Buffer} signature
 * @param {ArrayBufferView | ArrayBuffer | Buffer | string} signingPublicKey
 * @param {{layout?: "current" | "dense", format?: "versioned" | "bare"}} [options]
 * @returns {{signedTransaction: Buffer, hash: Buffer, hashHex: string}}
 */
export function finalizeBrowserSignedTransaction(
  signable,
  signature,
  signingPublicKey,
  options = {},
) {
  return withBrowserWireOptions(options, true, (format) => finalizeBrowserTransaction(
    signable,
    signature,
    signingPublicKey,
    validateTransactionPayload,
    format,
  ));
}

function finalizeBrowserTransaction(
  signable,
  signature,
  signingPublicKey,
  validatePayload,
  format = "versioned",
) {
  signable = snapshotAllowedFields(signable, SIGNABLE_FIELDS, "signable");
  const payload = bytes(signable.payloadBytes, SIGNABLE_PAYLOAD_BYTES_CONTEXT, {
    maxBytes: MAX_EXECUTION_PAYLOAD_BYTES,
  });
  const expectedNetworkId = exactNetworkId(
    signable.networkId,
    SIGNABLE_NETWORK_ID_CONTEXT,
  );
  const authority = validatePayload(
    payload,
    exactString(signable.authority, TEXT_SIGNABLE_AUTHORITY, { maxBytes: 32 * 1024 }),
    expectedNetworkId,
    signable.networkPrefix,
    signable,
  );
  if (signable.signatureAlgorithm !== undefined && signable.signatureAlgorithm !== authority.algorithm) {
    fail(UNSUPPORTED_ALGORITHM, SIGNABLE_ALGORITHM_MESSAGE);
  }
  const publicKey = bytes(signingPublicKey, FIELD_SIGNING_PUBLIC_KEY, {
    hex: true,
    maxBytes: MAX_ACCOUNT_PUBLIC_KEY_BYTES,
  });
  if (signable.signingPublicKey != null) {
    const assertedPublicKey = bytes(
      signable.signingPublicKey,
      SIGNABLE_PUBLIC_KEY_CONTEXT,
      { hex: true, maxBytes: MAX_ACCOUNT_PUBLIC_KEY_BYTES },
    );
    if (!assertedPublicKey.equals(publicKey)) {
      fail(
        AUTHORITY_MISMATCH,
        PUBLIC_KEY_ARGUMENT_MISMATCH_MESSAGE,
      );
    }
  }
  const witness = singleAuthorityWitness(authority.algorithm, publicKey);
  try {
    checkAuthorityWitnessStructure(witness);
  } catch (error) {
    if (error instanceof AuthorityWitnessError) fail(INVALID_PUBLIC_KEY, error.message);
    throw error;
  }
  if (!keyBindsAccount(authority, publicKey)) {
    fail(AUTHORITY_MISMATCH, ARGUMENT_CONTROLLER_MISMATCH_MESSAGE);
  }
  const payloadHash = irohaHash(payload);
  if (signable.payloadHashHex !== undefined) {
    const asserted = exactHashHex(signable.payloadHashHex, SIGNABLE_PAYLOAD_HASH_CONTEXT);
    if (asserted !== payloadHash.toString(HEX_ENCODING)) {
      fail(PAYLOAD_HASH_MISMATCH, SIGNABLE_PAYLOAD_HASH_MISMATCH_MESSAGE);
    }
  }
  const signatureBytes = normalizeSignature(signature, authority.algorithm);
  if (signatureBytes.length !== connectSignatureLength(authority.algorithm)) {
    fail(INVALID_SIGNATURE, "signature length does not match the authority algorithm");
  }
  let verified = false;
  try {
    verified = verifyConnectSignature(connectSignatureTag(authority.algorithm), signatureBytes, payloadHash, publicKey);
  } catch {
    verified = false;
  }
  if (!verified) {
    fail(INVALID_SIGNATURE, SIGNATURE_VERIFY_MESSAGE);
  }
  const bare = bareSignedTransaction(payload, signatureBytes, witness);
  const signedTransaction = format === "bare" ? bare : Buffer.concat([Buffer.of(1), bare]);
  const hash = transactionHashFromPayload(payload);
  return {
    signedTransaction,
    hash,
    hashHex: hash.toString(HEX_ENCODING),
  };
}

/** Verify and finalize an externally signed deployment-instruction transaction. */
export function finalizeBrowserInstructionTransaction(
  signable,
  signature,
  signingPublicKey,
) {
  return finalizeBrowserTransaction(
    signable,
    signature,
    signingPublicKey,
    validateInstructionTransactionPayload,
  );
}

/** Validate an externally signed mixed executable-batch payload. */
export function validateBrowserExecutableBatchSignable(
  signable,
  constraints = {},
) {
  return validateBrowserInstructionTransactionSignable(signable, constraints);
}

/** Verify and finalize an externally signed mixed executable-batch payload. */
export function finalizeBrowserExecutableBatchTransaction(
  signable,
  signature,
  signingPublicKey,
) {
  return finalizeBrowserInstructionTransaction(
    signable,
    signature,
    signingPublicKey,
  );
}

/**
 * Read the signed envelope before interpreting its payload under a specific admission policy.
 * The authority witness is decoded and checked for its variant and structure
 * (steps W2 and W3); callers check that it binds the payload authority (W4)
 * once the payload names it.
 * @param {ArrayBufferView | ArrayBuffer | Buffer} signedTransaction
 * @returns {{payload: Buffer, signatureLength: number, witness: object}}
 */
function signedTransactionParts(signedTransaction, format = "versioned") {
  const versioned = bytes(signedTransaction, "signedTransaction", {
    maxBytes: MAX_EXECUTION_SIGNED_TRANSACTION_BYTES,
  });
  if (
    versioned.length < 2 ||
    versioned.length > MAX_EXECUTION_SIGNED_TRANSACTION_BYTES ||
    (format === "versioned" && versioned[0] !== 1)
  ) {
    fail(
      MALFORMED_SIGNED_TRANSACTION,
      format === "bare"
        ? "signedTransaction must be a non-empty exact bare SignedTransaction archive"
        : "signedTransaction must be non-empty exact version-1 SignedTransaction bytes",
    );
  }
  const bare = format === "bare" ? versioned : versioned.subarray(1);
  const reader = new Reader(bare, "signed transaction");
  const signatureValue = new Reader(reader.readField(FIELD_SIGNATURE), "signed transaction.signature");
  const rawSignature = validateConstVecBytes(
    signatureValue.readField("payload"),
    "signed transaction.signature.payload",
    MAX_ACCOUNT_SIGNATURE_BYTES,
  );
  signatureValue.assertEof();
  const payload = reader.readField("payload");
  const multisig = reader.readField("multisigSignatures");
  const witnessBytes = reader.readField("authorityWitness");
  reader.assertEof();
  if (
    !multisig.equals(Buffer.of(0)) ||
    payload.length === 0 ||
    payload.length > MAX_EXECUTION_PAYLOAD_BYTES
  ) {
    fail(
      MALFORMED_SIGNED_TRANSACTION,
      "signedTransaction is not a supported single-signature external transaction",
    );
  }
  let witness;
  try {
    witness = decodeAuthorityWitness(witnessBytes, {
      layout: getNoritoWireLayout(),
      context: "signed transaction.authorityWitness",
    });
    // This codec admits single-key authorities only, so a multisig witness
    // never matches the authority's class (step W2).
    if (witness.kind !== "single") {
      fail(MALFORMED_SIGNED_TRANSACTION, "signed transaction authority witness must be a single key");
    }
    checkAuthorityWitnessStructure(witness);
  } catch (error) {
    if (error instanceof AuthorityWitnessError) {
      fail(MALFORMED_SIGNED_TRANSACTION, error.message);
    }
    throw error;
  }
  return { payload, signatureLength: rawSignature.length, witness };
}

// Step W4. The ID commits to both the algorithm and the key bytes.
function requireSignedTransactionController({ signatureLength, witness }, authority) {
  if (witness.algorithm !== authority.algorithm || !keyBindsAccount(authority, witness.publicKey)) {
    fail(AUTHORITY_MISMATCH, "signed transaction authority witness does not bind its authority");
  }
  if (signatureLength !== connectSignatureLength(authority.algorithm)) {
    fail(MALFORMED_SIGNED_TRANSACTION, "signed transaction signature length does not match its controller");
  }
}

/** @internal Exact Transfer::Asset hash for the transfer-only Nexus contract. */
export function _browserSignedTransferTransactionHashHex(signedTransaction, networkPrefix) {
  const parts = signedTransactionParts(signedTransaction);
  const { payload } = parts;
  const authority = validateTransactionPayload(payload, null, null, networkPrefix);
  requireSignedTransactionController(parts, authority);
  return transactionHashFromPayload(payload).toString(HEX_ENCODING);
}

/**
 * Compute the intent hash after validating the complete supported transaction.
 * Bare offline archives require explicit format/layout options; version 1 always means current.
 */
export function browserSignedTransactionHashHex(signedTransaction, networkPrefix, options = {}) {
  return withBrowserWireOptions(options, true, (format) => signedTransactionHashHexWithLayout(signedTransaction, networkPrefix, format));
}

function signedTransactionHashHexWithLayout(signedTransaction, networkPrefix, format) {
  const parts = signedTransactionParts(signedTransaction, format);
  const { payload } = parts;
  let transferError;
  let authority;
  try {
    authority = validateTransactionPayload(payload, null, null, networkPrefix);
  } catch (error) {
    transferError = error;
    if (getNoritoWireLayout() === "dense") {
      // TODO(C11): add dense instruction admission when the native codec exposes an explicit layout.
      if (error instanceof BrowserTransactionCodecError && error.code === BOUNDS_EXCEEDED) throw error;
      fail(MALFORMED_SIGNED_TRANSACTION, `dense signedTransaction must be a supported transfer (${error.message})`);
    }
    try {
      authority = validateInstructionTransactionPayload(payload, null, null, networkPrefix, undefined, true);
    } catch (instructionError) {
      const boundsError = [transferError, instructionError].find(
        (error) =>
          error instanceof BrowserTransactionCodecError &&
          error.code === BOUNDS_EXCEEDED,
      );
      if (boundsError !== undefined) {
        throw boundsError;
      }
      fail(
        MALFORMED_SIGNED_TRANSACTION,
        `signedTransaction payload is not a supported transfer, instruction, contract call or batch (${transferError.message}; ${instructionError.message})`,
      );
    }
  }
  requireSignedTransactionController(parts, authority);
  return transactionHashFromPayload(payload).toString(HEX_ENCODING);
}

/** Browser-safe codec implementing the Nexus transaction-codec contract. */
export const browserTransactionCodec = /* @__PURE__ */ Object.freeze({
  buildTransferPayload: buildBrowserTransferPayload,
  buildInstructionPayload: buildBrowserInstructionTransactionPayload,
  buildExecutableBatchPayload: buildBrowserExecutableBatchPayload,
  payloadHashHex: browserTransactionPayloadHashHex,
  finalizeSignedTransaction: finalizeBrowserSignedTransaction,
  finalizeInstructionTransaction: finalizeBrowserInstructionTransaction,
  finalizeExecutableBatchTransaction:
    finalizeBrowserExecutableBatchTransaction,
  validateSignable: validateBrowserTransferSignable,
  validateInstructionSignable: validateBrowserInstructionTransactionSignable,
  validateExecutableBatchSignable: validateBrowserExecutableBatchSignable,
});

export { BrowserTransactionCodecError };
