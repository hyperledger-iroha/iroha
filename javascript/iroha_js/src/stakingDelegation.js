import { NumericV1 } from "./numericV1.js";

// Reserved fields of iroha_data_model::nexus::DelegationContract.
const LIMIT = "delegation_limit_xor_minor";
const COMMISSION = "operator_commission_bps";

function exactInteger(value, minimum, maximum, context) {
  if (!(typeof value === "bigint" || Number.isSafeInteger(value))) {
    throw new TypeError(`${context} must be a bigint or a safe integer`);
  }
  const integer = BigInt(value);
  if (integer < minimum || integer > maximum) throw new RangeError(`${context} is out of range`);
  return integer;
}

/** Preserve the selected registration terms or a nominator's full signed consent. */
export function signedMetadata(metadata, delegation, label) {
  const values = metadata ?? {};
  if (typeof values !== "object" || ![Object.prototype, null].includes(Object.getPrototypeOf(values))) {
    throw new TypeError(`${label} metadata must be a plain object`);
  }
  if (Object.hasOwn(values, LIMIT) || Object.hasOwn(values, COMMISSION)) {
    throw new TypeError(`${label} metadata cannot contain reserved delegation fields`);
  }
  if (delegation === undefined || delegation === null) return { ...values };
  const keys = typeof delegation === "object" ? Reflect.ownKeys(delegation) : [];
  if (!keys.includes("commissionBps") || keys.some((key) => key !== "commissionBps" && key !== "limitXorMinor")) {
    throw new TypeError(`${label} delegation requires commissionBps and accepts only an optional limitXorMinor`);
  }
  const bounded = keys.includes("limitXorMinor");
  const commission = exactInteger(
    delegation.commissionBps, 0n, bounded ? 9_999n : 10_000n, `${label} delegation.commissionBps`,
  );
  const signed = { ...values, [COMMISSION]: Number(commission) };
  if (bounded) {
    signed[LIMIT] = exactInteger(delegation.limitXorMinor, 1n, (1n << 64n) - 1n, `${label} delegation.limitXorMinor`);
  }
  return signed;
}

/** Core also checks the total of active and pending nominations against this limit. */
export function checkNominationAmount(signed, amount) {
  if (!Object.hasOwn(signed, LIMIT)) return;
  const { mantissa, scale } = NumericV1.decodeQuantityJson(amount);
  if (mantissa * 1_000_000_000n > signed[LIMIT] * 10n ** BigInt(scale)) {
    throw new RangeError("nomination exceeds the signed delegation limit");
  }
}
