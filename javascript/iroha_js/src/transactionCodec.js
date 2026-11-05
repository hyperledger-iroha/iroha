import { Buffer } from "buffer";
import {
  BASE58_ALPHABET_TEXT,
  ED25519_ALGORITHM,
  HEX_ENCODING,
  JS_TYPE_BIGINT,
  JS_TYPE_NUMBER,
  JS_TYPE_OBJECT,
  JS_TYPE_STRING,
  UTF8_ENCODING,
} from "./commonLiterals.js";
import { blake3 } from "@noble/hashes/blake3.js";
import { sha256 } from "@noble/hashes/sha2.js";
import { AccountAddress } from "./address.js";
import { blake2b256 } from "./blake2b.js";
import { snapshotBoundedBytes } from "./boundedByteSnapshot.js";
import { assertValidEd25519PublicKey, verifyEd25519Strict as verifyEd25519 } from "./ed25519Strict.js";
import { crc64Xz } from "./crc64Xz.js";
import { parseCanonicalContractAddress } from "./contractAddress.js";
import {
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
const SIGNABLE_ALGORITHM_MESSAGE = "signable.signatureAlgorithm must be ed25519";
const SIGNABLE_NETWORK_ID_CONTEXT = "signable.networkId";
const SIGNABLE_PUBLIC_KEY_CONTEXT = "signable.signingPublicKey";
const PROOF_ATTACHMENT_UNSUPPORTED_MESSAGE = (TEXT_TRANSACTION_PAYLOAD_2 + "proof attachments are not supported by the browser codec");
const APPROVED_SIGNER_MISMATCH_MESSAGE = (TEXT_SIGNABLE_SIGNING_PUBLIC_KEY + TEXT_DOES_NOT_MATCH + "the expected approved signing key");
const SIGNABLE_PAYLOAD_HASH_CONTEXT = "signable.payloadHashHex";
const SIGNABLE_PAYLOAD_BYTES_CONTEXT = "signable.payloadBytes";
const APPROVED_AUTHORITY_MISMATCH_MESSAGE = ("signable.authority " + TEXT_DOES_NOT_MATCH + "the expected approved authority");
const SIGNATURE_VERIFY_MESSAGE = "Ed25519 signature does not verify over the Iroha payload hash";
const SIGNABLE_CONTROLLER_MISMATCH_MESSAGE = (TEXT_SIGNABLE_SIGNING_PUBLIC_KEY + "does not control " + TEXT_SIGNABLE_AUTHORITY);
const PUBLIC_KEY_ARGUMENT_MISMATCH_MESSAGE = (TEXT_SIGNABLE_SIGNING_PUBLIC_KEY + TEXT_DOES_NOT_MATCH + "signingPublicKey");
const ARGUMENT_CONTROLLER_MISMATCH_MESSAGE = ("signingPublicKey does not control " + TEXT_SIGNABLE_AUTHORITY);
const SIGNABLE_PUBLIC_KEY_LENGTH_MESSAGE = (TEXT_SIGNABLE_SIGNING_PUBLIC_KEY + TEXT_MUST_BE_EXACTLY_32_BYTES);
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
const MAX_EXECUTION_SIGNED_TRANSACTION_BYTES = MAX_EXECUTION_PAYLOAD_BYTES + 4096;
const LARGE_EXECUTION_WIRE_IDS = new Set([
  "iroha.instruction.v1::game::SettleGameSessionV1",
  "iroha.instruction.v1::game::VerifyExecutionProofV1",
]);
const MAX_VERIFYING_KEY_DRAFT_PAYLOAD_BYTES = 16 * 1024 * 1024;
const MAX_VERIFYING_KEY_DRAFT_INSTRUCTION_FIELDS = 256;
const MAX_SIGNED_TRANSACTION_BYTES = MAX_PAYLOAD_BYTES + 4096;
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
// Actual Rust-generated vectors: test/fixtures/institutional_payment_native_vectors_v1.json.
// These are the advertised inner instruction frames, not the outer InstructionBox frame.
const INSTITUTIONAL_FRAME_SCHEMAS = new Map([
  ["iroha.institutional_fee.propose_payment.v1", "bac4918af6018533165f85d990f68297"],
  ["iroha.institutional_fee.approve_payment.v1", "0e4cc77460bf8b17ac4d628b9bdf5651"],
  ["iroha.institutional_fee.cancel_payment.v1", "445dae1f49cbf9774cdc73d5c8407dbb"],
]);
const SUPPORTED_BROWSER_INSTRUCTION_WIRE_IDS = new Set([
  ...INSTITUTIONAL_FRAME_SCHEMAS.keys(),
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

function accountInfo(value, context, expectedDiscriminant) {
  const literal = exactString(value, context, { maxBytes: 512 });
  let parsed;
  try {
    parsed = AccountAddress.parseEncoded(literal, expectedDiscriminant);
  } catch (error) {
    fail(INVALID_ACCOUNT, `${context} is not a${TEXT_CANONICAL}I105 account: ${error.message}`);
  }
  const discriminant = parsed.chainDiscriminant;
  if (!Number.isInteger(discriminant)) {
    fail(INVALID_ACCOUNT, `${context} does not advertise a chain discriminant`);
  }
  let canonical;
  try {
    canonical = parsed.address.toI105(discriminant);
  } catch (error) {
    fail(INVALID_ACCOUNT, `${context} could not be rendered canonically: ${error.message}`);
  }
  if (canonical !== literal) {
    fail(INVALID_ACCOUNT, `${context} must use its exact${TEXT_CANONICAL}I105 form`);
  }
  const controller = parsed.address.controllerInfo();
  if (
    !controller ||
    controller.tag !== 0 ||
    controller.curve !== 1 ||
    controller.publicKey?.length !== 32
  ) {
    fail(
      UNSUPPORTED_AUTHORITY,
      `${context} must be a single-key Ed25519 I105 account`,
    );
  }
  return {
    literal,
    discriminant,
    publicKey: Buffer.from(controller.publicKey),
  };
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
  const literal = exactString(value, context, { maxBytes: 1024 });
  const separator = literal.indexOf("/");
  if (
    separator <= 0 ||
    separator === literal.length - 1 ||
    literal.lastIndexOf("/") !== separator
  ) {
    fail(
      INVALID_FEE_PAYMENT,
      `${context} must use <canonical-sponsor-account>/<program-name>`,
    );
  }
  const sponsor = accountInfo(
    literal.slice(0, separator),
    `${context}.sponsor`,
    authority.discriminant,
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
  return Buffer.concat([u32(0), field(Buffer.from(value))]);
}

function struct(fields) {
  return Buffer.concat(fields.map(field));
}

function option(value) {
  return value === null ? Buffer.of(0) : Buffer.concat([Buffer.of(1), field(value)]);
}

function vector(values) {
  return Buffer.concat([u64(values.length), ...values.map(field)]);
}

function constVecBytes(bytes) {
  return Buffer.concat([u64(bytes.length), ...Array.from(bytes, (byte) => field(Buffer.of(byte)))]);
}

function accountArchive(info) {
  return Buffer.concat([
    u32(0),
    field(constVecBytes(Buffer.concat([Buffer.of(0), info.publicKey]))),
  ]);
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
  return Buffer.concat(Array.from(bytes.subarray(1, 17), (byte) => field(Buffer.of(byte))));
}

function assetScopeArchive(scope) {
  if (scope === null) {
    return u32(0);
  }
  const match = /^dataspace:(0|[1-9]\d*)$/u.exec(scope);
  if (!match) {
    fail(INVALID_ASSET, ("asset scope must use" + TEXT_CANONICAL + "dataspace:<u64> syntax"));
  }
  const value = normalizeUnsigned(match[1], UINT64_MAX, "asset dataspace scope");
  return Buffer.concat([u32(1), field(field(u64(value)))]);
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
        u32(limit.tag),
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
      u32(0),
      field(struct([chargeLimits, gasLimit])),
    ]);
  }
  const programId = struct([
    accountArchive(feePayment.program.sponsor),
    stringValue(feePayment.program.name),
  ]);
  return Buffer.concat([
    u32(1),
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

function frameCanonicalPayload(payload, schemaHash) {
  return Buffer.concat([
    Buffer.from("NRT0", "ascii"),
    Buffer.of(0, 0),
    schemaHash,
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
  const innerPayload = Buffer.concat([u32(2), field(body)]);
  const innerFrame = frameCanonicalPayload(innerPayload, TRANSFER_SCHEMA_HASH);
  return Buffer.concat([
    field(stringValue(WIRE_ID_IROHA_TRANSFER)),
    field(fieldU64(innerFrame)),
  ]);
}

function normalizeTransactionInputAuthority(input) {
  const networkId = exactNetworkId(input.networkId);
  const networkPrefix = normalizeNetworkPrefix(input.networkPrefix, FIELD_NETWORK_PREFIX);
  const authority = accountInfo(input.authority, FIELD_AUTHORITY, networkPrefix);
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
  return { feePayment, metadata, creationTimeMs, ttlMs, nonce };
}

function encodeCanonicalInstructionBox(instruction, context, networkPrefix) {
  try {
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
    { maxBytes: 1024 },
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
    Buffer.concat([u32(0), field(vector([instruction]))]),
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
    encodeCanonicalInstructionBox(instruction, `instructions[${index}]`, authority.discriminant),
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
  const variant = reader.readU32("variant");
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

function validateConstVecBytes(payload, context, expectedLength) {
  const reader = new Reader(payload, context);
  const count = reader.readU64("count");
  if (count !== BigInt(expectedLength)) {
    fail(MALFORMED_PAYLOAD, `${context}${TEXT_MUST_CONTAIN}${expectedLength} bytes`);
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

function validateAccountArchive(payload, context) {
  const reader = new Reader(payload, context);
  if (reader.readU32("controllerTag") !== 0) {
    fail(UNSUPPORTED_AUTHORITY, `${context} must use a single-key controller`);
  }
  const controller = validateConstVecBytes(
    reader.readField("controller"),
    `${context}.controller`,
    33,
  );
  reader.assertEof();
  if (controller[0] !== 0) {
    fail(UNSUPPORTED_ALGORITHM, `${context} must use Ed25519 algorithm tag 0`);
  }
  const publicKey = controller.subarray(1);
  // Same acceptance set as Iroha's Ed25519 key admission (canonical, prime-order,
  // not small-order), in pure JavaScript so browsers can admit signed originals.
  try {
    assertValidEd25519PublicKey(publicKey);
  } catch (error) {
    fail(INVALID_PUBLIC_KEY, `${context} contains an invalid Ed25519 key: ${error.message}`);
  }
  return Buffer.from(publicKey);
}

function validateFixedByteArchive(payload, length, context) {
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
  const tag = reader.readU32("tag");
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
  const count = reader.readU64("count");
  if (count > BigInt(Object.keys(FEE_CHARGE_KIND_TAG).length)) {
    fail(MALFORMED_PAYLOAD, `${context} contains too many charge limits`);
  }
  let previousTag = -1;
  for (let index = 0; index < Number(count); index += 1) {
    const entry = new Reader(
      reader.readField(`item[${index}]`),
      `${context}[${index}]`,
    );
    const kind = entry.readField("kind");
    if (kind.length !== 4) {
      fail(MALFORMED_PAYLOAD, `${context}[${index}].kind must be a u32 tag`);
    }
    const tag = kind.readUInt32LE(0);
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
  const tag = reader.readU32("payer");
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

function validateFrame(frame, context, schemaHash = TRANSFER_SCHEMA_HASH) {
  if (frame.length < 40 || !frame.subarray(0, 4).equals(Buffer.from("NRT0", "ascii"))) {
    fail(MALFORMED_PAYLOAD, `${context} is not an NRT0 frame`);
  }
  const reader = new Reader(frame, context, false);
  reader.readBytes(4, "magic");
  if (reader.readU8("major") !== 0 || reader.readU8("minor") !== 0) {
    fail(MALFORMED_PAYLOAD, `${context} uses an unsupported NRT0 version`);
  }
  if (!reader.readBytes(16, "schemaHash").equals(schemaHash)) {
    fail(MALFORMED_PAYLOAD, `${context} has the wrong instruction schema hash`);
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
  if (executable.readU32("variant") !== 0) {
    fail(UNSUPPORTED_EXECUTABLE, `${context} must use Executable::Instructions`);
  }
  const instructions = new Reader(executable.readField(FIELD_INSTRUCTIONS), `${context}.instructions`);
  if (instructions.readU64("count") !== 1n) {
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
  const frameContainer = new Reader(
    instruction.readField("frameContainer"),
    `${context}${TEXT_INSTRUCTIONS}0].frameContainer`,
    false,
  );
  const frame = frameContainer.readField("frame");
  frameContainer.assertEof();
  instruction.assertEof();
  instructions.assertEof();
  executable.assertEof();
  const transferPayload = validateFrame(frame, `${context}${TEXT_INSTRUCTIONS}0].frame`);
  const transfer = new Reader(transferPayload, `${context}.transfer`);
  if (transfer.readU32("variant") !== 2) {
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

// Read only the advertised compact-length native institutional layout. This
// validates retained originals; it neither constructs an instruction nor admits
// a quote, policy selection, financial effect or a member-signed cancellation.
function institutionalScalar(payload, length, context) {
  if (payload.length !== length) fail(MALFORMED_INSTRUCTION, `${context} has an invalid fixed width`);
  return length === 1 ? BigInt(payload[0]) : length === 2 ? BigInt(payload.readUInt16LE()) : payload.readBigUInt64LE();
}

function institutionalHash(payload, context, marked = true) {
  if (payload.length !== 32 || payload.every((byte) => byte === 0) || (marked && (payload[31] & 1) === 0)) {
    fail(MALFORMED_INSTRUCTION, `${context} must be an exact nonzero${marked ? " Iroha" : ""} hash`);
  }
  return payload;
}

function institutionalDefinition(payload, context) {
  const reader = new Reader(payload, context);
  const id = institutionalHash(reader.readField("hash"), context, false);
  reader.assertEof();
  return id;
}

function institutionalVector(payload, context, visit) {
  const reader = new Reader(payload, context);
  const count = reader.readU64("count");
  if (count > BigInt(payload.length - reader.offset)) fail(BOUNDS_EXCEEDED, `${context} exceeds its source geometry`);
  for (let index = 0; index < Number(count); index += 1) visit(reader.readField(`item[${index}]`), index);
  reader.assertEof();
  return Number(count);
}

function institutionalExpectation(payload, context) {
  const reader = new Reader(payload, context);
  let previousWire = null;
  institutionalVector(reader.readField("bindings"), `${context}.bindings`, (item) => {
    const binding = new Reader(item, `${context}.binding`);
    const wire = validateStringArchive(binding.readField("wireId"), `${context}.wireId`, { maxBytes: 256 });
    const wireBytes = Buffer.from(exactString(wire, `${context}.wireId`, { maxBytes: 256 }), UTF8_ENCODING);
    if (previousWire !== null && Buffer.compare(previousWire, wireBytes) >= 0) fail(MALFORMED_INSTRUCTION, `${context} bindings must be strictly ordered`);
    previousWire = wireBytes;
    institutionalDefinition(binding.readField("interface"), `${context}.interface`);
    institutionalDefinition(binding.readField("implementation"), `${context}.implementation`);
    binding.assertEof();
  });
  for (const field of ["services_profile", "kernel", "commitment_profile"]) {
    institutionalDefinition(reader.readField(field), `${context}.${field}`);
  }
  let previousDefinition = null;
  institutionalVector(reader.readField("definitions"), `${context}.definitions`, (item) => {
    const id = institutionalDefinition(item, `${context}.definition`);
    if (previousDefinition !== null && Buffer.compare(previousDefinition, id) >= 0) fail(MALFORMED_INSTRUCTION, `${context} definitions must be strictly ordered`);
    previousDefinition = id;
  });
  if (institutionalScalar(reader.readField("exact_bindings"), 1, context) > 1n) fail(MALFORMED_INSTRUCTION, `${context} exact_bindings must be boolean`);
  reader.assertEof();
}

function institutionalAccount(payload, context, requireMultisig = false) {
  const reader = new Reader(payload, context);
  const tag = reader.readU32("controllerTag");
  if (tag === 0) {
    if (requireMultisig) fail(UNSUPPORTED_AUTHORITY, `${context} requires a multisig controller`);
    validateAccountArchive(payload, context);
    return payload;
  }
  if (tag !== 1) fail(UNSUPPORTED_AUTHORITY, `${context} has an unknown controller`);
  const policy = new Reader(reader.readField("policy"), `${context}.policy`);
  reader.assertEof();
  const version = institutionalScalar(policy.readField("version"), 1, context);
  const threshold = institutionalScalar(policy.readField("threshold"), 2, context);
  let totalWeight = 0n;
  let previous = null;
  const count = institutionalVector(policy.readField("members"), `${context}.members`, (item) => {
    const member = new Reader(item, `${context}.member`);
    const key = validateConstVecBytes(member.readField("publicKey"), `${context}.publicKey`, 33);
    if (key[0] !== 0) fail(UNSUPPORTED_ALGORITHM, `${context} requires Ed25519 members`);
    try { assertValidEd25519PublicKey(key.subarray(1)); }
    catch (error) { fail(INVALID_PUBLIC_KEY, `${context} contains an invalid member key: ${error.message}`); }
    if (previous !== null && Buffer.compare(previous, key) >= 0) fail(MALFORMED_INSTRUCTION, `${context} members must be unique and ordered`);
    previous = key;
    const weight = institutionalScalar(member.readField("weight"), 2, context);
    if (weight === 0n) fail(MALFORMED_INSTRUCTION, `${context} member weight must be positive`);
    totalWeight += weight;
    member.assertEof();
  });
  policy.assertEof();
  if (version !== 1n || count === 0 || count > 65535 || threshold === 0n || threshold > totalWeight) {
    fail(MALFORMED_INSTRUCTION, `${context} has an invalid multisig policy`);
  }
  return payload;
}

function institutionalAsset(payload, context) {
  const reader = new Reader(payload, context);
  const owner = institutionalAccount(reader.readField("owner"), `${context}.owner`);
  const definition = validateFixedByteArchive(reader.readField("definition"), 16, `${context}.definition`);
  // AssetDefinitionId::from_uuid_bytes is enforced by native canonical decoding.
  if ((definition[6] >> 4) !== 4 || (definition[8] & 0xc0) !== 0x80) {
    fail(MALFORMED_INSTRUCTION, `${context}.definition must contain canonical UUIDv4 bytes`);
  }
  validateScopeArchive(reader.readField("scope"), `${context}.scope`);
  reader.assertEof();
  return { owner, definition };
}

function validateInstitutionalInstructionFrame(frame, wireId, context, expectedNetworkId) {
  const payload = validateFrame(frame, context, Buffer.from(INSTITUTIONAL_FRAME_SCHEMAS.get(wireId), HEX_ENCODING));
  const reader = new Reader(payload, context);
  if (wireId !== "iroha.institutional_fee.propose_payment.v1") {
    institutionalAccount(reader.readField("account_id"), `${context}.account_id`, true);
    institutionalHash(reader.readField("proposal_id"), `${context}.proposal_id`);
    institutionalHash(reader.readField("terms_hash"), `${context}.terms_hash`);
    reader.assertEof();
    return;
  }
  if (reader.readField("proposal_nonce").length !== 32) fail(MALFORMED_INSTRUCTION, `${context} nonce must have 32 bytes`);
  const termsArchive = reader.readField("terms");
  reader.assertEof();
  validateInstitutionalTermsArchive(termsArchive, `${context}.terms`, expectedNetworkId);
}

function validateInstitutionalTermsArchive(termsArchive, context, expectedNetworkId) {
  const terms = new Reader(termsArchive, context);
  if (institutionalScalar(terms.readField("schema_version"), 2, context) !== 1n) fail(MALFORMED_INSTRUCTION, `${context} requires terms schema 1`);
  const network = institutionalHash(terms.readField("network_id"), `${context}.network_id`, false);
  if (expectedNetworkId !== undefined) requireExpectedNetworkId(network, expectedNetworkId, `${context}.network_id`);
  institutionalDefinition(terms.readField("selector_definition_id"), `${context}.selector_definition_id`);
  institutionalHash(terms.readField("selector_hash"), `${context}.selector_hash`);
  institutionalExpectation(terms.readField("execution_expectation"), `${context}.execution_expectation`);
  const payer = institutionalAccount(terms.readField("account_id"), `${context}.account_id`, true);
  institutionalHash(terms.readField("multisig_spec_hash"), `${context}.multisig_spec_hash`);
  const sourceBytes = terms.readField("source_asset_id");
  const source = institutionalAsset(sourceBytes, `${context}.source_asset_id`);
  const destination = institutionalAccount(terms.readField("destination_account_id"), `${context}.destination_account_id`);
  const principal = institutionalScalar(terms.readField("principal_minor_units"), 8, context);
  const feeSource = terms.readField("fee_source_asset_id");
  const feeDestination = institutionalAsset(terms.readField("fee_destination_asset_id"), `${context}.fee_destination_asset_id`);
  institutionalHash(terms.readField("pricing_policy_hash"), `${context}.pricing_policy_hash`);
  const revision = institutionalScalar(terms.readField("pricing_policy_revision"), 8, context);
  const month = institutionalScalar(terms.readField("billing_month_start_ms"), 8, context);
  const fee = institutionalScalar(terms.readField("fee_minor_units"), 8, context);
  const expiry = institutionalScalar(terms.readField("expires_at_ms"), 8, context);
  terms.assertEof();
  if (!source.owner.equals(payer) || !feeSource.equals(sourceBytes) || destination.equals(payer) ||
      feeDestination.owner.equals(payer) || !feeDestination.definition.equals(source.definition) ||
      principal === 0n || fee === 0n || revision === 0n) {
    fail(MALFORMED_INSTRUCTION, `${context} does not bind one exact positive payer-owned payment and fee`);
  }
  const local = new Date(Number(month + 39_600_000n));
  // The native time dependency does not enable large-dates; both month bounds
  // must fit its calendar ending in year 9999, not JavaScript Date's wider range.
  if (!Number.isFinite(local.getTime()) || local.getUTCFullYear() > 9999 || local.getUTCDate() !== 1 || local.getUTCHours() !== 0 ||
      local.getUTCMinutes() !== 0 || local.getUTCSeconds() !== 0 || local.getUTCMilliseconds() !== 0) {
    fail(MALFORMED_INSTRUCTION, `${context} requires a Honiara month boundary`);
  }
  local.setUTCMonth(local.getUTCMonth() + 1);
  if (!Number.isFinite(local.getTime()) || local.getUTCFullYear() > 9999) {
    fail(MALFORMED_INSTRUCTION, `${context} billing month exceeds the native calendar`);
  }
  if (expiry <= month || expiry > BigInt(local.getTime()) - 39_600_000n) fail(MALFORMED_INSTRUCTION, `${context} expires outside its original month`);
}

function validateBrowserInstructionExecutable(payload, context, networkPrefix, expectedNetworkId) {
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
    const frame = frameContainer.readField("frame");
    frameContainer.assertEof();
    instruction.assertEof();
    if (INSTITUTIONAL_FRAME_SCHEMAS.has(wireId)) {
      validateInstitutionalInstructionFrame(frame, wireId, `${context}${TEXT_INSTRUCTIONS}${index}].frame`, expectedNetworkId);
      continue;
    }
    try {
      noritoDecodeInstructionBoxArchive(instructionArchive, networkPrefix);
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

function validateCanonicalInstructionBox(payload, context, networkPrefix, expectedNetworkId) {
  const instruction = new Reader(payload, context);
  const wireId = validateStringArchive(instruction.readField("wireId"), `${context}.wireId`, { maxBytes: 256 });
  if (INSTITUTIONAL_FRAME_SCHEMAS.has(wireId)) {
    const container = new Reader(instruction.readField("frameContainer"), `${context}.frameContainer`, false);
    const frame = container.readField("frame");
    container.assertEof();
    instruction.assertEof();
    validateInstitutionalInstructionFrame(frame, wireId, `${context}.frame`, expectedNetworkId);
    return;
  }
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

function validateExecutableBatch(payload, context, networkPrefix, expectedNetworkId) {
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
        expectedNetworkId,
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
  if (validateOption(payload, 8, context, { nonZero: true }) === null) {
    fail(MALFORMED_PAYLOAD, `${context} is required`);
  }
}

function validateMetadataArchive(payload, context) {
  const reader = new Reader(payload, context);
  const count = reader.readU64("count");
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
    (executable, authorityPublicKey) => {
      const sourceOwner = validateTransferExecutable(
        executable,
        CONTEXT_TRANSACTION_PAYLOAD_EXECUTABLE,
      );
      if (!sourceOwner.equals(authorityPublicKey)) {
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
) {
  normalizeNetworkPrefix(networkPrefix, FIELD_NETWORK_PREFIX);
  return validateTransactionPayloadEnvelope(
    payload,
    authorityLiteral,
    expectedNetworkId,
    networkPrefix,
    assertTransactionPayloadByteBound,
    (executable, _authorityPublicKey, networkId) => {
      if (executable.length < 4) {
        fail(MALFORMED_PAYLOAD, (TEXT_TRANSACTION_PAYLOAD + "executable is truncated"));
      }
      if (executable.readUInt32LE(0) === 4) {
        return validateExecutableBatch(
          executable,
          CONTEXT_TRANSACTION_PAYLOAD_EXECUTABLE,
          networkPrefix,
          networkId,
        );
      }
      validateBrowserInstructionExecutable(
        executable,
        CONTEXT_TRANSACTION_PAYLOAD_EXECUTABLE,
        networkPrefix,
        networkId,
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
) {
  validatePayloadBound(payload, networkPrefix);
  const assertedAuthority =
    authorityLiteral === null
      ? null
      : accountInfo(authorityLiteral, TEXT_SIGNABLE_AUTHORITY, networkPrefix);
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
  const authorityPublicKey = validateAccountArchive(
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
    authorityPublicKey,
    networkId,
  );
  validateRequiredTtlOption(
    reader.readField("ttlMs"),
    (TEXT_TRANSACTION_PAYLOAD + "ttlMs"),
  );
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
  return assertedAuthority ?? { publicKey: authorityPublicKey };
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

// Native-generated originals only. These readers do not encode instructions,
// parse I105 literals, authorize user intent, attest a policy, or grant finality.
const INSTITUTIONAL_ORIGINAL_MAX_BYTES = 256 * 1024;
const INSTITUTIONAL_TERMS_SCHEMA = Buffer.from("681cc81af051cf2aebc3a41225c01062", HEX_ENCODING);
const INSTITUTIONAL_SIGNED_SCHEMA = Buffer.from("7ab5ff9c572efb316deac478f19209c5", HEX_ENCODING);
const INSTITUTIONAL_READ_FIELDS = new Set(["networkId", "networkPrefix", "signingPublicKey", "termsNativeBytes"]);

function institutionalTermsProjection(archive) {
  const reader = new Reader(archive, "institutional terms");
  const fields = Object.fromEntries([
    "schema_version", "network_id", "selector_definition_id", "selector_hash",
    "execution_expectation", "account_id", "multisig_spec_hash", "source_asset_id",
    "destination_account_id", "principal_minor_units", "fee_source_asset_id",
    "fee_destination_asset_id", "pricing_policy_hash", "pricing_policy_revision",
    "billing_month_start_ms", "fee_minor_units", "expires_at_ms",
  ].map((name) => [name, reader.readField(name)]));
  reader.assertEof();
  const decimal = (name) => fields[name].readBigUInt64LE().toString();
  return Object.freeze({
    schemaVersion: fields.schema_version.readUInt16LE(),
    networkIdHex: fields.network_id.toString(HEX_ENCODING),
    selectorDefinitionIdHex: institutionalDefinition(fields.selector_definition_id, "selector definition").toString(HEX_ENCODING),
    selectorHashHex: fields.selector_hash.toString(HEX_ENCODING),
    executionExpectationArchiveHex: fields.execution_expectation.toString(HEX_ENCODING),
    payerAccountArchiveHex: fields.account_id.toString(HEX_ENCODING),
    multisigSpecHashHex: fields.multisig_spec_hash.toString(HEX_ENCODING),
    sourceAssetArchiveHex: fields.source_asset_id.toString(HEX_ENCODING),
    destinationAccountArchiveHex: fields.destination_account_id.toString(HEX_ENCODING),
    principalMinorUnits: decimal("principal_minor_units"),
    feeSourceAssetArchiveHex: fields.fee_source_asset_id.toString(HEX_ENCODING),
    feeDestinationAssetArchiveHex: fields.fee_destination_asset_id.toString(HEX_ENCODING),
    pricingPolicyHashHex: fields.pricing_policy_hash.toString(HEX_ENCODING),
    pricingPolicyRevision: decimal("pricing_policy_revision"),
    billingMonthStartMs: decimal("billing_month_start_ms"),
    feeMinorUnits: decimal("fee_minor_units"),
    expiresAtMs: decimal("expires_at_ms"),
  });
}

function institutionalFeeProjection(archive, authorityArchive) {
  validateFeePaymentArchive(archive, "institutional execution fee");
  const reader = new Reader(archive, "institutional execution fee");
  const tag = reader.readU32("payer");
  const body = new Reader(reader.readField("value"), "institutional execution fee.value");
  reader.assertEof();
  const payer = tag === 0
    ? Object.freeze({ kind: "authority", accountArchiveHex: authorityArchive.toString(HEX_ENCODING) })
    : Object.freeze({ kind: "sponsor", programArchiveHex: body.readField("programId").toString(HEX_ENCODING), programRevision: body.readField("programRevision").readBigUInt64LE().toString() });
  const limits = new Reader(body.readField("chargeLimits"), "institutional execution fee.chargeLimits");
  const count = Number(limits.readU64("count"));
  const chargeLimits = [];
  for (let index = 0; index < count; index += 1) {
    const limit = new Reader(limits.readField(`item[${index}]`), "institutional charge limit");
    const kind = limit.readField("kind").readUInt32LE();
    const asset = validateFixedByteArchive(limit.readField("assetDefinitionId"), 16, "institutional charge asset");
    const numeric = new Reader(limit.readField("maxAmount"), "institutional charge amount");
    const mantissa = new Reader(numeric.readField("mantissa"), "institutional charge mantissa");
    const length = mantissa.readU32("length");
    const digits = twosBytesToBigint(mantissa.readBytes(length, "bytes")).toString();
    const scale = numeric.readField("scale").readUInt32LE();
    mantissa.assertEof(); numeric.assertEof(); limit.assertEof();
    const padded = digits.padStart(scale + 1, "0");
    const maxAmount = scale === 0 ? digits : `${padded.slice(0, -scale)}.${padded.slice(-scale)}`;
    chargeLimits.push(Object.freeze({ kind: kind === 0 ? "nexus" : "pipeline_gas", assetDefinitionUuidHex: asset.toString(HEX_ENCODING), maxAmount }));
  }
  limits.assertEof();
  const gasLimit = validateOption(body.readField("gasLimit"), 8, "institutional gas limit", { nonZero: true });
  body.assertEof();
  return Object.freeze({ payer, chargeLimits: Object.freeze(chargeLimits), gasLimit: gasLimit?.toString() ?? null });
}

/**
 * Read one exact native maker or checker original, binding the binary authority
 * to an independently selected Ed25519 key and NetworkId. Account/asset outputs
 * are canonical binary archives: a caller must separately bind its literal user
 * intent and policy proof. This result alone never authorizes signing.
 * The Propose terms frame is required and must equal the embedded archive.
 */
export function inspectInstitutionalTransactionOriginalV1(payloadBytes, constraints) {
  constraints = snapshotAllowedFields(constraints, INSTITUTIONAL_READ_FIELDS, "institutional original constraints");
  const networkPrefix = normalizeNetworkPrefix(constraints.networkPrefix, FIELD_NETWORK_PREFIX);
  const expectedNetwork = exactNetworkId(constraints.networkId, "institutional expected network");
  const expectedKey = bytes(constraints.signingPublicKey, "institutional expected signer", { hex: true, maxBytes: 32 });
  if (expectedKey.length !== 32) fail(INVALID_PUBLIC_KEY, "institutional expected signer must contain 32 bytes");
  assertValidEd25519PublicKey(expectedKey);
  const payload = bytes(payloadBytes, "institutional original", { maxBytes: INSTITUTIONAL_ORIGINAL_MAX_BYTES });
  assertTransactionPayloadByteBound(payload, networkPrefix);
  const reader = new Reader(payload, "institutional original");
  const network = validateNetworkTransactionDomainArchive(reader.readField("domain"), "institutional original.domain");
  requireExpectedNetworkId(network, expectedNetwork, "institutional original network");
  const authority = reader.readField("authority");
  const actualKey = validateAccountArchive(authority, "institutional original.authority");
  if (!actualKey.equals(expectedKey)) fail(AUTHORITY_MISMATCH, "institutional original signer differs from selected key");
  const created = reader.readField("creationTimeMs");
  if (created.length !== 8) fail(MALFORMED_PAYLOAD, "institutional creation time must be u64");
  const executable = new Reader(reader.readField("executable"), "institutional original.executable");
  if (executable.readU32("variant") !== 0) fail(UNSUPPORTED_EXECUTABLE, "institutional original requires native instructions");
  const instructions = new Reader(executable.readField("instructions"), "institutional original.instructions");
  executable.assertEof();
  if (instructions.readU64("count") !== 1n) fail(UNSUPPORTED_INSTRUCTION, "institutional original requires exactly one instruction");
  const instruction = new Reader(instructions.readField("item[0]"), "institutional original.instruction");
  instructions.assertEof();
  const wireId = validateStringArchive(instruction.readField("wireId"), "institutional original.wireId", { maxBytes: 256 });
  if (wireId !== "iroha.institutional_fee.propose_payment.v1" && wireId !== "iroha.institutional_fee.approve_payment.v1") {
    fail(UNSUPPORTED_INSTRUCTION, "institutional member original requires exact Propose or Approve; cancellation requires its quorum reader");
  }
  const container = new Reader(instruction.readField("frameContainer"), "institutional original.frameContainer", false);
  const frame = container.readField("frame"); container.assertEof(); instruction.assertEof();
  validateInstitutionalInstructionFrame(frame, wireId, "institutional original.instruction", expectedNetwork);
  const body = new Reader(validateFrame(frame, "institutional original.instruction", Buffer.from(INSTITUTIONAL_FRAME_SCHEMAS.get(wireId), HEX_ENCODING)), "institutional original.body");
  let operation;
  if (wireId === "iroha.institutional_fee.propose_payment.v1") {
    const proposalNonce = body.readField("proposal_nonce");
    if (proposalNonce.every((byte) => byte === 0)) fail(MALFORMED_PAYLOAD, "institutional proposal nonce must be nonzero");
    const terms = body.readField("terms"); body.assertEof();
    const nativeTerms = bytes(constraints.termsNativeBytes, "institutional native terms", { maxBytes: INSTITUTIONAL_ORIGINAL_MAX_BYTES });
    const framedTerms = validateFrame(nativeTerms, "institutional native terms", INSTITUTIONAL_TERMS_SCHEMA);
    if (!terms.equals(framedTerms)) fail(MALFORMED_PAYLOAD, "institutional native terms differ from original instruction");
    operation = Object.freeze({ kind: "propose", proposalNonceHex: proposalNonce.toString(HEX_ENCODING), terms: institutionalTermsProjection(terms), termsArchiveHex: terms.toString(HEX_ENCODING), termsHashHex: irohaHash(Buffer.concat([Buffer.from("iroha.institutional_fee.terms.v1\0", UTF8_ENCODING), nativeTerms])).toString(HEX_ENCODING) });
  } else {
    const payer = body.readField("account_id");
    const proposalId = body.readField("proposal_id");
    const termsHash = body.readField("terms_hash");
    body.assertEof();
    const nativeTerms = bytes(constraints.termsNativeBytes, "institutional native terms", { maxBytes: INSTITUTIONAL_ORIGINAL_MAX_BYTES });
    const terms = validateFrame(nativeTerms, "institutional native terms", INSTITUTIONAL_TERMS_SCHEMA);
    validateInstitutionalTermsArchive(terms, "institutional native terms", expectedNetwork);
    const projection = institutionalTermsProjection(terms);
    const calculatedTermsHash = irohaHash(Buffer.concat([Buffer.from("iroha.institutional_fee.terms.v1\0", UTF8_ENCODING), nativeTerms]));
    if (!termsHash.equals(calculatedTermsHash) || payer.toString(HEX_ENCODING) !== projection.payerAccountArchiveHex) {
      fail(MALFORMED_PAYLOAD, "institutional approval differs from retained native terms");
    }
    operation = Object.freeze({ kind: "approve", payerAccountArchiveHex: payer.toString(HEX_ENCODING), proposalIdHex: proposalId.toString(HEX_ENCODING), termsHashHex: termsHash.toString(HEX_ENCODING), terms: projection, termsArchiveHex: terms.toString(HEX_ENCODING) });
  }
  const ttl = validateOption(reader.readField("ttlMs"), 8, "institutional ttl", { nonZero: true });
  const nonce = validateOption(reader.readField("nonce"), 4, "institutional nonce", { nonZero: true });
  if (ttl === null || nonce === null) fail(MALFORMED_PAYLOAD, "institutional original requires nonzero TTL and nonce");
  const creationTimeMs = created.readBigUInt64LE();
  if (creationTimeMs + ttl > UINT64_MAX) fail(MALFORMED_PAYLOAD, "institutional original expiry overflows u64");
  const feeArchive = reader.readField("feePayment");
  const executionFee = institutionalFeeProjection(feeArchive, authority);
  const metadata = validateMetadataArchive(reader.readField("metadata"), "institutional original.metadata");
  if (Object.keys(metadata).length !== 0) fail(UNSUPPORTED_PAYLOAD, "institutional original metadata must be empty");
  if (!reader.readField("attachments").equals(Buffer.of(0))) fail(UNSUPPORTED_PAYLOAD, "institutional original attachments must be absent");
  reader.assertEof();
  return Object.freeze({ payloadBytes: Buffer.from(payload), networkIdHex: network.toString(HEX_ENCODING), authorityAccountArchiveHex: authority.toString(HEX_ENCODING), authorityPublicKeyHex: actualKey.toString(HEX_ENCODING), creationTimeMs: creationTimeMs.toString(), ttlMs: ttl.toString(), expiresAtMs: (creationTimeMs + ttl).toString(), transactionNonce: nonce.toString(), operation, executionFee, feePaymentArchiveHex: feeArchive.toString(HEX_ENCODING), signingMessageHex: irohaHash(payload).toString(HEX_ENCODING), pipelineHashHex: transactionHashFromPayload(payload).toString(HEX_ENCODING) });
}

/**
 * Verify one canonical NRT0 SignedTransaction against the exact retained native
 * payload and independently selected signer. No version-byte or frame fallback;
 * an expired original may be read, but this does not admit fresh signing.
 */
function inspectInstitutionalSignedOriginalWithReader(signedNativeBytes, retainedPayloadBytes, constraints, inspectOriginal) {
  const signed = bytes(signedNativeBytes, "institutional signed original", { maxBytes: INSTITUTIONAL_ORIGINAL_MAX_BYTES });
  const bare = validateFrame(signed, "institutional signed original", INSTITUTIONAL_SIGNED_SCHEMA);
  const reader = new Reader(bare, "institutional signed original");
  const signature = new Reader(reader.readField("signature"), "institutional signed original.signature");
  const signatureBytes = validateConstVecBytes(signature.readField("payload"), "institutional signed original.signature", 64);
  signature.assertEof();
  const payload = reader.readField("payload");
  if (!reader.readField("multisigSignatures").equals(Buffer.of(0))) fail(UNSUPPORTED_PAYLOAD, "institutional signed original requires single member signature");
  reader.assertEof();
  const retained = bytes(retainedPayloadBytes, "institutional retained payload", { maxBytes: INSTITUTIONAL_ORIGINAL_MAX_BYTES });
  if (!payload.equals(retained)) fail(PAYLOAD_HASH_MISMATCH, "institutional signed original differs from retained payload");
  const original = inspectOriginal(payload, constraints);
  let verified = false;
  try { verified = verifyEd25519(irohaHash(payload), signatureBytes, Buffer.from(original.authorityPublicKeyHex, HEX_ENCODING)); } catch { verified = false; }
  if (!verified) fail(INVALID_SIGNATURE, SIGNATURE_VERIFY_MESSAGE);
  return Object.freeze({ ...original, signedNativeBytes: Buffer.from(signed), signatureValid: true });
}

/** Verify only a native maker or approval original; no cancellation fallback. */
export function inspectInstitutionalSignedOriginalV1(signedNativeBytes, retainedPayloadBytes, constraints) {
  return inspectInstitutionalSignedOriginalWithReader(signedNativeBytes, retainedPayloadBytes, constraints, inspectInstitutionalTransactionOriginalV1);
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

function normalizeSignature(signature) {
  if (
    Buffer.isBuffer(signature) ||
    ArrayBuffer.isView(signature) ||
    signature instanceof ArrayBuffer
  ) {
    return bytes(signature, FIELD_SIGNATURE, { maxBytes: 64 });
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
  const algorithm = signature.algorithm ?? signature.alg ?? ED25519_ALGORITHM;
  if (algorithm !== ED25519_ALGORITHM && algorithm !== 0) {
    fail(UNSUPPORTED_ALGORITHM, "only Ed25519 transaction signatures are supported");
  }
  return bytes(
    signature.signature ?? signature.bytes ?? signature.payload,
    "signature.signature",
    { hex: true, maxBytes: 64 },
  );
}

function signatureArchive(signature) {
  return field(constVecBytes(signature));
}

function bareSignedTransaction(payload, signature) {
  return struct([signatureArchive(signature), payload, Buffer.of(0)]);
}

function transactionHashFromPayload(payload) {
  return irohaHash(Buffer.concat([u32(0), field(payload)]));
}

/**
 * Build one canonical transparent `Transfer::Asset` transaction payload.
 *
 * The returned bare adaptive-Norito bytes are the bytes hashed and presented
 * to an external Ed25519 signer. Delegated, multisig, and non-Ed25519 transfers
 * are intentionally outside this narrow browser surface.
 *
 * @param {object} input
 * @returns {Buffer}
 */
export function buildBrowserTransferPayload(input) {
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
 * Return the marked Iroha Blake2b-256 prehash for a transaction payload.
 * @param {ArrayBufferView | ArrayBuffer | Buffer} payloadBytes
 * @returns {string}
 */
export function browserTransactionPayloadHashHex(payloadBytes, networkPrefix) {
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
 * @returns {{networkId: import("./networkId.js").NetworkId, payloadBytes: Buffer, payloadHashHex: string, authority: string, signingPublicKey: Buffer, signatureAlgorithm: ED25519_ALGORITHM}}
 */
export function validateBrowserTransferSignable(signable, constraints = {}) {
  return validateBrowserTransactionSignable(
    signable,
    constraints,
    validateTransactionPayload,
  );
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
  if (
    signable.signatureAlgorithm !== undefined &&
    signable.signatureAlgorithm !== ED25519_ALGORITHM &&
    signable.signatureAlgorithm !== "0" &&
    signable.signatureAlgorithm !== 0
  ) {
    fail(UNSUPPORTED_ALGORITHM, SIGNABLE_ALGORITHM_MESSAGE);
  }
  const payload = bytes(signable.payloadBytes, SIGNABLE_PAYLOAD_BYTES_CONTEXT, {
    maxBytes: MAX_EXECUTION_PAYLOAD_BYTES,
  });
  const expectedNetworkId = exactNetworkId(
    signable.networkId,
    SIGNABLE_NETWORK_ID_CONTEXT,
  );
  const authorityLiteral = exactString(signable.authority, TEXT_SIGNABLE_AUTHORITY, {
    maxBytes: 512,
  });
  const authority = validatePayload(
    payload,
    authorityLiteral,
    expectedNetworkId,
    signable.networkPrefix,
  );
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
    { hex: true, maxBytes: 32 },
  );
  if (signingPublicKey.length !== 32) {
    fail(INVALID_PUBLIC_KEY, SIGNABLE_PUBLIC_KEY_LENGTH_MESSAGE);
  }
  if (!signingPublicKey.equals(authority.publicKey)) {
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
      { hex: true, maxBytes: 32 },
    );
    if (expectedPublicKey.length !== 32 || !expectedPublicKey.equals(signingPublicKey)) {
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
    signatureAlgorithm: ED25519_ALGORITHM,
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
 *
 * @param {object} signable
 * @param {object | ArrayBufferView | ArrayBuffer | Buffer} signature
 * @param {ArrayBufferView | ArrayBuffer | Buffer | string} signingPublicKey
 * @returns {{signedTransaction: Buffer, hash: Buffer, hashHex: string}}
 */
export function finalizeBrowserSignedTransaction(
  signable,
  signature,
  signingPublicKey,
) {
  return finalizeBrowserTransaction(
    signable,
    signature,
    signingPublicKey,
    validateTransactionPayload,
  );
}

function finalizeBrowserTransaction(
  signable,
  signature,
  signingPublicKey,
  validatePayload,
) {
  signable = snapshotAllowedFields(signable, SIGNABLE_FIELDS, "signable");
  if (
    signable.signatureAlgorithm !== undefined &&
    signable.signatureAlgorithm !== ED25519_ALGORITHM &&
    signable.signatureAlgorithm !== 0
  ) {
    fail(UNSUPPORTED_ALGORITHM, SIGNABLE_ALGORITHM_MESSAGE);
  }
  const payload = bytes(signable.payloadBytes, SIGNABLE_PAYLOAD_BYTES_CONTEXT, {
    maxBytes: MAX_EXECUTION_PAYLOAD_BYTES,
  });
  const expectedNetworkId = exactNetworkId(
    signable.networkId,
    SIGNABLE_NETWORK_ID_CONTEXT,
  );
  const authority = validatePayload(
    payload,
    signable.authority,
    expectedNetworkId,
    signable.networkPrefix,
  );
  const publicKey = bytes(signingPublicKey, FIELD_SIGNING_PUBLIC_KEY, {
    hex: true,
    maxBytes: 32,
  });
  if (publicKey.length !== 32) {
    fail(INVALID_PUBLIC_KEY, ("signingPublicKey " + TEXT_MUST_BE_EXACTLY_32_BYTES));
  }
  if (signable.signingPublicKey != null) {
    const assertedPublicKey = bytes(
      signable.signingPublicKey,
      SIGNABLE_PUBLIC_KEY_CONTEXT,
      { hex: true, maxBytes: 32 },
    );
    if (assertedPublicKey.length !== 32 || !assertedPublicKey.equals(publicKey)) {
      fail(
        AUTHORITY_MISMATCH,
        PUBLIC_KEY_ARGUMENT_MISMATCH_MESSAGE,
      );
    }
  }
  if (!publicKey.equals(authority.publicKey)) {
    fail(AUTHORITY_MISMATCH, ARGUMENT_CONTROLLER_MISMATCH_MESSAGE);
  }
  const payloadHash = irohaHash(payload);
  if (signable.payloadHashHex !== undefined) {
    const asserted = exactHashHex(signable.payloadHashHex, SIGNABLE_PAYLOAD_HASH_CONTEXT);
    if (asserted !== payloadHash.toString(HEX_ENCODING)) {
      fail(PAYLOAD_HASH_MISMATCH, SIGNABLE_PAYLOAD_HASH_MISMATCH_MESSAGE);
    }
  }
  const signatureBytes = normalizeSignature(signature);
  if (signatureBytes.length !== 64) {
    fail(INVALID_SIGNATURE, "Ed25519 signature must be exactly 64 bytes");
  }
  let verified = false;
  try {
    verified = verifyEd25519(payloadHash, signatureBytes, publicKey);
  } catch {
    verified = false;
  }
  if (!verified) {
    fail(INVALID_SIGNATURE, SIGNATURE_VERIFY_MESSAGE);
  }
  const bare = bareSignedTransaction(payload, signatureBytes);
  const signedTransaction = Buffer.concat([Buffer.of(1), bare]);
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
 * Compute the canonical pipeline hash of a versioned SignedTransaction's intent.
 * @param {ArrayBufferView | ArrayBuffer | Buffer} signedTransaction
 * @returns {string}
 */
function signedTransactionPayload(signedTransaction) {
  const versioned = bytes(signedTransaction, "signedTransaction", {
    maxBytes: MAX_EXECUTION_SIGNED_TRANSACTION_BYTES,
  });
  if (
    versioned.length < 2 ||
    versioned.length > MAX_EXECUTION_SIGNED_TRANSACTION_BYTES ||
    versioned[0] !== 1
  ) {
    fail(
      MALFORMED_SIGNED_TRANSACTION,
      "signedTransaction must be non-empty exact version-1 SignedTransaction bytes",
    );
  }
  const bare = versioned.subarray(1);
  const reader = new Reader(bare, "signed transaction");
  const signatureValue = new Reader(reader.readField(FIELD_SIGNATURE), "signed transaction.signature");
  const rawSignature = validateConstVecBytes(
    signatureValue.readField("payload"),
    "signed transaction.signature.payload",
    64,
  );
  signatureValue.assertEof();
  const payload = reader.readField("payload");
  const multisig = reader.readField("multisigSignatures");
  reader.assertEof();
  if (
    rawSignature.length !== 64 ||
    !multisig.equals(Buffer.of(0)) ||
    payload.length === 0 ||
    payload.length > MAX_EXECUTION_PAYLOAD_BYTES
  ) {
    fail(
      MALFORMED_SIGNED_TRANSACTION,
      "signedTransaction is not a supported single-signature external transaction",
    );
  }
  return payload;
}

/** @internal Exact Transfer::Asset hash for the transfer-only Nexus contract. */
export function _browserSignedTransferTransactionHashHex(signedTransaction, networkPrefix) {
  const payload = signedTransactionPayload(signedTransaction);
  validateTransactionPayload(payload, null, null, networkPrefix);
  return transactionHashFromPayload(payload).toString(HEX_ENCODING);
}

/** Compute the pipeline hash after validating the complete supported transaction. */
export function browserSignedTransactionHashHex(signedTransaction, networkPrefix) {
  const payload = signedTransactionPayload(signedTransaction);
  let transferError;
  try {
    validateTransactionPayload(payload, null, null, networkPrefix);
  } catch (error) {
    transferError = error;
    try {
      validateInstructionTransactionPayload(payload, null, null, networkPrefix);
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
        `signedTransaction payload is neither a supported transfer nor a supported deployment transaction (${transferError.message}; ${instructionError.message})`,
      );
    }
  }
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

// Append after the institutional original-reader addition in transactionCodec.js.
// These readers retain exact native bytes. They do not derive native wrapper
// occurrence/fingerprints or bind an I105 literal to a binary account archive.
import { parseStrictLosslessIntegerJson as parseInstitutionalCancellationJson } from "./strictLosslessJson.js";
import { computeHashLiteralCrc as institutionalCancellationHashCrc } from "./hashLiteralCrc.js";

const INSTITUTIONAL_CANCELLATION_MAX_BYTES = 64 * 1024;
const INSTITUTIONAL_CANCELLATION_WRAPPER_SCHEMA = Buffer.from("68fde1c0e64583a0a7257104d235bc73", HEX_ENCODING);
const INSTITUTIONAL_CANCELLATION_BOX_SCHEMA = Buffer.from("862a7d77075d4d23ff6c1261db027811", HEX_ENCODING);
const INSTITUTIONAL_CANCELLATION_CUSTOM_SCHEMA = Buffer.from("6b86902a75600648d186d52cd662b229", HEX_ENCODING);
const INSTITUTIONAL_CANCELLATION_JOIN_GAPS = Object.freeze([
  "native multisig cancellation occurrence derivation",
  "native cancellation instruction-vector fingerprint derivation",
  "reviewed I105 payer literal equality with native payer archive",
  "current registered multisig policy, distinct signer and quorum authority",
]);
const INSTITUTIONAL_CANCELLATION_WRAPPER_FIELDS = new Set(["networkId", "payerAccountArchiveHex", "proposalIdHex", "termsHashHex", "cancellationProposalIdHex"]);
const INSTITUTIONAL_CANCELLATION_TX_FIELDS = new Set([
  ...INSTITUTIONAL_CANCELLATION_WRAPPER_FIELDS, "networkPrefix", "signingPublicKey", "operation",
  "payerAccountId", "wrapperNonceHex", "instructionsHashHex", "cancellationNativeBytes",
]);

function cancellationHex(value, context) {
  if (typeof value !== "string" || !/^[0-9a-f]{64}$/u.test(value) || /^0+$/u.test(value)) fail(MALFORMED_PAYLOAD, `${context} must be nonzero lowercase 32-byte hex`);
  return value;
}
function cancellationTarget(constraints) {
  const payer = bytes(constraints.payerAccountArchiveHex, "cancellation target payer", {hex:true,maxBytes:INSTITUTIONAL_CANCELLATION_MAX_BYTES});
  institutionalAccount(payer, "cancellation target payer", true);
  return {payer,proposalIdHex:exactHashHex(constraints.proposalIdHex,"cancellation target proposal"),termsHashHex:exactHashHex(constraints.termsHashHex,"cancellation target terms")};
}
function cancellationInstruction(archive, target) {
  const instruction = new Reader(archive,"cancellation sole instruction");
  const wire = validateStringArchive(instruction.readField("wireId"),"cancellation instruction wireId",{maxBytes:256});
  if(wire!=="iroha.institutional_fee.cancel_payment.v1") fail(UNSUPPORTED_INSTRUCTION,"cancellation requires the sole native CancelInstitutionalPaymentV1 instruction");
  const container = new Reader(instruction.readField("frameContainer"),"cancellation instruction container",false);
  const frame = container.readField("frame"); container.assertEof(); instruction.assertEof();
  validateInstitutionalInstructionFrame(frame,wire,"cancellation target instruction");
  const body = new Reader(validateFrame(frame,"cancellation target instruction",Buffer.from(INSTITUTIONAL_FRAME_SCHEMAS.get(wire),HEX_ENCODING)),"cancellation target");
  const payer=body.readField("payer"),proposal=body.readField("proposal"),terms=body.readField("terms");body.assertEof();
  if(!payer.equals(target.payer)||proposal.toString(HEX_ENCODING)!==target.proposalIdHex||terms.toString(HEX_ENCODING)!==target.termsHashHex) fail(MALFORMED_PAYLOAD,"cancellation instruction differs from exact selected native target");
  return Object.freeze({payerAccountArchiveHex:payer.toString(HEX_ENCODING),proposalIdHex:proposal.toString(HEX_ENCODING),termsHashHex:terms.toString(HEX_ENCODING),instructionArchiveHex:archive.toString(HEX_ENCODING)});
}
function cancellationSoleVector(archive,target) {
  const reader=new Reader(archive,"cancellation instruction vector");
  if(reader.readU64("count")!==1n) fail(UNSUPPORTED_INSTRUCTION,"cancellation wrapper requires exactly one instruction");
  const original=reader.readField("item[0]");reader.assertEof();return cancellationInstruction(original,target);
}
function cancellationOccurrenceArchive(archive,context) {
  const reader=new Reader(archive,context);const value=institutionalHash(reader.readField("value"),context,false);reader.assertEof();return value.toString(HEX_ENCODING);
}

// Wire identities from native coherent7 commitment captures.
const COMMITMENT_FRAME_LIMIT = 8 * 1024;
const COMMITMENT_SCHEMAS = Object.freeze({
  institutional: Buffer.from("f7b1f56d36e62c463acb26d024bdc733", "hex"),
  cancellation: Buffer.from("f7cd78a140168b33369b2100ddd1e67e", "hex"),
  instructions: Buffer.from("daa0deafd0a708c3de7810928eb1654d", "hex"),
});
const COMMITMENT_FRAME_FIELDS = new Set([
  "institutionalOccurrenceFrame", "cancellationOccurrenceFrame", "cancellationInstructionsFrame",
]);
const COMMITMENT_BASE_FIELDS = [
  "operation", "networkId", "payerAccountArchiveHex", "institutionalProposalNonceHex", "institutionalProposalIdHex",
];
const COMMITMENT_CANCEL_FIELDS = [
  ...COMMITMENT_BASE_FIELDS, "termsHashHex", "cancellationProposalNonceHex", "cancellationProposalIdHex", "instructionsHashHex",
];
const COMMITMENT_FIELDS = new Set([
  ...COMMITMENT_CANCEL_FIELDS, "cancellationInstructionArchiveHex", "cancellationInstructionsArchiveHex",
]);

function requireCommitmentFields(record, fields, context) {
  if (Object.keys(record).length !== fields.length || fields.some((field) => !Object.hasOwn(record, field))) {
    fail(INVALID_INPUT, `${context} requires its exact native fields`);
  }
}

function requireCommitmentValue(actual, expected, field) {
  if (actual !== expected) fail(MALFORMED_PAYLOAD, `${field} differs from the selected native original`);
}

function commitmentFrame(value, kind) {
  let frame;
  try {
    frame = snapshotBoundedBytes(value, `${kind} commitment frame`, COMMITMENT_FRAME_LIMIT, RangeError);
  } catch (error) {
    fail(error instanceof RangeError ? BOUNDS_EXCEEDED : INVALID_BYTES, error.message);
  }
  const payload = validateFrame(frame, `${kind} commitment frame`, COMMITMENT_SCHEMAS[kind]);
  return { frame, payload };
}

// Norito serializes the institutional tuple's [u8; 32] as 32 framed scalar fields.
// The generic ProposalIdentity instead contains a newtype with a single byte field.
function institutionalCommitmentNonce(archive) {
  const reader = new Reader(archive, "institutional commitment nonce");
  const nonce = Buffer.alloc(32);
  for (let index = 0; index < nonce.length; index += 1) {
    const scalar = reader.readField("nonce byte");
    if (scalar.length !== 1) fail(MALFORMED_PAYLOAD, "institutional commitment nonce byte has invalid width");
    nonce[index] = scalar[0];
  }
  reader.assertEof();
  return cancellationHex(nonce.toString("hex"), "institutional commitment nonce");
}

/** Compare the native occurrence and fingerprint to the exact reviewed operation originals. */
export function inspectInstitutionalCommitmentPreimagesV1(frames, constraints) {
  frames = snapshotAllowedFields(frames, COMMITMENT_FRAME_FIELDS, "commitment frames");
  requireCommitmentFields(frames, [...COMMITMENT_FRAME_FIELDS], "commitment frames");
  constraints = snapshotAllowedFields(constraints, COMMITMENT_FIELDS, "commitment constraints");
  const { operation } = constraints;
  const cancel = operation === "cancel_propose" || operation === "cancel_approve";
  if (!cancel && operation !== "propose" && operation !== "approve") fail(INVALID_INPUT, "unknown commitment operation");
  const archiveField = operation === "cancel_propose" ? "cancellationInstructionArchiveHex" : "cancellationInstructionsArchiveHex";
  requireCommitmentFields(constraints, cancel ? [...COMMITMENT_CANCEL_FIELDS, archiveField] : COMMITMENT_BASE_FIELDS, "commitment constraints");

  const network = exactNetworkId(constraints.networkId);
  const institutional = commitmentFrame(frames.institutionalOccurrenceFrame, "institutional");
  const tuple = new Reader(institutional.payload, "institutional occurrence tuple");
  requireExpectedNetworkId(tuple.readField("network"), network, "institutional commitment network");
  const payer = institutionalAccount(tuple.readField("payer"), "institutional commitment payer", true);
  const payerAccountArchiveHex = payer.toString("hex");
  requireCommitmentValue(payerAccountArchiveHex, constraints.payerAccountArchiveHex, "institutional commitment payer");
  const institutionalProposalNonceHex = institutionalCommitmentNonce(tuple.readField("nonce"));
  tuple.assertEof();
  requireCommitmentValue(institutionalProposalNonceHex, constraints.institutionalProposalNonceHex, "institutional proposal nonce");
  const domain = Buffer.from("iroha.institutional_fee.occurrence.v1\0", "utf8");
  const institutionalProposalIdHex = irohaHash(Buffer.concat([domain, institutional.frame])).toString("hex");
  requireCommitmentValue(institutionalProposalIdHex, constraints.institutionalProposalIdHex, "institutional proposal occurrence");
  const common = { status: "structural-only", operation, networkIdHex: network.toString("hex"), payerAccountArchiveHex, institutionalProposalNonceHex, institutionalProposalIdHex };
  if (!cancel) {
    if (frames.cancellationOccurrenceFrame !== null || frames.cancellationInstructionsFrame !== null) fail(INVALID_INPUT, "direct operations require null cancellation frames");
    return Object.freeze({ ...common, cancellationProposalNonceHex: null, cancellationProposalIdHex: null, instructionsHashHex: null });
  }

  const occurrence = commitmentFrame(frames.cancellationOccurrenceFrame, "cancellation");
  const identity = new Reader(occurrence.payload, "cancellation ProposalIdentity");
  const identityDomain = validateStringArchive(identity.readField("domain"), "cancellation occurrence domain", { maxBytes: 64 });
  requireCommitmentValue(identityDomain, "iroha.multisig.proposal-occurrence.v1", "cancellation occurrence domain");
  requireExpectedNetworkId(identity.readField("network"), network, "cancellation commitment network");
  requireCommitmentValue(identity.readField("payer").toString("hex"), payerAccountArchiveHex, "cancellation commitment payer");
  const cancellationProposalNonceHex = cancellationOccurrenceArchive(identity.readField("nonce"), "cancellation occurrence nonce");
  identity.assertEof();
  requireCommitmentValue(cancellationProposalNonceHex, constraints.cancellationProposalNonceHex, "cancellation proposal nonce");
  const cancellationProposalIdHex = irohaHash(occurrence.payload).toString("hex");
  requireCommitmentValue(cancellationProposalIdHex, constraints.cancellationProposalIdHex, "cancellation proposal occurrence");

  const vector = commitmentFrame(frames.cancellationInstructionsFrame, "instructions").payload;
  const target = cancellationSoleVector(vector, {
    payer, proposalIdHex: institutionalProposalIdHex, termsHashHex: exactHashHex(constraints.termsHashHex, "cancellation terms hash"),
  });
  const selected = operation === "cancel_propose" ? target.instructionArchiveHex : vector.toString("hex");
  requireCommitmentValue(selected, constraints[archiveField], "cancellation native instruction archive");
  const instructionsHashHex = irohaHash(vector).toString("hex");
  requireCommitmentValue(instructionsHashHex, constraints.instructionsHashHex, "cancellation instruction fingerprint");
  return Object.freeze({ ...common, cancellationProposalNonceHex, cancellationProposalIdHex, instructionsHashHex });
}

/** Read a canonical retained generic multisig wrapper; structural evidence only. */
export function inspectInstitutionalCancellationWrapperV1(nativeBytes,constraints) {
  constraints=snapshotAllowedFields(constraints,INSTITUTIONAL_CANCELLATION_WRAPPER_FIELDS,"cancellation wrapper constraints");
  const expectedNetwork=exactNetworkId(constraints.networkId,"cancellation expected network");
  const expectedId=cancellationHex(constraints.cancellationProposalIdHex,"cancellation selected occurrence");
  const target=cancellationTarget(constraints);
  const original=bytes(nativeBytes,"cancellation native wrapper",{maxBytes:INSTITUTIONAL_CANCELLATION_MAX_BYTES});
  const reader=new Reader(validateFrame(original,"cancellation native wrapper",INSTITUTIONAL_CANCELLATION_WRAPPER_SCHEMA),"cancellation wrapper");
  const network=institutionalHash(reader.readField("networkId"),"cancellation wrapper network");
  requireExpectedNetworkId(network,expectedNetwork,"cancellation wrapper network");
  const proposalNonceHex=cancellationOccurrenceArchive(reader.readField("nonce"),"cancellation nonce");
  const proposalIdHex=cancellationOccurrenceArchive(reader.readField("id"),"cancellation occurrence");
  if(proposalIdHex!==expectedId) fail(MALFORMED_PAYLOAD,"cancellation wrapper differs from selected occurrence");
  const ttl=validateOption(reader.readField("transactionTtlMs"),8,"cancellation wrapper TTL",{nonZero:true});
  const instructions=reader.readField("instructions");const targetProjection=cancellationSoleVector(instructions,target);
  const proposed=institutionalScalar(reader.readField("proposedAtMs"),8,"cancellation proposed time");
  const expires=institutionalScalar(reader.readField("expiresAtMs"),8,"cancellation expiry");
  if(expires<=proposed||(ttl!==null&&proposed+ttl!==expires)) fail(MALFORMED_PAYLOAD,"cancellation wrapper has an invalid original lifetime");
  const approvals=[];let previous=null;
  const count=institutionalVector(reader.readField("approvals"),"cancellation approvals",item=>{
    const key=validateAccountArchive(item,"cancellation approval account");
    if(previous!==null&&Buffer.compare(previous,key)>=0) fail(MALFORMED_PAYLOAD,"cancellation approvals must be unique and ordered");
    previous=key;approvals.push(Object.freeze({accountArchiveHex:item.toString(HEX_ENCODING),publicKeyHex:key.toString(HEX_ENCODING)}));
  });reader.assertEof();
  if(count===0) fail(MALFORMED_PAYLOAD,"cancellation wrapper requires an original approval");
  return Object.freeze({status:"structural-only",nativeBytes:Buffer.from(original),networkIdHex:network.toString(HEX_ENCODING),proposalNonceHex,proposalIdHex,
    transactionTtlMs:ttl?.toString()??null,proposedAtMs:proposed.toString(),expiresAtMs:expires.toString(),
    instructionsArchiveHex:instructions.toString(HEX_ENCODING),target:targetProjection,approvals:Object.freeze(approvals),unresolvedNativeJoins:INSTITUTIONAL_CANCELLATION_JOIN_GAPS});
}

function cancellationObject(value,keys,context) {
  assertPlainDataObject(value,context);
  const actual=Object.keys(value);
  if(actual.length!==keys.length||actual.some((key,index)=>key!==keys[index])) fail(MALFORMED_PAYLOAD,`${context} requires exact canonical fields`);
  return value;
}
function cancellationCanonicalJson(text) {
  // Inspect lexical canonicality without serializing any numeric token or
  // reconstructing native JSON. All numeric values remain lossless parser data.
  for(let index=0;index<text.length;index+=1) {
    if(text[index]==='"') {
      const start=index++;let escaped=false;
      for(;index<text.length;index+=1) {const ch=text[index];if(!escaped&&ch==='"')break;if(!escaped&&ch==='\\')escaped=true;else escaped=false;}
      if(index>=text.length) fail(MALFORMED_PAYLOAD,"cancellation JSON string is incomplete");
      const token=text.slice(start,index+1);
      if(JSON.stringify(JSON.parse(token))!==token) fail(MALFORMED_PAYLOAD,"cancellation JSON strings must be canonical");
    } else if(/\s/u.test(text[index])) fail(MALFORMED_PAYLOAD,"cancellation JSON must not contain external whitespace");
  }
  return parseInstitutionalCancellationJson(text,"cancellation original JSON");
}
function cancellationBase64(value,context) {
  if(typeof value!=="string"||value.length===0||value.length>Math.ceil(INSTITUTIONAL_CANCELLATION_MAX_BYTES/3)*4) fail(BOUNDS_EXCEEDED,`${context} exceeds bound`);
  const result=Buffer.from(value,"base64");
  if(result.length===0||result.length>INSTITUTIONAL_CANCELLATION_MAX_BYTES||result.toString("base64")!==value) fail(MALFORMED_PAYLOAD,`${context} is not canonical base64`);
  return result;
}
function cancellationHashLiteral(value) {
  if(typeof value!=="string"||!/^hash:[0-9A-F]{64}#[0-9A-F]{4}$/u.test(value)) fail(MALFORMED_PAYLOAD,"cancellation fingerprint is not a canonical hash literal");
  const body=value.slice(5,69);
  if(value!==`hash:${body}#${institutionalCancellationHashCrc("hash",body)}`) fail(MALFORMED_PAYLOAD,"cancellation fingerprint checksum differs");
  return exactHashHex(body.toLowerCase(),"cancellation instruction fingerprint");
}

/** Inspect only an exact native custom Propose/Approve cancellation payload. */
export function inspectInstitutionalCancellationTransactionOriginalV1(payloadBytes,constraints) {
  constraints=snapshotAllowedFields(constraints,INSTITUTIONAL_CANCELLATION_TX_FIELDS,"cancellation transaction constraints");
  if(!["cancel_propose","cancel_approve"].includes(constraints.operation)) fail(UNSUPPORTED_INSTRUCTION,"cancellation operation must be explicit");
  const networkPrefix=normalizeNetworkPrefix(constraints.networkPrefix,FIELD_NETWORK_PREFIX);
  const expectedNetwork=exactNetworkId(constraints.networkId,"cancellation expected network");
  const key=bytes(constraints.signingPublicKey,"cancellation signer",{hex:true,maxBytes:32});
  if(key.length!==32) fail(INVALID_PUBLIC_KEY,"cancellation signer must be 32 bytes");assertValidEd25519PublicKey(key);
  const target=cancellationTarget(constraints);
  const expectedPayer=exactString(constraints.payerAccountId,"cancellation reviewed payer",{maxBytes:4096});
  const expectedId=cancellationHex(constraints.cancellationProposalIdHex,"cancellation selected occurrence");
  const expectedFingerprint=exactHashHex(constraints.instructionsHashHex,"cancellation selected fingerprint");
  const payload=bytes(payloadBytes,"cancellation payload",{maxBytes:INSTITUTIONAL_ORIGINAL_MAX_BYTES});assertTransactionPayloadByteBound(payload,networkPrefix);
  const reader=new Reader(payload,"cancellation transaction");
  const network=validateNetworkTransactionDomainArchive(reader.readField("domain"),"cancellation network");requireExpectedNetworkId(network,expectedNetwork,"cancellation network");
  const authority=reader.readField("authority"),actualKey=validateAccountArchive(authority,"cancellation authority");
  if(!actualKey.equals(key)) fail(AUTHORITY_MISMATCH,"cancellation signer differs from selected key");
  const created=institutionalScalar(reader.readField("creationTimeMs"),8,"cancellation creation time");
  const executable=new Reader(reader.readField("executable"),"cancellation executable");
  if(executable.readU32("variant")!==0) fail(UNSUPPORTED_EXECUTABLE,"cancellation requires native instructions");
  const items=new Reader(executable.readField("instructions"),"cancellation instructions");executable.assertEof();
  if(items.readU64("count")!==1n) fail(UNSUPPORTED_INSTRUCTION,"cancellation requires exactly one custom instruction");
  const instruction=new Reader(items.readField("item[0]"),"cancellation custom instruction");items.assertEof();
  if(validateStringArchive(instruction.readField("wireId"),"cancellation wireId",{maxBytes:256})!=="iroha.custom") fail(UNSUPPORTED_INSTRUCTION,"cancellation requires the native multisig wrapper");
  const container=new Reader(instruction.readField("container"),"cancellation custom container",false);
  const frame=container.readField("frame");container.assertEof();instruction.assertEof();
  const custom=new Reader(validateFrame(frame,"cancellation custom frame",INSTITUTIONAL_CANCELLATION_CUSTOM_SCHEMA),"cancellation custom");
  const json=new Reader(custom.readField("payload"),"cancellation custom JSON");custom.assertEof();
  const originalJson=validateStringArchive(json.readField("value"),"cancellation custom JSON text",{maxBytes:INSTITUTIONAL_ORIGINAL_MAX_BYTES});json.assertEof();
  const parsed=cancellationCanonicalJson(originalJson),variant=constraints.operation==="cancel_propose"?"Propose":"Approve";
  cancellationObject(parsed,[variant],"cancellation variant");
  let operation;
  if(variant==="Propose") {
    const value=cancellationObject(parsed.Propose,["account","instructions","proposal_nonce","transaction_ttl_ms"],"cancellation Propose");
    if(value.account!==expectedPayer) fail(AUTHORITY_MISMATCH,"cancellation payer literal differs from reviewed payer");
    if(cancellationHex(value.proposal_nonce,"cancellation proposal nonce")!==cancellationHex(constraints.wrapperNonceHex,"selected cancellation nonce")) fail(MALFORMED_PAYLOAD,"cancellation proposal nonce differs");
    if(!Array.isArray(value.instructions)||value.instructions.length!==1) fail(UNSUPPORTED_INSTRUCTION,"cancellation Propose requires one native instruction original");
    const boxed=cancellationBase64(value.instructions[0],"cancellation nested instruction");
    const projection=cancellationInstruction(validateFrame(boxed,"cancellation nested instruction box",INSTITUTIONAL_CANCELLATION_BOX_SCHEMA),target);
    const selectedTtl=value.transaction_ttl_ms;
    if(!["number","bigint"].includes(typeof selectedTtl)||(typeof selectedTtl==="number"&&!Number.isSafeInteger(selectedTtl))||BigInt(selectedTtl)<=0n||BigInt(selectedTtl)>UINT64_MAX) fail(MALFORMED_PAYLOAD,"cancellation proposal TTL must be a positive lossless u64 token");
    if(created+BigInt(selectedTtl)>UINT64_MAX) fail(MALFORMED_PAYLOAD,"cancellation proposal expiry overflows u64");
    if(constraints.cancellationNativeBytes!==undefined) fail(INVALID_INPUT,"cancel_propose must not substitute a retained wrapper");
    operation=Object.freeze({kind:"cancel_propose",payerAccountId:value.account,proposalNonceHex:value.proposal_nonce,transactionTtlMs:BigInt(selectedTtl).toString(),target:projection,
      expectedCancellationProposalIdHex:expectedId,expectedInstructionsHashHex:expectedFingerprint});
  } else {
    const value=cancellationObject(parsed.Approve,["account","instructions_hash","proposal_id"],"cancellation Approve");
    if(value.account!==expectedPayer||cancellationHex(value.proposal_id,"cancellation approval occurrence")!==expectedId||cancellationHashLiteral(value.instructions_hash)!==expectedFingerprint) fail(MALFORMED_PAYLOAD,"cancellation approval differs from selected payer/occurrence/fingerprint");
    if(constraints.wrapperNonceHex!==undefined) fail(INVALID_INPUT,"cancel_approve takes its nonce from the retained wrapper");
    const wrapper=inspectInstitutionalCancellationWrapperV1(constraints.cancellationNativeBytes,{networkId:constraints.networkId,payerAccountArchiveHex:constraints.payerAccountArchiveHex,proposalIdHex:constraints.proposalIdHex,termsHashHex:constraints.termsHashHex,cancellationProposalIdHex:expectedId});
    if(created<BigInt(wrapper.proposedAtMs)||created>=BigInt(wrapper.expiresAtMs)||wrapper.approvals.some(approval=>approval.publicKeyHex===key.toString(HEX_ENCODING))) fail(MALFORMED_PAYLOAD,"cancellation approval is outside retained lifetime or duplicates an original approver");
    operation=Object.freeze({kind:"cancel_approve",payerAccountId:value.account,cancellationProposalIdHex:value.proposal_id,instructionsHashHex:expectedFingerprint,wrapper});
  }
  const ttl=validateOption(reader.readField("ttlMs"),8,"cancellation transaction TTL",{nonZero:true});
  const nonce=validateOption(reader.readField("nonce"),4,"cancellation transaction nonce",{nonZero:true});
  if(ttl===null||nonce===null||ttl>60000n||created+ttl>UINT64_MAX) fail(MALFORMED_PAYLOAD,"cancellation transaction requires bounded original TTL and nonzero nonce");
  if(operation.kind==="cancel_approve"&&created+ttl>BigInt(operation.wrapper.expiresAtMs)) fail(MALFORMED_PAYLOAD,"cancellation signing TTL exceeds wrapper expiry");
  const feeArchive=reader.readField("feePayment"),executionFee=institutionalFeeProjection(feeArchive,authority);
  if(Object.keys(validateMetadataArchive(reader.readField("metadata"),"cancellation metadata")).length!==0) fail(UNSUPPORTED_PAYLOAD,"cancellation metadata must be empty");
  if(!reader.readField("attachments").equals(Buffer.of(0))) fail(UNSUPPORTED_PAYLOAD,"cancellation attachments must be absent");reader.assertEof();
  return Object.freeze({status:"structural-only",payloadBytes:Buffer.from(payload),networkIdHex:network.toString(HEX_ENCODING),authorityAccountArchiveHex:authority.toString(HEX_ENCODING),authorityPublicKeyHex:key.toString(HEX_ENCODING),creationTimeMs:created.toString(),ttlMs:ttl.toString(),expiresAtMs:(created+ttl).toString(),transactionNonce:nonce.toString(),operation,executionFee,feePaymentArchiveHex:feeArchive.toString(HEX_ENCODING),signingMessageHex:irohaHash(payload).toString(HEX_ENCODING),pipelineHashHex:transactionHashFromPayload(payload).toString(HEX_ENCODING),unresolvedNativeJoins:INSTITUTIONAL_CANCELLATION_JOIN_GAPS});
}

/**
 * Verify one exact canonical NRT0 cancellation original and its retained payload.
 * Explicit cancellation operation and independent signer selection are required.
 * Signature validity does not resolve the reported native policy/identity joins.
 */
export function inspectInstitutionalCancellationSignedOriginalV1(signedNativeBytes, retainedPayloadBytes, constraints) {
  return inspectInstitutionalSignedOriginalWithReader(signedNativeBytes, retainedPayloadBytes, constraints, inspectInstitutionalCancellationTransactionOriginalV1);
}

// Staged addition to the reviewed transactionCodec.js. All inputs come from
// retained native originals. This reader accepts only the pending action state.
const RETAINED_PROPOSAL_SCHEMA = Buffer.from("54b967a714f943b6dab1ba55aa9367d8", "hex");
const RETAINED_SPEC_SCHEMA = Buffer.from("84a59e33a3009ccc39950a621b2f6458", "hex");

function retainedRegisteredSpec(field, expectedDigest, payerAccountArchiveHex) {
  // Vec<u8> is a u64 byte count and raw bytes, unlike the [u8; 32] nonce.
  const archive = new Reader(field, "original registered spec", false);
  const framed = archive.readField("native frame");
  archive.assertEof();
  if (framed.length > 8192) fail(BOUNDS_EXCEEDED, "registered spec exceeds native bound");
  if (irohaHash(framed).toString("hex") !== expectedDigest) {
    fail(MALFORMED_PAYLOAD, "registered spec differs from original terms");
  }
  const spec = new Reader(validateFrame(framed, "registered spec", RETAINED_SPEC_SCHEMA), "registered spec");
  const map = new Reader(spec.readField("signatories"), "registered signatories");
  const count = map.readU64("count");
  if (count === 0n || count > BigInt(map.bytes.length - map.offset)) {
    fail(MALFORMED_PAYLOAD, "invalid registered signatory count");
  }
  const signatories = [];
  let total = 0n;
  let previous = null;
  for (let i = 0; i < Number(count); i++) {
    const account = map.readField("signatory");
    const key = validateAccountArchive(account, "registered signatory");
    if (previous !== null && Buffer.compare(previous, key) >= 0) {
      fail(MALFORMED_PAYLOAD, "registered signatories must be distinct and ordered");
    }
    previous = key;
    const weight = institutionalScalar(map.readField("weight"), 1, "registered weight");
    if (weight === 0n) fail(MALFORMED_PAYLOAD, "zero registered signatory weight");
    total += weight;
    signatories.push(Object.freeze({ publicKeyHex: key.toString("hex"), weight: Number(weight) }));
  }
  map.assertEof();
  const quorum = institutionalScalar(spec.readField("quorum"), 2, "registered quorum");
  const ttl = institutionalScalar(spec.readField("transaction_ttl_ms"), 8, "registered TTL");
  spec.assertEof();
  if (quorum === 0n || quorum > total || ttl === 0n) fail(MALFORMED_PAYLOAD, "invalid registered spec");
  // The terms reader already validated every policy field. Join its weight and
  // quorum to the separately retained registration before interpreting approvals.
  const account = new Reader(Buffer.from(payerAccountArchiveHex, "hex"), "retained payer");
  if (account.readU32("tag") !== 1) fail(MALFORMED_PAYLOAD, "payer requires a multisig policy");
  const policy = new Reader(account.readField("policy"), "retained payer policy");
  account.assertEof();
  if (institutionalScalar(policy.readField("version"), 1, "version") !== 1n ||
      institutionalScalar(policy.readField("threshold"), 2, "threshold") !== quorum) {
    fail(MALFORMED_PAYLOAD, "registered quorum differs from payer policy");
  }
  const payerMembers = institutionalVector(policy.readField("members"), "payer members", (item, index) => {
    const member = new Reader(item, "payer member");
    const key = validateConstVecBytes(member.readField("publicKey"), "payer member key", 33);
    const weight = institutionalScalar(member.readField("weight"), 2, "payer member weight");
    member.assertEof();
    const expected = signatories[index];
    if (!expected || key[0] !== 0 || key.subarray(1).toString("hex") !== expected.publicKeyHex ||
        Number(weight) !== expected.weight) fail(MALFORMED_PAYLOAD, "registered member differs from payer policy");
  });
  policy.assertEof();
  if (payerMembers !== signatories.length) fail(MALFORMED_PAYLOAD, "registered signatory count differs from payer policy");
  return Object.freeze({ signatories: Object.freeze(signatories), quorum: Number(quorum), transactionTtlMs: String(ttl) });
}

export function inspectInstitutionalRetainedPendingProposalV1(nativeBytes, constraints) {
  const allowed = new Set(["networkId", "termsNativeBytes", "proposalIdHex", "termsHashHex"]);
  constraints = snapshotAllowedFields(constraints, allowed, "retained pending proposal constraints");
  const network = exactNetworkId(constraints.networkId);
  const original = snapshotBoundedBytes(nativeBytes, "retained pending proposal", 65536, RangeError);
  const proposal = new Reader(validateFrame(original, "retained proposal", RETAINED_PROPOSAL_SCHEMA), "retained proposal");
  if (institutionalScalar(proposal.readField("schema_version"), 2, "proposal schema") !== 1n) {
    fail(MALFORMED_PAYLOAD, "unsupported retained proposal schema");
  }
  const proposalIdHex = institutionalHash(proposal.readField("proposal_id"), "proposal id").toString("hex");
  if (proposalIdHex !== exactHashHex(constraints.proposalIdHex, "selected proposal id")) {
    fail(MALFORMED_PAYLOAD, "selected proposal id differs from original");
  }
  const nonce = validateFixedByteArchive(proposal.readField("proposal_nonce"), 32, "retained proposal nonce");
  const proposalNonceHex = cancellationHex(nonce.toString("hex"), "retained proposal nonce");
  const termsArchive = proposal.readField("terms");
  const nativeTerms = snapshotBoundedBytes(constraints.termsNativeBytes, "original native terms", 65536, RangeError);
  const bareTerms = validateFrame(nativeTerms, "original native terms", INSTITUTIONAL_TERMS_SCHEMA);
  if (!termsArchive.equals(bareTerms)) fail(MALFORMED_PAYLOAD, "separately framed terms differ from retained proposal");
  validateInstitutionalTermsArchive(termsArchive, "retained proposal terms", network);
  const terms = institutionalTermsProjection(termsArchive);
  const originalSpec = retainedRegisteredSpec(proposal.readField("original_multisig_spec"), terms.multisigSpecHashHex, terms.payerAccountArchiveHex);
  const termsHashHex = institutionalHash(proposal.readField("terms_hash"), "retained terms hash").toString("hex");
  const calculated = irohaHash(Buffer.concat([Buffer.from("iroha.institutional_fee.terms.v1\0", "utf8"), nativeTerms])).toString("hex");
  if (termsHashHex !== calculated || termsHashHex !== exactHashHex(constraints.termsHashHex, "selected terms hash")) {
    fail(MALFORMED_PAYLOAD, "retained terms hash differs");
  }
  const proposer = validateAccountArchive(proposal.readField("proposer"), "proposal maker").toString("hex");
  const proposalTransactionHashHex = institutionalHash(proposal.readField("proposal_transaction_hash"), "maker transaction hash").toString("hex");
  const created = institutionalScalar(proposal.readField("proposed_at_ms"), 8, "original creation");
  const expires = institutionalScalar(proposal.readField("proposal_expires_at_ms"), 8, "original expiry");
  const termsExpiry = BigInt(terms.expiresAtMs);
  if (created < BigInt(terms.billingMonthStartMs) || created >= termsExpiry || termsExpiry > expires ||
      created + 86400000n > UINT64_MAX || termsExpiry > created + 86400000n) {
    fail(MALFORMED_PAYLOAD, "retained proposal exceeds native terms window");
  }
  const approvals = [];
  institutionalVector(proposal.readField("approvals"), "proposal approvals", (account) => {
    const key = validateAccountArchive(account, "proposal approving identity").toString("hex");
    if (approvals.length && approvals.at(-1) >= key) fail(MALFORMED_PAYLOAD, "unordered or duplicate original approval");
    approvals.push(key);
  });
  if (!approvals.includes(proposer)) fail(MALFORMED_PAYLOAD, "missing original maker approval");
  if (created + BigInt(originalSpec.transactionTtlMs) !== expires) fail(MALFORMED_PAYLOAD, "original lifetime differs from retained spec");
  const weights = new Map(originalSpec.signatories.map(member => [member.publicKeyHex, member.weight]));
  let approvedWeight = 0;
  for (const key of approvals) {
    const weight = weights.get(key);
    if (!weight) fail(MALFORMED_PAYLOAD, "unregistered original approving identity");
    approvedWeight += weight;
  }
  if (approvedWeight >= originalSpec.quorum) fail(MALFORMED_PAYLOAD, "pending original already has quorum");
  const status = new Reader(proposal.readField("status"), "original proposal status");
  if (status.readU32("kind") !== 0) fail(MALFORMED_PAYLOAD, "retained action proposal must be pending");
  status.assertEof();
  proposal.assertEof();
  return Object.freeze({ status: "pending", proposalIdHex, proposalNonceHex, termsHashHex, terms, originalSpec,
    proposerPublicKeyHex: proposer, proposalTransactionHashHex, proposedAtMs: String(created),
    proposalExpiresAtMs: String(expires), approvals: Object.freeze(approvals) });
}


const MEMBER_FINALIZER_FIELDS = new Set(["networkId", "networkPrefix", "signingPublicKey", "termsNativeBytes"]);
const CANCELLATION_FINALIZER_FIELDS = new Set([
  "networkId", "networkPrefix", "signingPublicKey", "operation", "payerAccountId",
  "payerAccountArchiveHex", "proposalIdHex", "termsHashHex", "cancellationProposalIdHex",
  "instructionsHashHex", "wrapperNonceHex", "cancellationNativeBytes",
]);

function snapshotInstitutionalConstraints(constraints, fields) {
  const selected = Object.assign(Object.create(null), snapshotAllowedFields(constraints, fields, "institutional original constraints"));
  if (typeof selected.signingPublicKey !== "string") {
    selected.signingPublicKey = snapshotBoundedBytes(selected.signingPublicKey, "institutional signer", 32);
  }
  for (const field of ["termsNativeBytes", "cancellationNativeBytes"]) {
    if (field in selected) {
      selected[field] = snapshotBoundedBytes(selected[field], field, INSTITUTIONAL_ORIGINAL_MAX_BYTES);
    }
  }
  if (fields === CANCELLATION_FINALIZER_FIELDS &&
      ((selected.operation === "cancel_propose" && "cancellationNativeBytes" in selected) ||
       (selected.operation === "cancel_approve" && "wrapperNonceHex" in selected))) {
    fail(INVALID_INPUT, "unexpected cancellation evidence for the selected operation");
  }
  return selected;
}

function finalizeInstitutionalOriginal(payloadBytes, signature, constraints, fields, inspectSigned) {
  const selected = snapshotInstitutionalConstraints(constraints, fields);
  const payload = snapshotBoundedBytes(payloadBytes, "institutional unsigned original", INSTITUTIONAL_ORIGINAL_MAX_BYTES);
  const rawSignature = snapshotBoundedBytes(signature, "institutional Ed25519 signature", 64);
  if (rawSignature.length !== 64) fail(INVALID_SIGNATURE, "Ed25519 signature must be exactly 64 bytes");
  const bare = bareSignedTransaction(payload, rawSignature);
  const framed = frameCanonicalPayload(bare, INSTITUTIONAL_SIGNED_SCHEMA);
  return inspectSigned(framed, payload, selected);
}

/** Assemble native service custody bytes, rechecking the member original and its strict signature. */
export function finalizeInstitutionalSignedOriginalV1(payloadBytes, signature, constraints) {
  return finalizeInstitutionalOriginal(payloadBytes, signature, constraints, MEMBER_FINALIZER_FIELDS, inspectInstitutionalSignedOriginalV1);
}

/** Assemble native cancellation custody bytes using the independently selected cancellation operation. */
export function finalizeInstitutionalCancellationSignedOriginalV1(payloadBytes, signature, constraints) {
  return finalizeInstitutionalOriginal(payloadBytes, signature, constraints, CANCELLATION_FINALIZER_FIELDS, inspectInstitutionalCancellationSignedOriginalV1);
}

const INSTITUTIONAL_SUBMISSION_FIELDS = new Set([
  "operation", "signedNativeBytes", "payloadBytes", "constraints", "pipelineHashHex",
  "signedNativeSha256Hex", "toriiOrigin", "method", "path", "signal",
]);

// Private SDK module export for the Torii transport. All wire bytes are copied before dispatch.
export function prepareInstitutionalPipelineSubmission(request, clientNetwork, clientPrefix, clientBaseUrl) {
  const input = snapshotAllowedFields(request, INSTITUTIONAL_SUBMISSION_FIELDS, "institutional submission");
  if (typeof input.toriiOrigin !== "string" || input.toriiOrigin !== clientBaseUrl ||
      !input.toriiOrigin.startsWith("https://") || new URL(input.toriiOrigin).origin !== input.toriiOrigin ||
      input.method !== "POST" || input.path !== "/v1/pipeline/transactions") {
    fail(INVALID_INPUT, "institutional submission differs from the selected HTTPS Torii origin or pipeline route");
  }
  const member = input.operation === "propose" || input.operation === "approve";
  if (!member && input.operation !== "cancel_propose" && input.operation !== "cancel_approve") {
    fail(INVALID_INPUT, "institutional submission requires an exact operation");
  }
  const constraints = snapshotInstitutionalConstraints(input.constraints, member ? MEMBER_FINALIZER_FIELDS : CANCELLATION_FINALIZER_FIELDS);
  if (clientPrefix !== constraints.networkPrefix ||
      !exactNetworkId(clientNetwork).equals(exactNetworkId(constraints.networkId)) ||
      (!member && constraints.operation !== input.operation)) {
    fail(INVALID_INPUT, "institutional submission differs from the selected network, prefix or operation");
  }
  if (typeof input.signedNativeSha256Hex !== "string" || !/^[0-9a-f]{64}$/u.test(input.signedNativeSha256Hex) ||
      typeof input.pipelineHashHex !== "string" || !/^[0-9a-f]{63}[13579bdf]$/u.test(input.pipelineHashHex)) {
    fail(INVALID_INPUT, "institutional submission requires canonical retained digests");
  }
  const signed = snapshotBoundedBytes(input.signedNativeBytes, "institutional signed original", INSTITUTIONAL_ORIGINAL_MAX_BYTES);
  const payload = snapshotBoundedBytes(input.payloadBytes, "institutional unsigned original", INSTITUTIONAL_ORIGINAL_MAX_BYTES);
  if (Buffer.from(sha256(signed)).toString(HEX_ENCODING) !== input.signedNativeSha256Hex) {
    fail(PAYLOAD_HASH_MISMATCH, "institutional signed archive differs from its retained SHA-256");
  }
  const inspect = member ? inspectInstitutionalSignedOriginalV1 : inspectInstitutionalCancellationSignedOriginalV1;
  const verified = inspect(signed, payload, constraints);
  if (verified.operation.kind !== input.operation || verified.pipelineHashHex !== input.pipelineHashHex) {
    fail(PAYLOAD_HASH_MISMATCH, "institutional operation or pipeline hash differs from the retained original");
  }
  // Native SignedTransaction::encode_wire_v1 prefixes the canonical bare signed archive
  // with its version byte. The storage frame itself is exclusively a custody format.
  const bare = validateFrame(signed, "institutional signed original", INSTITUTIONAL_SIGNED_SCHEMA);
  return { body: Buffer.concat([Buffer.of(1), bare]), pipelineHashHex: verified.pipelineHashHex, signal: input.signal };
}
