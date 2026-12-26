import { AccountIdBytes } from "./accountIdCommitment.js";
import { requireNetworkPrefix } from "./networkPrefix.js";
import { rejectType } from "./validationThrow.js";

const RESPONSE_FIELDS = [
  "canonical_id", "literal", "network_prefix", "error_correction", "modules", "qr_version", "svg",
];

// Account commitments fit versions 5 through 10 at level M including UTF-8 ECI 26.
const CAPACITIES = [83, 105, 121, 151, 179, 212];

/** Encode one exact I105 path component for the account QR read. */
export function explorerAccountQrPath(accountId) {
  if (typeof accountId !== "string" || accountId.length < 67 || accountId.length > 72) {
    rejectType("accountId must be an exact I105 account path segment");
  }
  try {
    const { id, discriminant } = AccountIdBytes.fromI105(accountId);
    if (id.toI105(discriminant) !== accountId) rejectType("noncanonical accountId");
  } catch (cause) {
    rejectType("accountId must be an exact I105 account path segment", { cause });
  }
  return `/v1/explorer/accounts/${encodeURIComponent(accountId)}/qr`;
}

// Check Torii's single path and four-module quiet zone. This is a layout
// check only. Wallets must review the actual decoded recipient before payment.
function matchesSvg(svg, version) {
  const width = 17 + 4 * version;
  const total = width + 8;
  const start = '<svg xmlns="http://www.w3.org/2000/svg" width="192" height="192" ' +
    `viewBox="0 0 ${total} ${total}" shape-rendering="crispEdges">` +
    '<rect width="100%" height="100%" fill="#FFFFFF"/><path d="';
  const end = '" fill="#000000"/></svg>';
  if (typeof svg !== "string" || !svg.startsWith(start) || !svg.endsWith(end)) return false;
  const square = /M([1-9][0-9]?),([1-9][0-9]?)h1v1h-1z/y;
  square.lastIndex = start.length;
  let last = -1;
  while (square.lastIndex < svg.length - end.length) {
    const match = square.exec(svg);
    if (!match) return false;
    const x = Number(match[1]) - 4;
    const y = Number(match[2]) - 4;
    const index = y * width + x;
    if (x < 0 || x >= width || y < 0 || y >= width || index <= last) return false;
    last = index;
  }
  return last >= 0;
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
  if (AccountIdBytes.fromI105(accountId).discriminant !== networkPrefix) {
    rejectType(`${context} has an inconsistent network prefix`);
  }
  const bytes = new TextEncoder().encode(accountId).length;
  const index = CAPACITIES.findIndex((capacity) => bytes <= capacity);
  if (record.error_correction !== "M" || record.modules !== 192
      || index < 0 || record.qr_version !== index + 5) {
    rejectType(`${context} has invalid QR parameters`);
  }
  if (!matchesSvg(record.svg, record.qr_version)) {
    rejectType(`${context}.svg must match Torii's account QR layout`);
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
