/**
 * Actions that only typed Kaigi calls have: media keys, payment for acknowledged service, and
 * removal of closed calls. They need the `iroha.kaigi.sessions.v1` addition.
 *
 * These builders make ledger instructions only. They do not carry media or establish media keys
 * between peers. Hashes, keys and signatures come from the native host.
 */
import { Buffer } from "buffer";
import { canonicalizeDomainId } from "./domainId.js";
import {
  assertCanonicalIrohaName,
  assertExactFields,
  canonicalHashLiteral,
} from "./instructionBuilderPrimitives.js";
import { defaultNativeRuntime, resolveNativeRuntimeBinding } from "./nativeRuntime.js";
import { NetworkId, networkIdBytes } from "./networkId.js";
import { normalizeAccountId, normalizeAssetDefinitionId } from "./normalizers.js";
import {
  BufferReader,
  COMPACT_LEN_FLAG,
  decodeAccountIdValue,
  decodeNoritoFrame,
  decodeStructFields,
  encodeAccountIdValue,
  encodeNoritoField,
  frameNoritoPayload,
  schemaHashForTypeName,
  u64ToLittleEndianBuffer,
  withNoritoCompactLengths,
} from "./noritoValueCodecs.js";
import { KotodamaQuantity, NumericV1 } from "./numericV1.js";
import { createValidationError, ValidationErrorCode } from "./validationError.js";

/** Shortest time in which a host can claim a deposit after its call has ended. */
export const KAIGI_CLAIM_WINDOW_MIN_MS_V1 = 600_000;
/** Longest time in which a host can claim a deposit after its call has ended. */
export const KAIGI_CLAIM_WINDOW_MAX_MS_V1 = 86_400_000;

const BODY_SCHEMA = "iroha_data_model::kaigi::session::KaigiUsageVoucherBodyV1";
const VOUCHER_SCHEMA = "iroha_data_model::kaigi::session::KaigiUsageVoucherV1";
const BODY_FIELDS = ["networkId", "instance", "payerId", "serial", "cumulativeMs"];
const VOUCHER_MAX_BYTES = 1024;
const SIGNATURE_BYTES = 64;

const { INVALID_NUMERIC, INVALID_OBJECT, INVALID_STRING, VALUE_OUT_OF_RANGE } = ValidationErrorCode;

function refuse(code, message, path, cause) {
  throw createValidationError(code, message, path, cause);
}

function requireFields(value, fields, name) {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    refuse(INVALID_OBJECT, `${name} must be an object`, name);
  }
  assertExactFields(value, fields, name);
  return value;
}

function bytes32(value, name) {
  if (!(value instanceof Uint8Array) || value.byteLength !== 32) {
    refuse(INVALID_OBJECT, `${name} must contain exactly 32 bytes`, name);
  }
  return Buffer.from(value);
}

/** Iroha hashes set the lowest bit of their last byte, so an unmarked value is no hash. */
function markedHash(value, name) {
  const bytes = bytes32(value, name);
  if ((bytes[31] & 1) === 0) refuse(INVALID_OBJECT, `${name} must be a canonical Iroha hash`, name);
  return bytes;
}

function u64(value, name) {
  if (typeof value !== "bigint" || value < 0n || value > 0xffff_ffff_ffff_ffffn) {
    refuse(VALUE_OUT_OF_RANGE, `${name} must be an unsigned 64-bit bigint`, name);
  }
  return value;
}

/** Instruction objects hold numbers, so a voucher value above 2^53 - 1 has no exact object. */
function exactNumber(value, name) {
  if (value > BigInt(Number.MAX_SAFE_INTEGER)) {
    refuse(VALUE_OUT_OF_RANGE, `${name} must not exceed 2^53 - 1 in an instruction object`, name);
  }
  return Number(value);
}

function quantity(value, name) {
  if (value instanceof KotodamaQuantity) return value;
  try {
    return typeof value === "bigint" ? new KotodamaQuantity(value, 0) : NumericV1.decodeQuantityJson(value);
  } catch (error) {
    return refuse(
      INVALID_NUMERIC,
      `${name} must be a KotodamaQuantity, a canonical quantity string or a non-negative bigint`,
      name,
      error,
    );
  }
}

/** Whether `left` is at least `right`, compared at their common scale. */
function covers(left, right) {
  return left.mantissa * 10n ** BigInt(right.scale) >= right.mantissa * 10n ** BigInt(left.scale);
}

function callIdJson(value, name) {
  const { domainId, callName } = requireFields(value, ["domainId", "callName"], name);
  try {
    return {
      domain_id: canonicalizeDomainId(domainId, `${name}.domainId`),
      call_name: assertCanonicalIrohaName(callName, `${name}.callName`),
    };
  } catch (error) {
    return refuse(INVALID_STRING, error.message, name, error);
  }
}

/** @internal The price and instruction JSON of a tariff in the builders' own shape. */
export function readKaigiTariffV1(value, name) {
  const { asset, pricePerMinute, claimWindowMs } =
    requireFields(value, ["asset", "pricePerMinute", "claimWindowMs"], name);
  const price = quantity(pricePerMinute, `${name}.pricePerMinute`);
  if (price.mantissa === 0n) {
    refuse(VALUE_OUT_OF_RANGE, `${name}.pricePerMinute must be positive`, `${name}.pricePerMinute`);
  }
  if (
    !Number.isInteger(claimWindowMs) ||
    claimWindowMs < KAIGI_CLAIM_WINDOW_MIN_MS_V1 ||
    claimWindowMs > KAIGI_CLAIM_WINDOW_MAX_MS_V1
  ) {
    refuse(VALUE_OUT_OF_RANGE, `${name}.claimWindowMs must be between 10 minutes and 24 hours`, `${name}.claimWindowMs`);
  }
  return {
    price,
    json: {
      asset: normalizeAssetDefinitionId(asset, `${name}.asset`),
      price_per_minute: price.toString(),
      claim_window_ms: claimWindowMs,
    },
  };
}

/**
 * The run of a typed call that deposits and vouchers name, from the answer of `getKaigiCall` or
 * `getKaigiCallParticipation`. A call without one is refused with `code` `"INVALID_STATEMENT"`.
 */
export function kaigiCallInstanceV1(answer) {
  const { instance_hex: instance } = answer;
  if (instance === undefined) {
    const error = new TypeError("the call is not a typed call");
    error.code = "INVALID_STATEMENT";
    throw error;
  }
  return markedHash(Buffer.from(instance, "hex"), "instance_hex");
}

const struct = (...payloads) => Buffer.concat(payloads.map(encodeNoritoField));
const frame = (payload, schema) => frameNoritoPayload(payload, schemaHashForTypeName(schema), COMPACT_LEN_FLAG);

function readBody(value, name) {
  const { networkId, instance, payerId, serial, cumulativeMs } = requireFields(value, BODY_FIELDS, name);
  const body = {
    networkId,
    network: Buffer.from(networkIdBytes(networkId, `${name}.networkId`)),
    instance: markedHash(instance, `${name}.instance`),
    payerId: normalizeAccountId(payerId, `${name}.payerId`),
    serial: u64(serial, `${name}.serial`),
    cumulativeMs: u64(cumulativeMs, `${name}.cumulativeMs`),
  };
  if (body.cumulativeMs === 0n) {
    refuse(VALUE_OUT_OF_RANGE, `${name}.cumulativeMs must acknowledge some service`, `${name}.cumulativeMs`);
  }
  return body;
}

const bodyPayload = (body) => struct(
  body.network,
  body.instance,
  encodeAccountIdValue(body.payerId, "payerId"),
  u64ToLittleEndianBuffer(body.serial),
  u64ToLittleEndianBuffer(body.cumulativeMs),
);

function bodyFrame(value) {
  const body = readBody(value, "voucherBody");
  return withNoritoCompactLengths(() => frame(bodyPayload(body), BODY_SCHEMA));
}

function readU64(payload, name) {
  const reader = new BufferReader(payload, name);
  const value = reader.readU64LE(name);
  reader.assertEof();
  return value;
}

function readVoucher(value) {
  if (!(value instanceof Uint8Array) || value.byteLength > VOUCHER_MAX_BYTES) {
    refuse(INVALID_OBJECT, `voucher must be a Uint8Array of at most ${VOUCHER_MAX_BYTES} bytes`, "voucher");
  }
  const input = Buffer.from(value);
  try {
    return withNoritoCompactLengths(() => {
      const { payload } = decodeNoritoFrame(input, "voucher", schemaHashForTypeName(VOUCHER_SCHEMA));
      const voucher = decodeStructFields(payload, "voucher", ["body", "signature"]);
      const fields = decodeStructFields(voucher.body, "voucher.body", BODY_FIELDS);
      const body = readBody({
        networkId: NetworkId.fromBytes(fields.networkId),
        instance: fields.instance,
        payerId: decodeAccountIdValue(fields.payerId, "voucher.body.payerId"),
        serial: readU64(fields.serial, "voucher.body.serial"),
        cumulativeMs: readU64(fields.cumulativeMs, "voucher.body.cumulativeMs"),
      }, "voucher.body");
      const signature = Buffer.from(voucher.signature);
      if (signature.byteLength !== SIGNATURE_BYTES) {
        throw new Error(`the signature must contain ${SIGNATURE_BYTES} bytes`);
      }
      // One encoding per voucher: trailing, padded and re-framed bytes differ here.
      if (!frame(struct(bodyPayload(body), signature), VOUCHER_SCHEMA).equals(input)) {
        throw new Error("the frame is not canonical");
      }
      return { frame: input, body, signature };
    });
  } catch (error) {
    return refuse(INVALID_OBJECT, `invalid Kaigi usage voucher: ${error.message}`, "voucher", error);
  }
}

/** @internal Source-level runtime facade; intentionally absent from package exports. */
export function _createKaigiSessionCallsV1(runtime) {
  const native = (name, ...input) => {
    const binding = resolveNativeRuntimeBinding(runtime);
    if (typeof binding[name] !== "function") throw new Error(`Native binding does not expose ${name}`);
    return binding[name](...input);
  };
  return Object.freeze({
    mediaKeyId(publicKey) {
      if (typeof publicKey !== "string" || publicKey.length === 0) {
        refuse(INVALID_STRING, "publicKey must be the canonical multihash text of a media key", "publicKey");
      }
      return bytes32(native("kaigiMediaKeyIdV1", publicKey), "mediaKeyId");
    },
    voucherPublicKey: (voucherKey) =>
      bytes32(native("kaigiVoucherPublicKeyV1", requireVoucherKey(voucherKey)), "voucherPublicKey"),
    voucherDigest: (body) => bytes32(native("kaigiVoucherDigestV1", bodyFrame(body)), "voucherDigest"),
    signVoucher: (body, voucherKey) =>
      readVoucher(native("signKaigiVoucherV1", bodyFrame(body), requireVoucherKey(voucherKey))).frame,
    verifyVoucher(voucher, voucherPublicKey) {
      const checked = readVoucher(voucher);
      native("verifyKaigiVoucherV1", checked.frame, bytes32(voucherPublicKey, "voucherPublicKey"));
      return checked;
    },
  });
}

/** The caller keeps this key for later vouchers, so it is lent to native code without a copy. */
function requireVoucherKey(value) {
  if (!(value instanceof Uint8Array) || value.byteLength !== 32) {
    refuse(INVALID_OBJECT, "voucherKey must contain exactly 32 bytes", "voucherKey");
  }
  return value;
}

const calls = /* @__PURE__ */ _createKaigiSessionCallsV1(defaultNativeRuntime);

/** Hash that names a media key in the roster, from the key's canonical multihash text. */
export function kaigiMediaKeyIdV1(publicKey) {
  return calls.mediaKeyId(publicKey);
}

/**
 * Create the Ed25519 key that signs one deposit's vouchers. It is not an account key.
 *
 * Use a new key for each deposit, keep its bytes under owner-only custody until the deposit is
 * closed, and overwrite them afterwards.
 */
export function generateKaigiVoucherKeyV1() {
  return globalThis.crypto.getRandomValues(new Uint8Array(32));
}

/** The public half of a voucher key, which the deposit names. */
export function kaigiVoucherPublicKeyV1(voucherKey) {
  return calls.voucherPublicKey(voucherKey);
}

/** Digest that a voucher key signs for one body. */
export function kaigiUsageVoucherDigestV1(body) {
  return calls.voucherDigest(body);
}

/**
 * Acknowledge service and return the canonical voucher frame, which the member sends to the host
 * off the ledger. The host keeps only the newest voucher.
 */
export function signKaigiUsageVoucherV1(body, voucherKey) {
  return calls.signVoucher(body, voucherKey);
}

/** Read one canonical voucher frame. This does not check the signature. */
export function decodeKaigiUsageVoucherV1(voucher) {
  const { body, signature } = readVoucher(voucher);
  const { networkId, instance, payerId, serial, cumulativeMs } = body;
  return Object.freeze({ networkId, instance, payerId, serial, cumulativeMs, signature });
}

/** Return only if the deposit's public voucher key signed exactly this voucher; throw otherwise. */
export function verifyKaigiUsageVoucherV1(voucher, voucherPublicKey) {
  calls.verifyVoucher(voucher, voucherPublicKey);
}

/** Vouch for the signer's media key in one call. Every change starts a new roster epoch. */
export function buildSetKaigiMediaKeyInstruction(options) {
  const { callId, mediaKeyId } = requireFields(options, ["callId", "mediaKeyId"], "setKaigiMediaKey");
  return {
    SetKaigiMediaKeyV1: {
      call_id: callIdJson(callId, "setKaigiMediaKey.callId"),
      media_key: canonicalHashLiteral(markedHash(mediaKeyId, "setKaigiMediaKey.mediaKeyId")),
    },
  };
}

/** Withdraw the signer's media key, which ends the signer's part in media. */
export function buildWithdrawKaigiMediaKeyInstruction(options) {
  const { callId } = requireFields(options, ["callId"], "withdrawKaigiMediaKey");
  return { SetKaigiMediaKeyV1: { call_id: callIdJson(callId, "withdrawKaigiMediaKey.callId"), media_key: null } };
}

/** Set the price of the call. Only the host can, and only once. */
export function buildSetKaigiTariffInstruction(options) {
  const { callId, tariff } = requireFields(options, ["callId", "tariff"], "setKaigiTariff");
  return {
    SetKaigiTariffV1: {
      call_id: callIdJson(callId, "setKaigiTariff.callId"),
      tariff: readKaigiTariffV1(tariff, "setKaigiTariff.tariff").json,
    },
  };
}

function buildDeposit(options, name, requireAmount) {
  const { callId, instance, tariff, voucherPublicKey, amount } =
    requireFields(options, ["callId", "instance", "tariff", "voucherPublicKey", "amount"], name);
  const { price, json } = readKaigiTariffV1(tariff, `${name}.tariff`);
  const deposit = quantity(amount, `${name}.amount`);
  requireAmount(deposit, price);
  return {
    FundKaigiUsageV1: {
      call_id: callIdJson(callId, `${name}.callId`),
      instance: canonicalHashLiteral(markedHash(instance, `${name}.instance`)),
      tariff: json,
      voucher_key: bytes32(voucherPublicKey, `${name}.voucherPublicKey`).toString("hex"),
      amount: deposit.toString(),
    },
  };
}

/**
 * Open a deposit that pays for service in one call. The host can take at most `amount`, only at
 * `tariff`, and only for service that the voucher key acknowledges.
 *
 * The ledger refuses a deposit whose instance or tariff differs from the stored one, and one that
 * does not cover a minute.
 */
export function buildFundKaigiUsageInstruction(options) {
  return buildDeposit(options, "fundKaigiUsage", (amount, price) => {
    if (!covers(amount, price)) {
      refuse(VALUE_OUT_OF_RANGE, "a first deposit must cover at least one minute", "fundKaigiUsage.amount");
    }
  });
}

/** Add any positive amount to the open deposit that names the same voucher key. */
export function buildTopUpKaigiUsageInstruction(options) {
  return buildDeposit(options, "topUpKaigiUsage", (amount) => {
    if (amount.mantissa === 0n) refuse(VALUE_OUT_OF_RANGE, "the amount must be positive", "topUpKaigiUsage.amount");
  });
}

/**
 * Claim payment with a member's newest voucher. The voucher must belong to this call and verify
 * under the public voucher key of the member's certified deposit.
 */
export function buildClaimKaigiUsageInstruction(options) {
  const { callId, networkId, instance, voucher, voucherPublicKey } = requireFields(
    options, ["callId", "networkId", "instance", "voucher", "voucherPublicKey"], "claimKaigiUsage",
  );
  const call_id = callIdJson(callId, "claimKaigiUsage.callId");
  const { body, signature } = calls.verifyVoucher(voucher, voucherPublicKey);
  if (
    !body.network.equals(Buffer.from(networkIdBytes(networkId, "claimKaigiUsage.networkId"))) ||
    !body.instance.equals(markedHash(instance, "claimKaigiUsage.instance"))
  ) {
    refuse(INVALID_OBJECT, "the voucher belongs to another network or call instance", "claimKaigiUsage.voucher");
  }
  return {
    ClaimKaigiUsageV1: {
      call_id,
      voucher: {
        body: {
          network: canonicalHashLiteral(body.network),
          instance: canonicalHashLiteral(body.instance),
          payer: body.payerId,
          serial: exactNumber(body.serial, "voucher.body.serial"),
          cumulative_ms: exactNumber(body.cumulativeMs, "voucher.body.cumulativeMs"),
        },
        signature: signature.toString("hex"),
      },
    },
  };
}

/**
 * Return the rest of a deposit to `payerId`, the member's original account, and close it. The host
 * can at any time; anyone can once the claim window has passed.
 */
export function buildRefundKaigiUsageInstruction(options) {
  const { callId, payerId } = requireFields(options, ["callId", "payerId"], "refundKaigiUsage");
  return {
    RefundKaigiUsageV1: {
      call_id: callIdJson(callId, "refundKaigiUsage.callId"),
      payer: normalizeAccountId(payerId, "refundKaigiUsage.payerId"),
    },
  };
}

/**
 * Remove a bounded part of a call that closed at least seven days ago. Its members can read it
 * until then. Repeat until the call is gone.
 */
export function buildPruneKaigiInstruction(options) {
  const { callId } = requireFields(options, ["callId"], "pruneKaigi");
  return { PruneKaigiV1: { call_id: callIdJson(callId, "pruneKaigi.callId") } };
}
