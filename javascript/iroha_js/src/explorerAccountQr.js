import { AccountIdBytes } from "./accountIdCommitment.js";
import { requireNetworkPrefix } from "./networkPrefix.js";
import { rejectType } from "./validationThrow.js";

// The renderer emits at most 177² short path commands for a version-40 QR.
export const EXPLORER_ACCOUNT_QR_MAX_BYTES = 1024 * 1024;

const RESPONSE_FIELDS = [
  "canonical_id", "literal", "network_prefix", "error_correction", "modules", "qr_version", "svg",
];

/** Bind the exact I105 path to its decoded network, including numeric sentinels. */
export function explorerAccountQrRequest(accountId, expectedPrefix = null) {
  let parsed;
  try {
    parsed = AccountIdBytes.fromI105(accountId);
  } catch {
    rejectType("accountId must be an exact I105 account path segment");
  }
  if (expectedPrefix !== null && parsed.discriminant !== expectedPrefix) {
    rejectType("accountId does not match the configured network prefix");
  }
  return {
    accountId,
    networkPrefix: parsed.discriminant,
    path: `/v1/explorer/accounts/${encodeURIComponent(accountId)}/qr`,
  };
}

/** Read Torii's account QR projection and bind both reported IDs to the requested account. */
export function normalizeExplorerAccountQr(record, request) {
  const context = "explorer account QR response";
  if (record === null || typeof record !== "object" || Array.isArray(record)
      || Object.keys(record).length !== RESPONSE_FIELDS.length
      || !RESPONSE_FIELDS.every((field) => Object.hasOwn(record, field))) {
    rejectType(`${context} has missing or unsupported fields`);
  }
  if (record.canonical_id !== request.accountId || record.literal !== request.accountId) {
    rejectType(`${context} does not match the requested account`);
  }
  const networkPrefix = requireNetworkPrefix(record.network_prefix, `${context}.network_prefix`);
  if (networkPrefix !== request.networkPrefix) {
    rejectType(`${context} does not match the account network prefix`);
  }
  if (record.error_correction !== "M" || record.modules !== 192
      || !Number.isInteger(record.qr_version) || record.qr_version < 1 || record.qr_version > 40) {
    rejectType(`${context} has invalid QR parameters`);
  }
  if (typeof record.svg !== "string" || !/^<svg(?:[ \t\r\n>]|\/>)/u.test(record.svg)) {
    rejectType(`${context}.svg must start with an SVG root element`);
  }
  return {
    canonicalId: request.accountId,
    literal: request.accountId,
    networkPrefix,
    errorCorrection: record.error_correction,
    modules: record.modules,
    qrVersion: record.qr_version,
    svg: record.svg,
  };
}
