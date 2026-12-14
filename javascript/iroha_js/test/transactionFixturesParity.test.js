import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { accountIdBindsSingleKey, accountIdBytes } from "../src/accountId.js";
import {
  checkAuthorityWitnessStructure,
  decodeAuthorityWitness,
  encodeAuthorityWitness,
} from "../src/authorityWitness.js";
import { CurveId } from "../src/curveRegistry.js";
import { blake2b256 } from "../src/blake2b.js";
import { validateNoritoFrame } from "../src/norito.js";
import { NumericV1, parseStrictLosslessIntegerJson } from "../src/numericV1.js";
import * as valueCodec from "../src/noritoValueCodecs.js";
import { createNoritoRecordDecoder, createNoritoRecordEncoder } from "../src/noritoRecordDecoder.js";
import { ed25519 } from "@noble/curves/ed25519.js";

const __filename = fileURLToPath(import.meta.url);
const repoRoot = path.resolve(path.dirname(__filename), "..", "..", "..");

function loadJsonRelative(relativePath) {
  const absolutePath = path.join(repoRoot, relativePath);
  return parseStrictLosslessIntegerJson(
    fs.readFileSync(absolutePath, "utf8"),
    relativePath,
  );
}

const sourceFixtureFields = new Set([
  "authority",
  "creation_time_ms",
  "name",
  "network_id",
  "nonce",
  "payload",
  "payload_base64",
  "payload_hash",
  "signed_base64",
  "signed_hash",
  "time_to_live_ms",
]);
const payloadFields = new Set([
  "authority",
  "creation_time_ms",
  "executable",
  "fee_payment",
  "metadata",
  "network_id",
  "nonce",
  "time_to_live_ms",
]);
const executableVariants = new Set([
  "Batch",
  "ContractCall",
  "Instructions",
  "Ivm",
]);
const instructionFields = new Set(["payload_base64", "wire_name"]);
const contractCallFields = new Set([
  "arguments",
  "contract_address",
  "entrypoint",
  "expected_code_hash",
]);
const feePaymentFields = new Set(["payer", "value"]);
const feeValueFields = new Set(["charge_limits", "gas_limit"]);
const chargeLimitFields = new Set([
  "asset_definition_id",
  "kind",
  "max_amount",
]);
const chargeKindFields = new Set(["kind", "value"]);
const maxU64 = (1n << 64n) - 1n;
const chargeKindRanks = new Map([
  ["nexus", 0],
  ["pipeline_gas", 1],
]);
const manifestFields = new Set(["fixtures"]);
const manifestFixtureFields = new Set([
  "authority",
  "creation_time_ms",
  "encoded_file",
  "encoded_len",
  "name",
  "network_id",
  "nonce",
  "payload_base64",
  "payload_hash",
  "signed_base64",
  "signed_hash",
  "signed_len",
  "time_to_live_ms",
]);

const canonicalManifest = loadJsonRelative(
  "fixtures/norito_rpc/transaction_fixtures.manifest.json",
);
const sourcePayloadFixtures = loadJsonRelative(
  "fixtures/norito_rpc/transaction_payloads.json",
);
const schemaHashes = loadJsonRelative("fixtures/norito_rpc/schema_hashes.json");
const transactionPayloadType =
  "iroha_data_model::transaction::signed::model::TransactionPayload";
const signedTransactionType =
  "iroha_data_model::transaction::signed::model::SignedTransaction";

function deriveNoritoSchemaHash(typeName) {
  return createHash("sha256")
    .update(Buffer.from("norito:v1:type-name\0", "utf8"))
    .update(Buffer.from(typeName, "utf8"))
    .digest()
    .subarray(0, 16);
}

const transactionPayloadSchemaHash = deriveNoritoSchemaHash(
  transactionPayloadType,
);
const signedTransactionSchemaHash = deriveNoritoSchemaHash(
  signedTransactionType,
);

function assertFixtureSchemaManifest(document) {
  for (const [alias, typeName, expectedHash] of [
    ["TransactionPayload", transactionPayloadType, transactionPayloadSchemaHash],
    ["SignedTransaction", signedTransactionType, signedTransactionSchemaHash],
  ]) {
    const matches = document.entries.filter((entry) => entry.alias === alias);
    assert.equal(matches.length, 1, `${alias}: schema manifest identity count`);
    assert.equal(matches[0].type_name, typeName, `${alias}: schema type name`);
    assert.equal(
      matches[0].schema_hash,
      `0x${expectedHash.toString("hex")}`,
      `${alias}: independently derived schema hash`,
    );
  }
}
const fixtureNetworkId =
  "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0";
const networkIdPattern = /^hash:([0-9A-F]{64})#([0-9A-F]{4})$/u;

function decodeCanonicalBase64(value, context) {
  if (
    typeof value !== "string" ||
    value.length % 4 !== 0 ||
    !/^[A-Za-z0-9+/]*={0,2}$/u.test(value)
  ) {
    throw new Error(`${context} is invalid base64`);
  }
  const decoded = Buffer.from(value, "base64");
  if (decoded.toString("base64") !== value) {
    throw new Error(`${context} is non-canonical base64`);
  }
  return decoded;
}

function requireRecord(value, context) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`${context} must be an object`);
  }
}

function requireExactFields(record, expected, context) {
  requireRecord(record, context);
  const actual = new Set(Object.keys(record));
  const missing = [...expected].filter((field) => !actual.has(field)).sort();
  const unexpected = [...actual]
    .filter((field) => !expected.has(field))
    .sort();
  if (missing.length !== 0 || unexpected.length !== 0) {
    throw new Error(
      `${context} has invalid fields: missing=${JSON.stringify(missing)}, unexpected=${JSON.stringify(unexpected)}`,
    );
  }
}

function crc16CcittFalse(bytes) {
  let crc = 0xffff;
  for (const byte of bytes) {
    crc ^= byte << 8;
    for (let bit = 0; bit < 8; bit += 1) {
      crc =
        crc & 0x8000 ? ((crc << 1) ^ 0x1021) & 0xffff : (crc << 1) & 0xffff;
    }
  }
  return crc;
}

function validateNetworkId(value, context) {
  const match = typeof value === "string" ? networkIdPattern.exec(value) : null;
  if (match === null) {
    throw new Error(`${context}.network_id must be a canonical NetworkId`);
  }
  const [, hashBody, checksum] = match;
  const expectedChecksum = crc16CcittFalse(
    Buffer.from(`hash:${hashBody}`, "ascii"),
  )
    .toString(16)
    .toUpperCase()
    .padStart(4, "0");
  const hashBytes = Buffer.from(hashBody, "hex");
  if (
    checksum !== expectedChecksum ||
    (hashBytes[hashBytes.length - 1] & 1) !== 1
  ) {
    throw new Error(`${context}.network_id must be a canonical NetworkId`);
  }
}

function validateTransactionMetadata(record, context) {
  validateNetworkId(record.network_id, context);
  if (typeof record.authority !== "string" || record.authority.length === 0) {
    throw new Error(`${context}.authority must be a non-empty string`);
  }
  if (
    !Number.isSafeInteger(record.creation_time_ms) ||
    record.creation_time_ms < 0
  ) {
    throw new Error(`${context}.creation_time_ms must be non-negative`);
  }
  requirePositiveFixtureTtl(record, context);
  if (
    record.nonce !== null &&
    (!Number.isSafeInteger(record.nonce) ||
      record.nonce < 1 ||
      record.nonce > 0xffff_ffff)
  ) {
    throw new Error(`${context}.nonce must be null or a non-zero u32`);
  }
}

function validateExecutable(executable, context) {
  requireRecord(executable, context);
  const variants = Object.keys(executable);
  if (variants.length !== 1) {
    throw new Error(`${context} must contain exactly one executable variant`);
  }
  const variant = variants[0];
  if (!executableVariants.has(variant)) {
    throw new Error(`${context} has unknown variant '${variant}'`);
  }
  const body = executable[variant];
  if (variant === "Ivm") {
    decodeCanonicalBase64(body, `${context}.Ivm`);
    return true;
  }
  if (variant === "Instructions") {
    if (!Array.isArray(body)) {
      throw new Error(`${context}.Instructions must be an array`);
    }
    for (const [index, instruction] of body.entries()) {
      validateInstruction(instruction, `${context}.Instructions[${index}]`);
    }
    return false;
  }
  if (variant === "ContractCall") {
    validateContractCall(body, `${context}.ContractCall`);
    return true;
  }
  if (!Array.isArray(body)) {
    throw new Error(`${context}.Batch must be an array`);
  }
  if (body.length === 0) {
    throw new Error(`${context}.Batch must contain at least one item`);
  }
  let requiresGasLimit = false;
  for (const [index, item] of body.entries()) {
    const itemContext = `${context}.Batch[${index}]`;
    requireRecord(item, itemContext);
    const itemVariants = Object.keys(item);
    if (itemVariants.length !== 1) {
      throw new Error(`${itemContext} must contain exactly one variant`);
    }
    const itemVariant = itemVariants[0];
    if (itemVariant === "Instruction") {
      validateInstruction(item.Instruction, `${itemContext}.Instruction`);
    } else if (itemVariant === "ContractCall") {
      validateContractCall(item.ContractCall, `${itemContext}.ContractCall`);
      requiresGasLimit = true;
    } else {
      throw new Error(`${itemContext} has unknown variant '${itemVariant}'`);
    }
  }
  return requiresGasLimit;
}

function positiveU64OrNull(value, context) {
  if (value === null) return null;
  let integer;
  if (typeof value === "bigint") {
    integer = value;
  } else if (typeof value === "number" && Number.isSafeInteger(value)) {
    integer = BigInt(value);
  } else {
    throw new Error(`${context} must be null or a positive u64`);
  }
  if (integer < 1n || integer > maxU64) {
    throw new Error(`${context} must be null or a positive u64`);
  }
  return integer;
}

function validateCanonicalPositiveQuantity(value, context) {
  let decoded;
  try {
    decoded = NumericV1.decodeQuantityJson(value);
  } catch {
    throw new Error(`${context} must be a canonical positive Quantity`);
  }
  if (decoded.mantissa === 0n) {
    throw new Error(`${context} must be a canonical positive Quantity`);
  }
}

function validateFeePayment(feePayment, context) {
  requireExactFields(feePayment, feePaymentFields, context);
  if (feePayment.payer !== "authority") {
    throw new Error(`${context}.payer must be exactly authority`);
  }
  requireExactFields(feePayment.value, feeValueFields, `${context}.value`);
  if (!Array.isArray(feePayment.value.charge_limits)) {
    throw new Error(`${context}.value.charge_limits must be an array`);
  }
  let previousKindRank = -1;
  for (const [index, limit] of feePayment.value.charge_limits.entries()) {
    const limitContext = `${context}.value.charge_limits[${index}]`;
    requireExactFields(limit, chargeLimitFields, limitContext);
    if (
      typeof limit.asset_definition_id !== "string" ||
      limit.asset_definition_id.length === 0
    ) {
      throw new Error(`${limitContext} contains invalid scalar fields`);
    }
    validateCanonicalPositiveQuantity(
      limit.max_amount,
      `${limitContext}.max_amount`,
    );
    requireExactFields(limit.kind, chargeKindFields, `${limitContext}.kind`);
    const kindRank = chargeKindRanks.get(limit.kind.kind);
    if (kindRank === undefined || limit.kind.value !== null) {
      throw new Error(
        `${limitContext}.kind must be exactly nexus/null or pipeline_gas/null`,
      );
    }
    if (kindRank <= previousKindRank) {
      throw new Error(
        `${context}.value.charge_limits must use unique canonical kind order`,
      );
    }
    previousKindRank = kindRank;
  }
  return positiveU64OrNull(
    feePayment.value.gas_limit,
    `${context}.value.gas_limit`,
  );
}

function validateInstruction(instruction, context) {
  requireExactFields(instruction, instructionFields, context);
  if (
    typeof instruction.wire_name !== "string" ||
    instruction.wire_name.length === 0
  ) {
    throw new Error(`${context}.wire_name must be a non-empty string`);
  }
  const payload = decodeCanonicalBase64(
    instruction.payload_base64,
    `${context}.payload_base64`,
  );
  if (payload.length === 0) {
    throw new Error(`${context}.payload_base64 must encode non-empty bytes`);
  }
}

function validateContractCall(contractCall, context) {
  requireExactFields(contractCall, contractCallFields, context);
  for (const field of [
    "contract_address",
    "expected_code_hash",
    "entrypoint",
  ]) {
    if (
      typeof contractCall[field] !== "string" ||
      contractCall[field].length === 0
    ) {
      throw new Error(`${context}.${field} must be a non-empty string`);
    }
  }
  if (contractCall.arguments === null) {
    return;
  }
  if (
    !Array.isArray(contractCall.arguments) ||
    contractCall.arguments.some(
      (byte) => !Number.isInteger(byte) || byte < 0 || byte > 0xff,
    )
  ) {
    throw new Error(`${context}.arguments must be null or an array of bytes`);
  }
}

function validateSourceFixtureSchema(fixture, context) {
  requireRecord(fixture, context);
  if (Object.prototype.hasOwnProperty.call(fixture, "encoded")) {
    throw new Error(`${context}: encoded alias is retired; use payload_base64`);
  }
  requireExactFields(fixture, sourceFixtureFields, context);
  if (typeof fixture.name !== "string" || fixture.name.length === 0) {
    throw new Error(`${context}.name must be a non-empty string`);
  }
  validateTransactionMetadata(fixture, context);
  requireExactFields(fixture.payload, payloadFields, `${context}.payload`);
  validateTransactionMetadata(fixture.payload, `${context}.payload`);
  const requiresGasLimit = validateExecutable(
    fixture.payload.executable,
    `${context}.payload.executable`,
  );
  const gasLimit = validateFeePayment(
    fixture.payload.fee_payment,
    `${context}.payload.fee_payment`,
  );
  if (requiresGasLimit && gasLimit === null) {
    throw new Error(
      `${context}.payload.fee_payment.value.gas_limit is required by the executable`,
    );
  }
  requireRecord(fixture.payload.metadata, `${context}.payload.metadata`);
  for (const field of [
    "authority",
    "creation_time_ms",
    "network_id",
    "nonce",
    "time_to_live_ms",
  ]) {
    if (fixture.payload[field] !== fixture[field]) {
      throw new Error(`${context}: payload.${field} must match ${field}`);
    }
  }
}

function validateEncodedFile(name, encodedFile, context) {
  const expected = `${name}.norito`;
  if (encodedFile !== expected) {
    throw new Error(`${context}.encoded_file must be exactly '${expected}'`);
  }
  if (
    name.length === 0 ||
    name === "." ||
    name === ".." ||
    name.includes("/") ||
    name.includes("\\") ||
    path.basename(encodedFile) !== encodedFile
  ) {
    throw new Error(`${context}.encoded_file must not traverse directories`);
  }
}

function validateManifestFixtureSchema(fixture, context) {
  requireExactFields(fixture, manifestFixtureFields, context);
  if (typeof fixture.name !== "string") {
    throw new Error(`${context}.name must be a string`);
  }
  if (typeof fixture.encoded_file !== "string") {
    throw new Error(`${context}.encoded_file must be a string`);
  }
  validateEncodedFile(fixture.name, fixture.encoded_file, context);
  validateTransactionMetadata(fixture, context);
  for (const [field, value] of [
    ["encoded_len", fixture.encoded_len],
    ["creation_time_ms", fixture.creation_time_ms],
    ["signed_len", fixture.signed_len],
  ]) {
    if (!Number.isSafeInteger(value) || value < 0) {
      throw new Error(`${context}.${field} must be a non-negative integer`);
    }
  }
}

function selectFixture(fixtures, name) {
  const match = fixtures.find((fixture) => fixture?.name === name);
  if (!match) {
    throw new Error(`Fixture '${name}' is missing`);
  }
  return match;
}

function requirePositiveFixtureTtl(record, context) {
  if (!Object.prototype.hasOwnProperty.call(record, "time_to_live_ms")) {
    throw new Error(`${context}.time_to_live_ms is required`);
  }
  const ttl = record.time_to_live_ms;
  if (!Number.isSafeInteger(ttl)) {
    throw new Error(`${context}.time_to_live_ms must be an integer`);
  }
  if (ttl <= 0) {
    throw new Error(`${context}.time_to_live_ms must be positive`);
  }
  return ttl;
}

function assertUniqueFixtureIdentities(
  fixtures,
  {
    requireEncodedFile = false,
    requirePayload = false,
    rejectEncodedAlias = false,
    schema = null,
  } = {},
) {
  assert.ok(Array.isArray(fixtures), "fixture collection must be an array");
  const names = new Set();
  const encodedFiles = new Set();
  const payloadHashes = new Set();
  const payloadBytesValues = new Set();
  const signedHashes = new Set();
  const signedBytesValues = new Set();
  for (const [index, fixture] of fixtures.entries()) {
    if (schema === "source") {
      validateSourceFixtureSchema(fixture, `source fixture[${index}]`);
    } else if (schema === "manifest") {
      validateManifestFixtureSchema(fixture, `manifest fixture[${index}]`);
    }
    assert.equal(
      typeof fixture?.name,
      "string",
      "fixture name must be a string",
    );
    assert.ok(
      !names.has(fixture.name),
      `duplicate fixture name: ${fixture.name}`,
    );
    names.add(fixture.name);
    if (rejectEncodedAlias) {
      assert.ok(
        !Object.prototype.hasOwnProperty.call(fixture, "encoded"),
        `${fixture.name}: encoded alias is retired; use payload_base64`,
      );
    }
    if (requirePayload) {
      assert.ok(
        fixture.payload !== null &&
          typeof fixture.payload === "object" &&
          !Array.isArray(fixture.payload),
        `${fixture.name}.payload must be an object`,
      );
    }
    const descriptorTtl = requirePositiveFixtureTtl(fixture, fixture.name);
    if (fixture.payload != null) {
      const payloadTtl = requirePositiveFixtureTtl(
        fixture.payload,
        `${fixture.name}.payload`,
      );
      if (payloadTtl !== descriptorTtl) {
        throw new Error(
          `${fixture.name}: top-level and payload time_to_live_ms values must match`,
        );
      }
    }
    if (requireEncodedFile) {
      assert.equal(
        typeof fixture.encoded_file,
        "string",
        `${fixture.name}: encoded_file must be a string`,
      );
      assert.ok(
        !encodedFiles.has(fixture.encoded_file),
        `duplicate fixture encoded_file: ${fixture.encoded_file}`,
      );
      encodedFiles.add(fixture.encoded_file);
    }
    assert.equal(
      typeof fixture.payload_hash,
      "string",
      `${fixture.name}: payload_hash must be a string`,
    );
    assert.equal(
      typeof fixture.payload_base64,
      "string",
      `${fixture.name}: payload_base64 must be a string`,
    );
    assert.equal(
      typeof fixture.signed_hash,
      "string",
      `${fixture.name}: signed_hash must be a string`,
    );
    assert.equal(
      typeof fixture.signed_base64,
      "string",
      `${fixture.name}: signed_base64 must be a string`,
    );
    assert.ok(
      !payloadHashes.has(fixture.payload_hash),
      `duplicate fixture payload_hash: ${fixture.payload_hash}`,
    );
    payloadHashes.add(fixture.payload_hash);
    const payloadBytes = decodeCanonicalBase64(
      fixture.payload_base64,
      `${fixture.name}.payload_base64`,
    );
    const payloadIdentity = payloadBytes.toString("hex");
    assert.ok(
      !payloadBytesValues.has(payloadIdentity),
      `duplicate fixture payload bytes: ${fixture.name}`,
    );
    payloadBytesValues.add(payloadIdentity);
    assert.ok(
      !signedHashes.has(fixture.signed_hash),
      `duplicate fixture signed_hash: ${fixture.signed_hash}`,
    );
    signedHashes.add(fixture.signed_hash);
    const signedBytes = decodeCanonicalBase64(
      fixture.signed_base64,
      `${fixture.name}.signed_base64`,
    );
    const signedIdentity = signedBytes.toString("hex");
    assert.ok(
      !signedBytesValues.has(signedIdentity),
      `duplicate fixture signed bytes: ${fixture.name}`,
    );
    signedBytesValues.add(signedIdentity);
  }
}

function validateLoadedFixtureCollections() {
  requireExactFields(canonicalManifest, manifestFields, "fixture manifest");
  assertUniqueFixtureIdentities(sourcePayloadFixtures, {
    requirePayload: true,
    rejectEncodedAlias: true,
    schema: "source",
  });
  assertUniqueFixtureIdentities(canonicalManifest.fixtures, {
    requireEncodedFile: true,
    schema: "manifest",
  });
  assert.deepEqual(
    sourcePayloadFixtures.map(({ name }) => name).sort(),
    canonicalManifest.fixtures.map(({ name }) => name).sort(),
    "source payloads and manifest must contain exactly the same fixture names",
  );
}

validateLoadedFixtureCollections();

function irohaHashHex(bytes) {
  const digest = Buffer.from(blake2b256(bytes));
  if (digest.length > 0) {
    digest[digest.length - 1] |= 1;
  }
  return digest.toString("hex");
}

function compactLength(value) {
  let remaining = BigInt(value);
  const output = [];
  do {
    let byte = Number(remaining & 0x7fn);
    remaining >>= 7n;
    if (remaining !== 0n) byte |= 0x80;
    output.push(byte);
  } while (remaining !== 0n);
  return Buffer.from(output);
}

function externalTransactionEntrypointHashHex(canonicalPayload) {
  return irohaHashHex(
    Buffer.concat([
      Buffer.alloc(4),
      compactLength(canonicalPayload.length),
      canonicalPayload,
    ]),
  );
}

function decodeCompactLength(bytes, start, context) {
  let offset = start;
  let value = 0n;
  let shift = 0n;
  while (offset < bytes.length && shift <= 63n) {
    const byte = bytes[offset];
    offset += 1;
    value |= BigInt(byte & 0x7f) << shift;
    if ((byte & 0x80) === 0) {
      const canonical = compactLength(value);
      if (!bytes.subarray(start, offset).equals(canonical)) {
        throw new Error(`${context} uses a non-canonical compact field length`);
      }
      if (value > BigInt(Number.MAX_SAFE_INTEGER)) {
        throw new Error(`${context} field length exceeds JavaScript's safe range`);
      }
      return { length: Number(value), offset };
    }
    shift += 7n;
  }
  throw new Error(`${context} has a truncated or overflowing compact field length`);
}

function readSignedField(bytes, start, context) {
  const decoded = decodeCompactLength(bytes, start, context);
  const end = decoded.offset + decoded.length;
  if (end > bytes.length) {
    throw new Error(`${context} is truncated`);
  }
  return { bytes: bytes.subarray(decoded.offset, end), offset: end };
}

function signedTransactionPayload(bytes, context) {
  const signature = readSignedField(bytes, 0, `${context}.signature`);
  const payload = readSignedField(bytes, signature.offset, `${context}.payload`);
  const multisig = readSignedField(
    bytes,
    payload.offset,
    `${context}.multisig_signatures`,
  );
  const witness = readSignedField(bytes, multisig.offset, `${context}.authority_witness`);
  checkAuthorityWitnessStructure(decodeAuthorityWitness(witness.bytes));
  if (witness.offset !== bytes.length) {
    throw new Error(`${context} has trailing or legacy envelope fields`);
  }
  return payload.bytes;
}

function makeSourceFixture(name = "alpha") {
  const common = {
    authority: "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
    creation_time_ms: 1,
    network_id: fixtureNetworkId,
    nonce: null,
    time_to_live_ms: 100_000,
  };
  return {
    ...common,
    name,
    payload: {
      ...common,
      executable: { Instructions: [] },
      fee_payment: {
        payer: "authority",
        value: { charge_limits: [], gas_limit: null },
      },
      metadata: {},
    },
    payload_base64: "AA==",
    payload_hash: "payload-hash",
    signed_base64: "AQ==",
    signed_hash: "signed-hash",
  };
}

function makeManifestFixture(name = "alpha") {
  return {
    authority: "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
    creation_time_ms: 1,
    encoded_file: `${name}.norito`,
    encoded_len: 1,
    name,
    network_id: fixtureNetworkId,
    nonce: null,
    payload_base64: "AA==",
    payload_hash: "payload-hash",
    signed_base64: "AQ==",
    signed_hash: "signed-hash",
    signed_len: 1,
    time_to_live_ms: 100_000,
  };
}

test("strict native JSON parsing rejects duplicate object keys", () => {
  assert.throws(
    () =>
      parseStrictLosslessIntegerJson(
        '{"name":"first","na\\u006de":"second"}',
        "duplicate fixture",
      ),
    /duplicate object key "name"/,
  );
  const parsed = parseStrictLosslessIntegerJson(
    '{"nested":{"name":"first"}}',
    "valid fixture",
  );
  assert.equal(parsed.nested.name, "first");
});

test("source descriptors require exact fields and one executable variant", () => {
  const fixture = makeSourceFixture();
  assert.doesNotThrow(() => validateSourceFixtureSchema(fixture, fixture.name));

  assert.throws(
    () =>
      validateSourceFixtureSchema(
        { ...fixture, unexpected: true },
        fixture.name,
      ),
    /unexpected=\["unexpected"\]/,
  );
  assert.throws(
    () =>
      validateSourceFixtureSchema(
        {
          ...fixture,
          payload: { ...fixture.payload, unexpected: true },
        },
        fixture.name,
      ),
    /unexpected=\["unexpected"\]/,
  );
  assert.throws(
    () =>
      validateSourceFixtureSchema(
        {
          ...fixture,
          payload: {
            ...fixture.payload,
            executable: { Instructions: [], ContractCall: {} },
          },
        },
        fixture.name,
      ),
    /exactly one executable variant/,
  );

  const directCall = {
    ...fixture,
    payload: {
      ...fixture.payload,
      executable: {
        ContractCall: {
          contract_address: "irohac1example",
          expected_code_hash: "hash:example",
          entrypoint: "main",
          arguments: [],
        },
      },
      fee_payment: {
        payer: "authority",
        value: { charge_limits: [], gas_limit: 1 },
      },
    },
  };
  assert.doesNotThrow(() =>
    validateSourceFixtureSchema(directCall, directCall.name),
  );
  assert.throws(
    () =>
      validateSourceFixtureSchema(
        {
          ...directCall,
          payload: {
            ...directCall.payload,
            fee_payment: {
              payer: "authority",
              value: { charge_limits: [], gas_limit: null },
            },
          },
        },
        directCall.name,
      ),
    /gas_limit is required by the executable/,
  );
});

test("source descriptors reject retired admission fields and preserve exact fee policy", () => {
  const fixture = makeSourceFixture();
  for (const admissionIntent of [
    undefined,
    { intent: "queue_plan_synced", value: null },
    { intent: "ordinary", value: {} },
    { intent: "ordinary", value: null, unexpected: true },
  ]) {
    const payload = { ...fixture.payload };
    payload.admission_intent = admissionIntent;
    assert.throws(
      () => validateSourceFixtureSchema({ ...fixture, payload }, fixture.name),
      /admission_intent|invalid fields/,
    );
  }

  for (const gasLimit of [true, 0, -1, maxU64 + 1n]) {
    assert.throws(
      () =>
        validateSourceFixtureSchema(
          {
            ...fixture,
            payload: {
              ...fixture.payload,
              fee_payment: {
                payer: "authority",
                value: { charge_limits: [], gas_limit: gasLimit },
              },
            },
          },
          fixture.name,
        ),
      /positive u64/,
    );
  }
  const missingGasPayload = structuredClone(fixture.payload);
  delete missingGasPayload.fee_payment.value.gas_limit;
  assert.throws(
    () =>
      validateSourceFixtureSchema(
        { ...fixture, payload: missingGasPayload },
        fixture.name,
      ),
    /missing=\["gas_limit"\]/,
  );
  assert.throws(
    () =>
      validateSourceFixtureSchema(
        {
          ...fixture,
          payload: {
            ...fixture.payload,
            fee_payment: {
              payer: "sponsor",
              value: { charge_limits: [], gas_limit: null },
            },
          },
        },
        fixture.name,
      ),
    /payer must be exactly authority/,
  );
  assert.doesNotThrow(() =>
    validateSourceFixtureSchema(
      {
        ...fixture,
        payload: {
          ...fixture.payload,
          fee_payment: {
            payer: "authority",
            value: { charge_limits: [], gas_limit: maxU64 },
          },
        },
      },
      fixture.name,
    ),
  );

  const charge = {
    asset_definition_id: "asset",
    kind: { kind: "nexus", value: null },
    max_amount: "0.5",
  };
  assert.doesNotThrow(() =>
    validateSourceFixtureSchema(
      {
        ...fixture,
        payload: {
          ...fixture.payload,
          fee_payment: {
            payer: "authority",
            value: { charge_limits: [charge], gas_limit: null },
          },
        },
      },
      fixture.name,
    ),
  );
  for (const invalidCharge of [
    { ...charge, max_amount: "0" },
    { ...charge, max_amount: "1.0" },
    { ...charge, max_amount: "-1" },
    { ...charge, max_amount: (NumericV1.INT_MAX + 1n).toString(10) },
    { ...charge, kind: { kind: "legacy", value: null } },
    { ...charge, kind: { kind: "nexus", value: 0 } },
  ]) {
    assert.throws(
      () =>
        validateSourceFixtureSchema(
          {
            ...fixture,
            payload: {
              ...fixture.payload,
              fee_payment: {
                payer: "authority",
                value: { charge_limits: [invalidCharge], gas_limit: null },
              },
            },
          },
          fixture.name,
        ),
      /Quantity|kind/,
    );
  }
  assert.throws(
    () =>
      validateSourceFixtureSchema(
        {
          ...fixture,
          payload: {
            ...fixture.payload,
            fee_payment: {
              payer: "authority",
              value: { charge_limits: [charge, charge], gas_limit: null },
            },
          },
        },
        fixture.name,
      ),
    /unique canonical kind order/,
  );
});

test("fixture schemas require canonical network identity and reject legacy chain", () => {
  const source = makeSourceFixture();
  const manifest = makeManifestFixture();
  assert.doesNotThrow(() => validateNetworkId(fixtureNetworkId, "fixture"));

  for (const invalidNetworkId of [
    "00000002",
    fixtureNetworkId.toLowerCase(),
    `${fixtureNetworkId.slice(0, -4)}0000`,
  ]) {
    assert.throws(
      () =>
        validateSourceFixtureSchema(
          { ...source, network_id: invalidNetworkId },
          source.name,
        ),
      /network_id must be a canonical NetworkId/,
    );
  }

  const legacySource = { ...source, chain: source.network_id };
  delete legacySource.network_id;
  assert.throws(
    () => validateSourceFixtureSchema(legacySource, legacySource.name),
    /missing=\["network_id"\], unexpected=\["chain"\]/,
  );

  const legacyPayload = {
    ...source,
    payload: { ...source.payload, chain: source.payload.network_id },
  };
  delete legacyPayload.payload.network_id;
  assert.throws(
    () => validateSourceFixtureSchema(legacyPayload, legacyPayload.name),
    /missing=\["network_id"\], unexpected=\["chain"\]/,
  );

  const legacyManifest = { ...manifest, chain: manifest.network_id };
  delete legacyManifest.network_id;
  assert.throws(
    () => validateManifestFixtureSchema(legacyManifest, legacyManifest.name),
    /missing=\["network_id"\], unexpected=\["chain"\]/,
  );
});

test("executable variant bodies use the exact first-release schema", () => {
  const instruction = {
    wire_name: "iroha.test",
    payload_base64: "AQ==",
  };
  const contractCall = {
    contract_address: "irohac1example",
    expected_code_hash: "hash:example",
    entrypoint: "main",
    arguments: [0, 255],
  };
  for (const executable of [
    { Ivm: "AQ==" },
    { Instructions: [instruction] },
    { ContractCall: { ...contractCall, arguments: null } },
    {
      Batch: [
        { Instruction: instruction },
        { ContractCall: contractCall },
      ],
    },
  ]) {
    assert.doesNotThrow(() => validateExecutable(executable, "executable"));
  }

  for (const [executable, diagnostic] of [
    [{ Ivm: 1 }, /Ivm is invalid base64/],
    [{ Ivm: "YR==" }, /Ivm is non-canonical base64/],
    [{ Instructions: {} }, /Instructions must be an array/],
    [
      { Instructions: [{ ...instruction, unexpected: true }] },
      /unexpected=\["unexpected"\]/,
    ],
    [
      { Instructions: [{ ...instruction, wire_name: "" }] },
      /wire_name must be a non-empty string/,
    ],
    [
      { Instructions: [{ ...instruction, payload_base64: "" }] },
      /payload_base64 must encode non-empty bytes/,
    ],
    [
      { Instructions: [{ ...instruction, payload_base64: "YR==" }] },
      /payload_base64 is non-canonical base64/,
    ],
    [
      { ContractCall: { ...contractCall, unexpected: true } },
      /unexpected=\["unexpected"\]/,
    ],
    [
      {
        ContractCall: {
          contract_address: contractCall.contract_address,
          entrypoint: contractCall.entrypoint,
          arguments: null,
        },
      },
      /missing=\["expected_code_hash"\]/,
    ],
    [
      { ContractCall: { ...contractCall, arguments: [256] } },
      /arguments must be null or an array of bytes/,
    ],
    [{ Batch: [] }, /Batch must contain at least one item/],
    [{ Batch: {} }, /Batch must be an array/],
    [
      {
        Batch: [
          {
            Instruction: instruction,
            ContractCall: contractCall,
          },
        ],
      },
      /must contain exactly one variant/,
    ],
    [
      { Batch: [{ Instruction: { ...instruction, unexpected: true } }] },
      /unexpected=\["unexpected"\]/,
    ],
  ]) {
    assert.throws(() => validateExecutable(executable, "executable"), diagnostic);
  }
});

test("manifest requires exact fields and canonical encoded filenames", () => {
  const fixture = makeManifestFixture();
  assert.doesNotThrow(() =>
    validateManifestFixtureSchema(fixture, fixture.name),
  );
  assert.throws(
    () =>
      validateManifestFixtureSchema(
        { ...fixture, unexpected: true },
        fixture.name,
      ),
    /unexpected=\["unexpected"\]/,
  );
  assert.throws(
    () =>
      validateManifestFixtureSchema(
        { ...fixture, encoded_file: "renamed.norito" },
        fixture.name,
      ),
    /must be exactly 'alpha\.norito'/,
  );
  assert.throws(
    () => {
      const traversing = makeManifestFixture("../alpha");
      validateManifestFixtureSchema(traversing, traversing.name);
    },
    /must not traverse directories/,
  );
  assert.throws(
    () =>
      requireExactFields(
        { fixtures: [], unexpected: true },
        manifestFields,
        "manifest",
      ),
    /unexpected=\["unexpected"\]/,
  );
});

test("fixture collections reject duplicate names and encoded files before lookup", () => {
  const fixture = {
    name: "first",
    time_to_live_ms: 100_000,
    encoded_file: "first.norito",
    payload_hash: "payload-hash",
    payload_base64: "AA==",
    signed_hash: "signed-hash",
    signed_base64: "AQ==",
  };
  assert.throws(
    () => assertUniqueFixtureIdentities([fixture, { ...fixture }]),
    /duplicate fixture name: first/,
  );
  assert.throws(
    () =>
      assertUniqueFixtureIdentities(
        [
          { ...fixture, encoded_file: "shared.norito" },
          { ...fixture, name: "second", encoded_file: "shared.norito" },
        ],
        { requireEncodedFile: true },
      ),
    /duplicate fixture encoded_file: shared\.norito/,
  );
  assert.throws(
    () =>
      assertUniqueFixtureIdentities(
        [
          fixture,
          {
            ...fixture,
            name: "renamed-clone",
            encoded_file: "renamed-clone.norito",
          },
        ],
        { requireEncodedFile: true },
      ),
    /duplicate fixture payload_hash: payload-hash/,
  );
});

test("fixture descriptors require explicit matching positive TTL", () => {
  const fixture = {
    name: "ttl-fixture",
    time_to_live_ms: 100_000,
    payload: { time_to_live_ms: 100_000 },
    payload_hash: "payload-hash",
    payload_base64: "AA==",
    signed_hash: "signed-hash",
    signed_base64: "AQ==",
  };
  assert.doesNotThrow(() => assertUniqueFixtureIdentities([fixture]));

  for (const [invalid, diagnostic] of [
    [null, /time_to_live_ms must be an integer/],
    [0, /time_to_live_ms must be positive/],
  ]) {
    assert.throws(
      () =>
        assertUniqueFixtureIdentities([
          { ...fixture, time_to_live_ms: invalid },
        ]),
      diagnostic,
    );
    assert.throws(
      () =>
        assertUniqueFixtureIdentities([
          { ...fixture, payload: { time_to_live_ms: invalid } },
        ]),
      diagnostic,
    );
  }

  const missingDescriptorTtl = { ...fixture };
  delete missingDescriptorTtl.time_to_live_ms;
  assert.throws(
    () => assertUniqueFixtureIdentities([missingDescriptorTtl]),
    /time_to_live_ms is required/,
  );
  const missingPayloadTtl = { ...fixture, payload: {} };
  assert.throws(
    () => assertUniqueFixtureIdentities([missingPayloadTtl]),
    /time_to_live_ms is required/,
  );
  assert.throws(
    () =>
      assertUniqueFixtureIdentities([
        { ...fixture, payload: { time_to_live_ms: 99_999 } },
      ]),
    /time_to_live_ms values must match/,
  );
});

test("source fixture descriptors require payload fields without encoded alias", () => {
  const fixture = {
    name: "source-fixture",
    time_to_live_ms: 100_000,
    payload: { time_to_live_ms: 100_000 },
    payload_hash: "payload-hash",
    payload_base64: "AA==",
    signed_hash: "signed-hash",
    signed_base64: "AQ==",
  };
  const options = { requirePayload: true, rejectEncodedAlias: true };

  assert.doesNotThrow(() => assertUniqueFixtureIdentities([fixture], options));

  const missingPayload = { ...fixture };
  delete missingPayload.payload;
  assert.throws(
    () => assertUniqueFixtureIdentities([missingPayload], options),
    /payload must be an object/,
  );

  const missingPayloadBase64 = { ...fixture };
  delete missingPayloadBase64.payload_base64;
  assert.throws(
    () => assertUniqueFixtureIdentities([missingPayloadBase64], options),
    /payload_base64 must be a string/,
  );

  assert.throws(
    () =>
      assertUniqueFixtureIdentities(
        [{ ...fixture, encoded: fixture.payload_base64 }],
        options,
      ),
    /encoded alias is retired/,
  );
});

test("fixture collections reject invalid and non-canonical base64", () => {
  for (const encoded of ["YQ!!", "Y Q==", "YQ=", "YQ===", "YR=="]) {
    assert.throws(
      () => decodeCanonicalBase64(encoded, "adversarial fixture"),
      /(?:invalid|non-canonical) base64/,
    );
  }
});

test("fixture base64 hashes match manifest", () => {
  for (const fixture of canonicalManifest.fixtures) {
    const payloadBytes = decodeCanonicalBase64(
      fixture.payload_base64,
      `${fixture.name}.payload_base64`,
    );
    const encodedFileBytes = fs.readFileSync(
      path.join(repoRoot, "fixtures", "norito_rpc", fixture.encoded_file),
    );
    assert.deepEqual(
      encodedFileBytes,
      payloadBytes,
      `${fixture.name}: encoded_file bytes differ from payload_base64`,
    );
    const payloadFrame = validateNoritoFrame(payloadBytes, {
      context: `${fixture.name}.payload_base64`,
      expectedSchemaHash: transactionPayloadSchemaHash,
      requireNonEmptyPayload: true,
      expectedPaddingLength: 0,
    });
    assert.equal(payloadFrame.flags, 0x02, `${fixture.name}: payload flags mismatch`);
    assert.equal(
      payloadBytes.length,
      fixture.encoded_len,
      `${fixture.name}: payload length mismatch`,
    );
    assert.equal(
      irohaHashHex(payloadBytes),
      fixture.payload_hash,
      `${fixture.name}: payload hash mismatch`,
    );

    const signedBytes = decodeCanonicalBase64(
      fixture.signed_base64,
      `${fixture.name}.signed_base64`,
    );
    const signedFrame = validateNoritoFrame(signedBytes, {
      context: `${fixture.name}.signed_base64`,
      expectedSchemaHash: signedTransactionSchemaHash,
      requireNonEmptyPayload: true,
      expectedPaddingLength: 0,
    });
    assert.equal(signedFrame.flags, 0x02, `${fixture.name}: signed flags mismatch`);
    assert.equal(
      signedBytes.length,
      fixture.signed_len,
      `${fixture.name}: signed length mismatch`,
    );
    assert.equal(
      externalTransactionEntrypointHashHex(
        signedTransactionPayload(signedFrame.payload, `${fixture.name}.signed`),
      ),
      fixture.signed_hash,
      `${fixture.name}: signed hash mismatch`,
    );
    assert.deepEqual(
      signedTransactionPayload(signedFrame.payload, `${fixture.name}.signed`),
      payloadFrame.payload,
      `${fixture.name}: signed transaction payload mismatch`,
    );
    assert.notEqual(
      irohaHashHex(signedBytes),
      fixture.signed_hash,
      `${fixture.name}: raw signed bytes must not alias compact External hash`,
    );
    assert.throws(
      () => validateNoritoFrame(payloadFrame.payload, { context: "bare payload" }),
      /(?:shorter than|not an NRT0 frame)/u,
      `${fixture.name}: bare payload bytes must be rejected`,
    );
    assert.throws(
      () => validateNoritoFrame(signedFrame.payload, { context: "bare signed" }),
      /(?:shorter than|not an NRT0 frame)/u,
      `${fixture.name}: bare signed bytes must be rejected`,
    );
  }
});

test("fixture frame schemas are independently derived from canonical type names", () => {
  assertFixtureSchemaManifest(schemaHashes);

  const tampered = {
    ...schemaHashes,
    entries: schemaHashes.entries.map((entry) =>
      entry.alias === "TransactionPayload"
        ? { ...entry, schema_hash: "0x00000000000000000000000000000000" }
        : entry,
    ),
  };
  assert.throws(
    () => assertFixtureSchemaManifest(tampered),
    /independently derived schema hash/u,
  );
});

test("source payload metadata matches canonical manifest metadata", () => {
  for (const fixture of canonicalManifest.fixtures) {
    const sourceFixture = selectFixture(sourcePayloadFixtures, fixture.name);
    assert.equal(
      sourceFixture.payload_base64,
      fixture.payload_base64,
      `${fixture.name}: source payload base64 drifted from manifest`,
    );
    assert.equal(
      sourceFixture.signed_base64,
      fixture.signed_base64,
      `${fixture.name}: signed base64 drifted from manifest`,
    );

    const payload = sourceFixture.payload;
    assert.ok(
      payload,
      `${fixture.name}: source fixture is missing payload metadata`,
    );
    assert.equal(
      payload.network_id,
      fixture.network_id,
      `${fixture.name}: network_id mismatch`,
    );
    assert.equal(
      payload.authority,
      fixture.authority,
      `${fixture.name}: authority mismatch`,
    );
    assert.equal(
      payload.creation_time_ms,
      fixture.creation_time_ms,
      `${fixture.name}: creation_time_ms mismatch`,
    );
    assert.equal(
      payload.time_to_live_ms,
      fixture.time_to_live_ms,
      `${fixture.name}: time_to_live_ms mismatch`,
    );
    assert.equal(
      payload.nonce ?? null,
      fixture.nonce ?? null,
      `${fixture.name}: nonce mismatch`,
    );
  }
});

test("burn_asset fixture retains the expected burn wire payload", () => {
  const burnFixture = selectFixture(sourcePayloadFixtures, "burn_asset");
  const instructions = burnFixture.payload?.executable?.Instructions;
  assert.ok(
    Array.isArray(instructions),
    "burn_asset payload must carry wire instructions",
  );
  assert.equal(
    instructions.length,
    1,
    "burn_asset fixture should contain exactly one instruction",
  );
  assert.equal(instructions[0].wire_name, "iroha.burn");
  assert.equal(typeof instructions[0].payload_base64, "string");
  assert.ok(
    instructions[0].payload_base64.length > 0,
    "burn_asset wire payload must not be empty",
  );
});

// These schemas exercise the shared SDK primitives, including all transaction
// envelope fields. Instruction bodies remain opaque: only the native registry
// owns general instruction schemas. TODO: run full typed instruction parity when
// its addon encode/decode/sign entrypoints accept an explicit WireLayout.
const decodeEnvelopeRecord = createNoritoRecordDecoder(valueCodec.decodeStructFields, valueCodec.decodeOptionValue, valueCodec.decodeNoritoVec);
const encodeEnvelopeRecord = createNoritoRecordEncoder(valueCodec.encodeStructValue, valueCodec.encodeOptionValue, valueCodec.encodeNoritoVec);
const envelopePair = (encode, decode) => ({ encode, decode });
const envelopeRecord = (fields) => {
  const schema = fields.map(([name, type]) => [name, type.decode, 0, type.encode, 0]);
  return envelopePair(
    (value) => encodeEnvelopeRecord(value, "transaction fixture", schema),
    (bytes) => decodeEnvelopeRecord(bytes, "transaction fixture", schema),
  );
};
const envelopeRaw = envelopePair((value) => Buffer.from(value), (bytes) => Buffer.from(bytes));
const envelopeScalar = (width) => envelopePair(
  width === 8 ? valueCodec.u64ToLittleEndianBuffer : valueCodec.u32ToLittleEndianBuffer,
  (bytes) => {
    const reader = new valueCodec.BufferReader(bytes, "scalar");
    const value = width === 8 ? reader.readU64LE("value") : reader.readU32LE("value");
    reader.assertEof();
    return value;
  },
);
const envelopeOption = (type) => envelopePair(
  (value) => valueCodec.encodeOptionValue(value, type.encode, "option"),
  (bytes) => valueCodec.decodeOptionValue(bytes, type.decode, "option"),
);
const envelopeVec = (type) => envelopePair(
  (value) => valueCodec.encodeNoritoVec(value, type.encode),
  (bytes) => valueCodec.decodeNoritoVec(bytes, type.decode, "sequence"),
);
const envelopeEnum = (variants) => envelopePair(
  ({ tag, value }) => valueCodec.encodeEnumTagValue(tag, variants[tag] === null ? undefined : () => variants[tag].encode(value)),
  (bytes) => {
    const reader = new valueCodec.BufferReader(bytes, "enum"), tag = reader.readEnumTag("tag");
    assert.ok(Object.hasOwn(variants, tag), `unknown enum tag ${tag}`);
    const value = variants[tag] === null ? null : variants[tag].decode(valueCodec.readNoritoField(reader, "value"));
    reader.assertEof();
    return { tag, value };
  },
);
const envelopeString = envelopePair(valueCodec.encodeNoritoStringValue, (bytes) => valueCodec.decodeStringValue(bytes, "string"));
const envelopeByteVec = envelopePair(valueCodec.encodeNoritoByteVec, (bytes) => valueCodec.decodeNoritoByteVec(bytes, "bytes"));
const envelopeConstBytes = envelopePair(valueCodec.encodeConstVecU8Value, (bytes) => valueCodec.decodeConstVecU8Value(bytes, "const bytes"));
const envelopeAccount = envelopePair(
  (value) => envelopeByteVec.encode(accountIdBytes(value)),
  (bytes) => accountIdBytes(envelopeByteVec.decode(bytes)),
);
const envelopeWitness = envelopePair(
  (value) => encodeAuthorityWitness(value, { layout: valueCodec.getNoritoWireLayout() }),
  (bytes) => decodeAuthorityWitness(bytes, { layout: valueCodec.getNoritoWireLayout() }),
);
const envelopeInstruction = envelopePair(
  ({ wireId, body, schemaHash, flags }) => valueCodec.encodeTupleValue([
    envelopeString.encode(wireId),
    envelopeByteVec.encode(valueCodec.getNoritoWireLayout() === "dense" ? body : valueCodec.frameNoritoPayload(body, schemaHash, flags)),
  ]),
  (bytes) => {
    const fields = valueCodec.decodeTupleFields(bytes, "instruction envelope", ["wireId", "body"]);
    const wireId = envelopeString.decode(fields.wireId);
    const wireBody = envelopeByteVec.decode(fields.body);
    if (valueCodec.getNoritoWireLayout() === "dense") return { wireId, body: wireBody };
    const { payload: body, schemaHash, flags } = valueCodec.validateNoritoFrame(wireBody, { expectedLayout: "current" });
    return { wireId, body, schemaHash, flags };
  },
);
const envelopeInvocation = envelopeRecord([
  ["contractAddress", envelopeString], ["expectedCodeHash", envelopeRaw],
  ["entrypoint", envelopeString], ["arguments", envelopeOption(envelopeByteVec)],
]);
const envelopeExecutable = envelopeEnum({
  0: envelopeVec(envelopeInstruction),
  2: envelopeRecord([["bytes", envelopeByteVec]]),
  1: envelopeInvocation,
  4: envelopeVec(envelopeEnum({ 0: envelopeInstruction, 1: envelopeInvocation })),
});
const envelopeNumeric = envelopeRecord([["mantissa", envelopeRaw], ["scale", envelopeScalar(4)]]);
const envelopeCharge = envelopeRecord([
  ["kind", envelopeEnum({ 0: null, 1: null })],
  ["assetDefinition", envelopePair(valueCodec.encodeNoritoByteArray, (bytes) => valueCodec.decodeNoritoByteArray(bytes, 16, "asset definition"))],
  ["maxAmount", envelopeNumeric],
]);
const envelopeFee = envelopeEnum({
  0: envelopeRecord([["chargeLimits", envelopeVec(envelopeCharge)], ["gasLimit", envelopeOption(envelopeScalar(8))]]),
});
const envelopePayload = envelopeRecord([
  ["network", envelopeEnum({ 0: envelopeRaw })],
  ["authority", envelopeAccount],
  ["creationTime", envelopeScalar(8)],
  ["executable", envelopeExecutable],
  ["ttl", envelopeOption(envelopeScalar(8))],
  ["nonce", envelopeOption(envelopeScalar(4))],
  ["feePayment", envelopeFee],
  ["metadata", envelopePair(valueCodec.encodeMetadataValue, (bytes) => valueCodec.decodeMetadataValue(bytes, "metadata"))],
  ["attachments", envelopeOption(envelopeRaw)],
]);
const envelopeSigned = envelopeRecord([
  ["signature", envelopeRecord([["payload", envelopeConstBytes]])],
  ["payload", envelopePayload],
  ["multisigSignatures", envelopeOption(envelopeRaw)],
  ["authorityWitness", envelopeWitness],
]);

function assertFixtureSignature(transaction, signingHash) {
  const { authorityWitness, signature, payload } = transaction;
  assert.equal(transaction.multisigSignatures, null);
  checkAuthorityWitnessStructure(authorityWitness);
  assert.equal(authorityWitness.kind, "single");
  assert.equal(authorityWitness.algorithm, "ed25519");
  assert.ok(accountIdBindsSingleKey(payload.authority, CurveId.ED25519, authorityWitness.publicKey));
  assert.equal(signature.payload.length, 64);
  assert.ok(ed25519.verify(signature.payload, Buffer.from(signingHash, "hex"), authorityWitness.publicKey));
}

const denseManifest = loadJsonRelative("fixtures/norito_rpc/transaction_fixtures.dense.json");
assert.equal(denseManifest.layout, "dense");
assert.equal(denseManifest.fixtures.length, canonicalManifest.fixtures.length);
for (const fixture of denseManifest.fixtures) {
  test(`dense transaction envelope/signature parity: ${fixture.name}`, () => {
    const bare = decodeCanonicalBase64(fixture.payload_base64, fixture.name);
    const signed = decodeCanonicalBase64(fixture.signed_base64, fixture.name);
    const current = selectFixture(canonicalManifest.fixtures, fixture.name);
    const currentPayload = valueCodec.validateNoritoFrame(Buffer.from(current.payload_base64, "base64"), { expectedLayout: "current" }).payload;
    const currentSigned = valueCodec.validateNoritoFrame(Buffer.from(current.signed_base64, "base64"), { expectedLayout: "current" }).payload;
    const decoded = valueCodec.withNoritoWireLayout("dense", () => {
      const payload = envelopePayload.decode(bare), transaction = envelopeSigned.decode(signed);
      assert.deepEqual(transaction.payload, payload);
      assert.deepEqual(envelopePayload.encode(payload), bare);
      assert.deepEqual(envelopeSigned.encode(transaction), signed);
      assert.equal(irohaHashHex(bare), fixture.signing_hash);
      assertFixtureSignature(transaction, fixture.signing_hash);
      assert.throws(() => envelopePayload.decode(bare.subarray(0, -1)));
      assert.throws(() => envelopePayload.decode(Buffer.concat([bare, Buffer.of(0)])));
      assert.throws(() => envelopeSigned.decode(signed.subarray(0, -1)));
      assert.throws(() => envelopeSigned.decode(Buffer.concat([signed, Buffer.of(0)])));
      assert.throws(() => envelopePayload.decode(currentPayload));
      return payload;
    });
    valueCodec.withNoritoWireLayout("current", () => {
      const payload = envelopePayload.decode(currentPayload);
      assert.deepEqual(envelopePayload.encode(payload), currentPayload);
      const transaction = envelopeSigned.decode(currentSigned);
      assert.deepEqual(transaction.payload, payload);
      assert.deepEqual(envelopeSigned.encode(transaction), currentSigned);
      assertFixtureSignature(transaction, irohaHashHex(currentPayload));
      for (const key of ["network", "authority", "creationTime", "ttl", "nonce", "feePayment", "metadata", "attachments"]) {
        assert.deepEqual(decoded[key], payload[key], `${fixture.name}.${key}`);
      }
      assert.equal(decoded.executable.tag, payload.executable.tag);
      assert.throws(() => envelopePayload.decode(bare));
    });
  });
}
