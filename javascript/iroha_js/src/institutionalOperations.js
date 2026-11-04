// Closed ordinary operational JSON only. No proof, native signing codec or I105 parser.
import { Buffer } from "buffer";
import { parseStrictLosslessIntegerJson } from "./strictLosslessJson.js";

export const INSTITUTIONAL_OPERATIONS_MAX_BYTES = 256 * 1024;
const statuses = ["Pending", "Executed", "Canceled", "Expired"];
function object(value, keys, label) {
  if (value === null || typeof value !== "object" || Array.isArray(value) || ![Object.prototype, null].includes(Object.getPrototypeOf(value))) throw new TypeError(`${label} must be plain JSON`);
  const actual = Reflect.ownKeys(value);
  if (actual.length !== keys.length || actual.some(key => typeof key !== "string" || !keys.includes(key))) throw new TypeError(`${label} fields differ`);
  for (const key of keys) {
    const member = Object.getOwnPropertyDescriptor(value, key);
    if (!member?.enumerable || !("value" in member)) throw new TypeError(`${label}.${key} must be a data field`);
  }
  return value;
}
function text(value, label) {
  if (typeof value !== "string" || !value.length || value.length > 4096 || value.trim() !== value) throw new TypeError(`${label} must be exact nonempty text`);
  return value;
}
function hash(value, label) {
  if (typeof value !== "string" || !/^[0-9a-f]{64}$/u.test(value) || (parseInt(value.slice(-2), 16) & 1) !== 1) throw new TypeError(`${label} must be an exact marked native lowercase hash`);
  return value;
}
function definition(value, label) {
  if (typeof value !== "string" || !/^[0-9a-f]{64}$/u.test(value)) throw new TypeError(`${label} must be an exact native definition ID`);
  return value;
}
function occurrence(value, label) {
  definition(value, label);
  if (/^0{64}$/u.test(value)) throw new TypeError(`${label} must be nonzero`);
  return value;
}
function decimal(value, label) {
  if (typeof value !== "string" || !/^(0|[1-9][0-9]{0,19})$/u.test(value) || BigInt(value) > 18446744073709551615n) throw new TypeError(`${label} must be canonical uint64 text`);
  return value;
}
function base64(value, maximum, label) {
  if (typeof value !== "string" || value.length > Math.ceil(maximum / 3) * 4 || Buffer.from(value, "base64").toString("base64") !== value || Buffer.from(value, "base64").length > maximum) throw new TypeError(`${label} must be bounded canonical padded base64`);
}
function status(value) {
  object(value, ["kind", "content"], "institutional status");
  if (value.content !== null) throw new TypeError("institutional status content must be null");
  const index = statuses.indexOf(value.kind);
  if (index < 0) throw new TypeError("unknown institutional lifecycle status");
  return index;
}
function array(value, maximum, label) {
  if (!Array.isArray(value) || value.length > maximum || Reflect.ownKeys(value).length !== value.length + 1) throw new TypeError(`${label} must be a bounded dense array`);
}
function freeze(value) {
  if (value && typeof value === "object") { for (const child of Object.values(value)) freeze(child); Object.freeze(value); }
  return value;
}
function cursor(value, request) {
  if (value === null) return null;
  if (typeof value !== "string" || value.length > 4096 || value.length % 2 || !/^[0-9a-f]+$/u.test(value)) throw new TypeError("invalid institutional cursor");
  const bytes = Buffer.from(value, "hex");
  const decoded = parseStrictLosslessIntegerJson(new TextDecoder("utf-8", { fatal: true }).decode(bytes), "institutional cursor");
  object(decoded, ["account_id", "statuses", "after_proposal_id"], "institutional cursor");
  if (decoded.account_id !== request.account_id || JSON.stringify(decoded.statuses) !== JSON.stringify(request.statuses)) throw new TypeError("institutional cursor changed payer/filter");
  return hash(decoded.after_proposal_id, "cursor occurrence");
}
export function institutionalQueryRequest(value) {
  object(value, ["schema_version", "account_id", "statuses", "cursor", "limit"], "institutional query");
  if (value.schema_version !== 1 || !Number.isInteger(value.limit) || value.limit < 1 || value.limit > 32) throw new TypeError("institutional query schema/count invalid");
  text(value.account_id, "payer"); array(value.statuses, 4, "statuses");
  let previous = -1;
  if (!value.statuses.length) throw new TypeError("institutional filter cannot be empty");
  for (const member of value.statuses) { const next = status(member); if (next <= previous) throw new TypeError("institutional filter must use unique native order"); previous = next; }
  cursor(value.cursor, value);
  return { schema_version: 1, account_id: value.account_id, statuses: value.statuses.map(member => ({ kind: member.kind, content: null })), cursor: value.cursor, limit: value.limit };
}
export function institutionalResolveRequest(value) {
  object(value, ["schema_version", "account_id", "proposal_id", "cancellation_proposal_id"], "institutional resolve");
  if (value.schema_version !== 1) throw new TypeError("institutional resolve schema invalid");
  return { schema_version: 1, account_id: text(value.account_id, "payer"), proposal_id: hash(value.proposal_id, "proposal_id"), cancellation_proposal_id: value.cancellation_proposal_id === null ? null : occurrence(value.cancellation_proposal_id, "cancellation_proposal_id") };
}
function observation(value, payer, expectedNetworkLiteral) {
  object(value, ["schema_version", "network_id", "account_id", "observed_height", "observed_at_ms", "current_multisig_spec_base64"], "institutional observation");
  if (value.schema_version !== 1 || value.account_id !== payer || value.network_id !== expectedNetworkLiteral) throw new TypeError("institutional observation changed network/payer/schema");
  if (decimal(value.observed_height, "observed_height") === "0") throw new TypeError("operational observation requires a committed height");
  decimal(value.observed_at_ms, "observed_at_ms");
  if (value.current_multisig_spec_base64 !== null) base64(value.current_multisig_spec_base64, 8192, "current spec");
}
function original(value, payer, network) {
  object(value, ["schema_version", "proposal_id", "proposal_nonce", "terms", "original_multisig_spec", "terms_hash", "proposer", "proposal_transaction_hash", "proposed_at_ms", "proposal_expires_at_ms", "approvals", "status"], "institutional original");
  if (value.schema_version !== 1) throw new TypeError("institutional original schema invalid");
  for (const key of ["proposal_id", "terms_hash", "proposal_transaction_hash"]) hash(value[key], key);
  definition(value.proposal_nonce, "proposal_nonce");
  base64(value.original_multisig_spec, 8192, "original spec");
  text(value.proposer, "proposer"); decimal(value.proposed_at_ms, "proposed_at_ms"); decimal(value.proposal_expires_at_ms, "proposal_expires_at_ms");
  array(value.approvals, 8192, "approvals"); for (const account of value.approvals) text(account, "approval account");
  if (new Set(value.approvals).size !== value.approvals.length || !value.approvals.includes(value.proposer)) throw new TypeError("original approval identities are inconsistent");
  status(value.status);
  const terms = object(value.terms, ["schema_version", "network_id", "selector_definition_id", "selector_hash", "execution_expectation", "account_id", "multisig_spec_hash", "source_asset_id", "destination_account_id", "principal_minor_units", "fee_source_asset_id", "fee_destination_asset_id", "pricing_policy_hash", "pricing_policy_revision", "billing_month_start_ms", "fee_minor_units", "expires_at_ms"], "institutional terms");
  if (terms.schema_version !== 1 || terms.network_id !== network || terms.account_id !== payer) throw new TypeError("original terms changed native payer/network");
  for (const key of ["selector_hash", "multisig_spec_hash", "pricing_policy_hash"]) hash(terms[key], key);
  definition(terms.selector_definition_id, "selector definition");
  for (const key of ["source_asset_id", "destination_account_id", "fee_source_asset_id", "fee_destination_asset_id"]) text(terms[key], key);
  for (const key of ["principal_minor_units", "pricing_policy_revision", "billing_month_start_ms", "fee_minor_units", "expires_at_ms"]) decimal(terms[key], key);
  const expectation = object(terms.execution_expectation, ["bindings", "services_profile", "kernel", "commitment_profile", "definitions", "exact_bindings"], "original expectation");
  if (expectation.exact_bindings !== true) throw new TypeError("original expectation must retain exact bindings");
  for (const key of ["services_profile", "kernel", "commitment_profile"]) definition(expectation[key], key);
  array(expectation.definitions, 8192, "definitions"); for (const member of expectation.definitions) definition(member, "definition");
  array(expectation.bindings, 8192, "bindings");
  for (const member of expectation.bindings) { object(member, ["wire_id", "interface", "implementation"], "binding"); text(member.wire_id, "wire_id"); definition(member.interface, "interface"); definition(member.implementation, "implementation"); }
  // Native shared preparation recomputes the exact occurrence/terms/spec hashes and quorum.
  // This browser transport reader deliberately does not implement a second native codec.
}
export function institutionalOperationalResponse(value, request, expectedNetworkLiteral, isPage) {
  text(expectedNetworkLiteral, "configured native network");
  object(value, isPage ? ["observation", "proposals", "next_cursor"] : ["observation", "proposal", "cancellation"], "institutional operational response");
  observation(value.observation, request.account_id, expectedNetworkLiteral);
  if (isPage) {
    array(value.proposals, request.limit, "proposal page");
    let previous = cursor(request.cursor, request);
    for (const row of value.proposals) {
      original(row, request.account_id, expectedNetworkLiteral);
      if ((previous !== null && row.proposal_id <= previous) || !request.statuses.some(member => member.kind === row.status.kind)) throw new TypeError("institutional page is unordered or outside its filter");
      previous = row.proposal_id;
    }
    const next = cursor(value.next_cursor, request);
    const after = cursor(request.cursor, request);
    if (next !== null && ((after !== null && next <= after) || (previous !== null && next < previous))) throw new TypeError("institutional cursor does not advance");
  } else if (value.proposal !== null) {
    original(value.proposal, request.account_id, expectedNetworkLiteral);
    if (value.proposal.proposal_id !== request.proposal_id) throw new TypeError("institutional resolve substituted occurrence");
  }
  if (!isPage && value.cancellation !== null) {
    const cancellation = object(value.cancellation, ["proposal_id", "instructions_hash_hex", "native_base64"], "institutional cancellation original");
    if (value.proposal === null || request.cancellation_proposal_id === null || occurrence(cancellation.proposal_id, "cancellation occurrence") !== request.cancellation_proposal_id) throw new TypeError("cancellation response substituted or added an original");
    hash(cancellation.instructions_hash_hex, "cancellation instruction fingerprint");
    if (!cancellation.native_base64) throw new TypeError("cancellation native original cannot be empty");
    base64(cancellation.native_base64, 64 * 1024, "cancellation native original");
    // Native shared preparation decodes this exact frame and binds the sole Cancel target.
    // The browser never reconstructs a native original from lossy generic multisig JSON.
  }
  return freeze(value);
}
