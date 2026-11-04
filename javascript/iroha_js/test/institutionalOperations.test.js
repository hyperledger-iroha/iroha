import { test } from "node:test";
import assert from "node:assert/strict";
import { institutionalQueryRequest, institutionalResolveRequest, institutionalOperationalResponse } from "../src/institutionalOperations.js";
import { parseStrictLosslessIntegerJson } from "../src/strictLosslessJson.js";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";

// Transport-shape fixtures only. No native spec, quorum, finality or monetary proof is asserted.
const hash = "11".repeat(32);
const network = "native-configured-network-fixture";
const observation = () => ({ schema_version: 1, network_id: network, account_id: "exact-native-payer", observed_height: "42", observed_at_ms: "18446744073709551615", current_multisig_spec_base64: null });
const query = () => ({ schema_version: 1, account_id: "exact-native-payer", statuses: [{ kind: "Pending", content: null }], cursor: null, limit: 3 });
function cursor(request, after = hash) { return Buffer.from(JSON.stringify({ account_id: request.account_id, statuses: request.statuses, after_proposal_id: after })).toString("hex"); }

// Exact shared-native capture, including the opaque canonical cancellation wrapper.
// Structural originals only; no certified finality or monetary execution is claimed.
const nativeBytes = readFileSync(new URL("./fixtures/institutional_operations_native_vectors_v1.json", import.meta.url));
assert.equal(createHash("sha256").update(nativeBytes).digest("hex"), "c18bb4e51c7fbd9d30303e386030f862d4085d00061eb03d1c7b396b1179909c");
const native = JSON.parse(nativeBytes);
for (const name of ["original_response", "cancellation_response"]) {
  test(`exact native ${name} retains the required unit status content`, () => {
    const response = native[name];
    const request = institutionalResolveRequest({ schema_version: 1,
      account_id: response.observation.account_id, proposal_id: response.proposal.proposal_id,
      cancellation_proposal_id: response.cancellation?.proposal_id ?? null });
    const accepted = institutionalOperationalResponse(response, request, response.observation.network_id, false);
    assert.deepEqual(accepted.proposal.status, { kind: "Pending", content: null });
    if (response.cancellation !== null) assert.equal(accepted.cancellation.native_base64, response.cancellation.native_base64);
  });
}
test("all native unit status variants require null content in requests and cursor bindings", () => {
  const statuses = ["Pending", "Executed", "Canceled", "Expired"].map(kind => ({ kind, content: null }));
  const request = institutionalQueryRequest({ ...query(), statuses });
  assert.deepEqual(request.statuses, statuses);
  const next = cursor(request);
  assert.deepEqual(institutionalQueryRequest({ ...request, cursor: next }).statuses, statuses);
  for (const kind of statuses.map(value => value.kind)) {
    for (const bad of [{ kind }, { kind, content: {} }, { kind, content: 0 }, { kind, content: "" }, { kind, content: null, unknown: true }]) {
      assert.throws(() => institutionalQueryRequest({ ...query(), statuses: [bad] }));
      const response = structuredClone(native.original_response);
      response.proposal.status = bad;
      assert.throws(() => institutionalOperationalResponse(response, {
        schema_version: 1, account_id: response.observation.account_id,
        proposal_id: response.proposal.proposal_id, cancellation_proposal_id: null,
      }, response.observation.network_id, false));
    }
  }
  assert.throws(() => institutionalQueryRequest({ ...query(), statuses: [{ kind: "Approved", content: null }] }));
});

test("ordinary absence is explicit and lossless, never terminal status", () => {
  const request = institutionalResolveRequest({ schema_version: 1, account_id: "exact-native-payer", proposal_id: hash, cancellation_proposal_id: null });
  const response = institutionalOperationalResponse({ observation: observation(), proposal: null, cancellation: null }, request, network, false);
  assert.equal(response.proposal, null);
  assert.equal(response.observation.observed_at_ms, "18446744073709551615");
  assert(Object.isFrozen(response));
  assert.throws(() => institutionalOperationalResponse({ observation: observation() }, request, network, false));
  assert.throws(() => institutionalOperationalResponse({ observation: observation(), proposal: null, cancellation: null, executed: true }, request, network, false));
});
test("bounded scan cursor is bound to exact payer and filter, without an empty-page absence claim", () => {
  const request = institutionalQueryRequest(query());
  const next = cursor(request);
  const result = institutionalOperationalResponse({ observation: observation(), proposals: [], next_cursor: next }, request, network, true);
  assert.equal(result.next_cursor, next);
  const continuation = institutionalQueryRequest({ ...query(), cursor: next });
  assert.equal(continuation.cursor, next);
  assert.throws(() => institutionalQueryRequest({ ...query(), account_id: "other-payer", cursor: next }));
  assert.throws(() => institutionalQueryRequest({ ...query(), statuses: [{ kind: "Canceled", content: null }], cursor: next }));
  assert.throws(() => institutionalOperationalResponse({ observation: observation(), proposals: [], next_cursor: next }, continuation, network, true));
});
test("closed request refuses unknown, missing, duplicate filter and accessor fields", () => {
  assert.throws(() => institutionalQueryRequest({ ...query(), authority: "issuer" }));
  const missing = query(); delete missing.cursor; assert.throws(() => institutionalQueryRequest(missing));
  assert.throws(() => institutionalQueryRequest({ ...query(), statuses: [{ kind: "Pending", content: null }, { kind: "Pending", content: null }] }));
  assert.throws(() => institutionalQueryRequest({ ...query(), limit: 33 }));
  const getter = query(); Object.defineProperty(getter, "account_id", { enumerable: true, get() { throw new Error("must not run"); } });
  assert.throws(() => institutionalQueryRequest(getter), /data field/);
});
test("transport parser rejects duplicate JSON before closed DTO validation", () => {
  assert.throws(() => parseStrictLosslessIntegerJson('{"observation":null,"observation":{}}', "operational response"), /duplicate/);
});
test("wrong observed payer/network, noncanonical coordinates and spec base64 are refused", () => {
  const request = institutionalQueryRequest(query());
  for (const changed of [
    { ...observation(), account_id: "other" },
    { ...observation(), network_id: "other" },
    { ...observation(), observed_height: "00" },
    { ...observation(), observed_at_ms: "18446744073709551616" },
    { ...observation(), current_multisig_spec_base64: "YQ" },
    { ...observation(), current_multisig_spec_base64: "YQ===" },
  ]) assert.throws(() => institutionalOperationalResponse({ observation: changed, proposals: [], next_cursor: null }, request, network, true));
  assert.throws(() => institutionalResolveRequest({ schema_version: 1, account_id: "exact-native-payer", proposal_id: "00".repeat(32) }));
});

test("cancellation point lookup is explicit and rejects invented or oversized originals", () => {
  const base = { schema_version: 1, account_id: "exact-native-payer", proposal_id: hash };
  assert.throws(() => institutionalResolveRequest(base));
  assert.throws(() => institutionalResolveRequest({ ...base, cancellation_proposal_id: "00".repeat(32) }));
  const request = institutionalResolveRequest({ ...base, cancellation_proposal_id: hash });
  assert.equal(request.cancellation_proposal_id, hash);
  assert.throws(() => institutionalOperationalResponse({ observation: observation(), proposal: null }, request, network, false));
  const offered = { proposal_id: hash, instructions_hash_hex: hash, native_base64: "YQ==" };
  assert.throws(() => institutionalOperationalResponse({ observation: observation(), proposal: null, cancellation: offered }, request, network, false));
  assert.equal(institutionalOperationalResponse({ observation: observation(), proposal: null, cancellation: null }, request, network, false).cancellation, null);
});

test("transport preserves exact opaque native wrapper bytes and enforces closed binding fields", () => {
  // Deliberately structural text/base64 values: native frame admission is tested in Rust,
  // not replaced by this browser JSON transport test.
  const request = institutionalResolveRequest({ schema_version: 1, account_id: "exact-native-payer", proposal_id: hash, cancellation_proposal_id: hash });
  const terms = { schema_version: 1, network_id: network, selector_definition_id: hash, selector_hash: hash,
    execution_expectation: { bindings: [], services_profile: hash, kernel: hash, commitment_profile: hash, definitions: [], exact_bindings: true },
    account_id: request.account_id, multisig_spec_hash: hash, source_asset_id: "native-source", destination_account_id: "native-beneficiary", principal_minor_units: "1",
    fee_source_asset_id: "native-fee-source", fee_destination_asset_id: "native-treasury", pricing_policy_hash: hash, pricing_policy_revision: "1", billing_month_start_ms: "1", fee_minor_units: "1", expires_at_ms: "9007199254740993" };
  const proposal = { schema_version: 1, proposal_id: hash, proposal_nonce: hash, terms, original_multisig_spec: "YQ==", terms_hash: hash, proposer: "native-maker", proposal_transaction_hash: hash, proposed_at_ms: "1", proposal_expires_at_ms: "9007199254740993", approvals: ["native-maker"], status: { kind: "Pending", content: null } };
  const cancellation = { proposal_id: hash, instructions_hash_hex: hash, native_base64: "YQ==" };
  const accepted = institutionalOperationalResponse({ observation: observation(), proposal, cancellation }, request, network, false);
  assert.equal(accepted.cancellation.native_base64, "YQ==");
  assert.equal(accepted.proposal.terms.expires_at_ms, "9007199254740993");
  for (const changed of [
    { ...cancellation, proposal_id: "22".repeat(32) },
    { ...cancellation, native_base64: "YQ" },
    { ...cancellation, native_base64: "" },
    { ...cancellation, native_base64: "A".repeat(87385) },
    { ...cancellation, instructions_hash_hex: "00".repeat(32) },
    { ...cancellation, native_json: {} },
  ]) assert.throws(() => institutionalOperationalResponse({ observation: observation(), proposal, cancellation: changed }, request, network, false));
  assert.throws(() => institutionalOperationalResponse({ observation: observation(), proposal, cancellation }, { ...request, cancellation_proposal_id: null }, network, false));
});
