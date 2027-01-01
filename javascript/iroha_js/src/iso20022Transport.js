import { JSON_RESPONSE_MAX_BYTES } from "./toriiBoundedResponse.js";
import {
  createValidationError,
  ValidationErrorCode,
} from "./validationError.js";

const ISO_STATUS_VALUES = new Map([
  ["pending", "Pending"],
  ["accepted", "Accepted"],
  ["rejected", "Rejected"],
]);
const PACS002_STATUS_CODES = new Set(["ACTC", "ACSP", "ACSC", "ACWC", "PDNG", "RJCT"]);

function requireIsoNonEmptyString(value, context) {
  if (typeof value !== "string" || value.trim().length === 0) {
    throw createValidationError(
      ValidationErrorCode.INVALID_STRING,
      `${context} must be a non-empty string`,
      context,
    );
  }
  return value;
}

/** Normalize a Torii ISO lifecycle status label. */
function normalizeIsoStatus(value, context) {
  const status = requireIsoNonEmptyString(value, context).trim();
  const normalized = ISO_STATUS_VALUES.get(status.toLowerCase());
  if (!normalized) {
    throw new TypeError(
      `${context} must be one of ${[...ISO_STATUS_VALUES.values()].join(", ")}`,
    );
  }
  return normalized;
}

/** Normalize an ISO pacs.002 status code. */
function normalizePacs002Code(value, context) {
  const code = requireIsoNonEmptyString(value, context).trim().toUpperCase();
  if (!PACS002_STATUS_CODES.has(code)) {
    throw new TypeError(
      `${context} must be one of ${[...PACS002_STATUS_CODES.values()].join(", ")}`,
    );
  }
  return code;
}

/** Match the lifecycle pairs emitted by IsoMessageRecordV2::derived_status. */
export function normalizeIsoLifecycle(record, context, { optionalCode = false } = {}) {
  const status = normalizeIsoStatus(record.status, `${context}.status`);
  if (optionalCode && record.pacs002_code == null) return { status, pacs002_code: null };
  const code = normalizePacs002Code(record.pacs002_code, `${context}.pacs002_code`);
  const consistent = status === "Rejected" ? code === "RJCT"
    : status === "Accepted" ? code === "ACSP" || code === "ACSC"
    : code === "ACTC" || code === "ACSP" || code === "ACWC" || code === "PDNG";
  if (!consistent) throw new TypeError(`${context}.pacs002_code conflicts with status ${status}`);
  return { status, pacs002_code: code };
}

/** Normalize an optional ISO response string. */
export function normalizeIsoOptionalString(value, name, options = {}) {
  if (value === undefined || value === null) {
    return null;
  }
  if (typeof value !== "string") {
    throw new TypeError(`${name} must be a string or null`);
  }
  const trimmed = value.trim();
  if (!trimmed && !options.allowEmpty) {
    return null;
  }
  return trimmed;
}

/** Normalize a list of ISO response strings. */
export function normalizeIsoStringArray(value, name) {
  if (value === undefined || value === null) {
    return [];
  }
  if (!Array.isArray(value)) {
    throw new TypeError(`${name} must be an array of strings`);
  }
  return value.map((entry, index) => {
    if (typeof entry !== "string") {
      throw new TypeError(`${name}[${index}] must be a string`);
    }
    const normalized = entry.trim();
    if (!normalized) {
      throw new TypeError(`${name}[${index}] must be a non-empty string`);
    }
    return normalized;
  });
}

/** Require the catalog's exact lowercase profile identifier spelling. */
export function normalizeIsoProfile(value, path) {
  if (
    typeof value !== "string" ||
    value.length === 0 ||
    value.trim() !== value ||
    !/^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/u.test(value)
  ) {
    throw createValidationError(
      ValidationErrorCode.INVALID_STRING,
      `${path} must be a canonical lowercase profile id`,
      path,
    );
  }
  return value;
}

/** One-shot ISO 20022 submission transport shared by the public pacs methods. */
export async function submitIsoTransport(client, kind, body, options) {
  const response = await client._request("POST", `/v1/iso20022/${kind}`, {
    paymentResponseLabel: `ISO ${kind} submission`,
    headers: {
      "Content-Type": options.contentType ?? "application/xml",
      Accept: "application/json",
    },
    body,
    params: options.profile ? { profile: options.profile } : undefined,
    signal: options.signal,
    retryProfile: options.retryProfile,
    operatorSigningContext: options.operatorSigningContext,
    requireIsoOperatorAuth: true,
  });
  await client._expectStatus(response, [202], { signal: options.signal });
  return client._readBoundedLosslessIntegerJson(
    response, JSON_RESPONSE_MAX_BYTES, `ISO ${kind} submission`,
    { signal: options.signal, allowEmptyBody: true },
  );
}

/** One-shot ISO 20022 status transport; every call receives a fresh signature. */
export async function getIsoStatusTransport(client, messageId, options) {
  const response = await client._request(
    "GET",
    `/v1/iso20022/messages/${encodeURIComponent(messageId)}`,
    {
      paymentResponseLabel: "ISO status response",
      headers: { Accept: "application/json" },
      params: options.sender ? { sender: options.sender } : undefined,
      signal: options.signal,
      retryProfile: options.retryProfile,
      operatorSigningContext: options.operatorSigningContext,
      requireIsoOperatorAuth: true,
    },
  );
  await client._expectStatus(response, [200], { signal: options.signal });
  return client._readBoundedLosslessIntegerJson(
    response, JSON_RESPONSE_MAX_BYTES, "ISO status response",
    { signal: options.signal, allowEmptyBody: true },
  );
}
