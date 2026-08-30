import { ensureCanonicalAccountId } from "./normalizers.js";

const EXPLORER_ACCOUNT_QR_RESPONSE_FIELDS = Object.freeze([
  "canonical_id",
  "literal",
  "network_prefix",
  "error_correction",
  "modules",
  "qr_version",
  "svg",
]);

const EXPLORER_ACCOUNT_QR_ERROR_CORRECTION = "M";
const EXPLORER_ACCOUNT_QR_DIMENSION_PX = 192;
const QR_VERSION_MIN = 1;
const QR_VERSION_MAX = 40;
const U16_MAX = 0xffff;

function requirePlainObject(value, context) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new TypeError(`${context} must be a plain object`);
  }
  const prototype = Object.getPrototypeOf(value);
  if (prototype !== Object.prototype && prototype !== null) {
    throw new TypeError(`${context} must be a plain object`);
  }
  return value;
}

function requireExactFields(record, fields, context) {
  const expected = new Set(fields);
  const unknown = Object.keys(record).find((field) => !expected.has(field));
  if (unknown !== undefined) {
    throw new TypeError(`${context} contains unknown field ${unknown}`);
  }
  const missing = fields.find(
    (field) => !Object.prototype.hasOwnProperty.call(record, field),
  );
  if (missing !== undefined) {
    throw new TypeError(`${context} is missing field ${missing}`);
  }
}

function requireExactNonEmptyString(value, context) {
  if (typeof value !== "string" || value.length === 0 || value.trim() !== value) {
    throw new TypeError(`${context} must be an exact non-empty string`);
  }
  return value;
}

function requireIntegerInRange(value, min, max, context) {
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new TypeError(`${context} must be an integer between ${min} and ${max}`);
  }
  return value;
}

/**
 * Normalize the exact Torii Explorer account-QR response shared by Node and browsers.
 *
 * The endpoint is intentionally a closed contract: additions or legacy spellings are
 * rejected until the SDK is updated alongside Torii.
 */
export function normalizeExplorerAccountQrResponse(
  payload,
  context = "explorer account qr response",
) {
  const record = requirePlainObject(payload, context);
  requireExactFields(record, EXPLORER_ACCOUNT_QR_RESPONSE_FIELDS, context);

  const canonicalIdInput = requireExactNonEmptyString(
    record.canonical_id,
    `${context}.canonical_id`,
  );
  const canonicalId = ensureCanonicalAccountId(
    canonicalIdInput,
    `${context}.canonical_id`,
  );
  if (canonicalId !== canonicalIdInput) {
    throw new TypeError(`${context}.canonical_id must use canonical I105 form`);
  }

  const literal = requireExactNonEmptyString(record.literal, `${context}.literal`);
  if (literal !== canonicalId) {
    throw new TypeError(`${context}.literal must equal canonical_id`);
  }

  const networkPrefix = requireIntegerInRange(
    record.network_prefix,
    1,
    U16_MAX,
    `${context}.network_prefix`,
  );
  if (record.error_correction !== EXPLORER_ACCOUNT_QR_ERROR_CORRECTION) {
    throw new TypeError(
      `${context}.error_correction must be ${EXPLORER_ACCOUNT_QR_ERROR_CORRECTION}`,
    );
  }
  if (record.modules !== EXPLORER_ACCOUNT_QR_DIMENSION_PX) {
    throw new TypeError(
      `${context}.modules must be ${EXPLORER_ACCOUNT_QR_DIMENSION_PX}`,
    );
  }
  const qrVersion = requireIntegerInRange(
    record.qr_version,
    QR_VERSION_MIN,
    QR_VERSION_MAX,
    `${context}.qr_version`,
  );
  const svg = requireExactNonEmptyString(record.svg, `${context}.svg`);
  if (!/^<svg(?:\s|>)/u.test(svg)) {
    throw new TypeError(`${context}.svg must start with an SVG root element`);
  }

  return {
    canonicalId,
    literal,
    networkPrefix,
    errorCorrection: EXPLORER_ACCOUNT_QR_ERROR_CORRECTION,
    modules: EXPLORER_ACCOUNT_QR_DIMENSION_PX,
    qrVersion,
    svg,
  };
}
