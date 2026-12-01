import { requireNetworkPrefix } from "./networkPrefix.js";
import { rejectType } from "./validationThrow.js";

const RESPONSE_FIELDS = [
  "canonical_id", "literal", "network_prefix", "error_correction", "modules", "qr_version", "svg",
];

/** Encode a single account ID as a path component. Torii checks the native I105 encoding. */
export function explorerAccountQrPath(accountId) {
  if (typeof accountId !== "string" || !accountId || accountId === "." || accountId === ".."
      || /[\s@/\\\p{Cc}\p{Cs}]/u.test(accountId)) {
    rejectType("accountId must be an exact I105 account path segment");
  }
  return `/v1/explorer/accounts/${encodeURIComponent(accountId)}/qr`;
}

/** Read Torii's account QR projection and bind both reported IDs to the requested account. */
export function normalizeExplorerAccountQr(record, accountId, expectedPrefix = null) {
  const context = "explorer account QR response";
  if (record === null || typeof record !== "object" || Array.isArray(record)
      || Object.keys(record).length !== RESPONSE_FIELDS.length
      || !RESPONSE_FIELDS.every((field) => Object.hasOwn(record, field))) {
    rejectType(`${context} has missing or unsupported fields`);
  }
  if (record.canonical_id !== accountId || record.literal !== accountId) {
    rejectType(`${context} does not match the requested account`);
  }
  const networkPrefix = requireNetworkPrefix(record.network_prefix, `${context}.network_prefix`);
  if (expectedPrefix !== null && networkPrefix !== expectedPrefix) {
    rejectType(`${context} does not match the configured network prefix`);
  }
  if (record.error_correction !== "M" || record.modules !== 192
      || !Number.isInteger(record.qr_version) || record.qr_version < 1 || record.qr_version > 40) {
    rejectType(`${context} has invalid QR parameters`);
  }
  if (typeof record.svg !== "string" || !/^<svg(?:\s|>)/u.test(record.svg)) {
    rejectType(`${context}.svg must start with an SVG root element`);
  }
  return {
    canonicalId: accountId,
    literal: accountId,
    networkPrefix,
    errorCorrection: record.error_correction,
    modules: record.modules,
    qrVersion: record.qr_version,
    svg: record.svg,
  };
}
