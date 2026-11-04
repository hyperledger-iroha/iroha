import { readFileSync } from "node:fs";
import { verifiedPageFromProjection, inactiveRuntime } from "./helpers/validationFeePageV2.js";
// Mocked native-owner contract tests: transport tokens grant no cryptographic authority.
import assert from "node:assert/strict";
import test from "node:test";
import { createValidationFeeConsensusApi, normalizeValidationFeeCheckpointV1, VALIDATION_FEE_VERIFIED_PAGE_MAX_JSON_BYTES } from "../src/validationFeeConsensus.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { NetworkId } from "../src/networkId.js";
import { ToriiClient } from "../src/toriiClient.js";
import { exactKeys } from "../src/validationFeeTrust.js";

const anchor = Buffer.from([100, 57]);
const promoted = Buffer.from([127, 189]);
const binding = {
  schema: "iroha.validation-fee-ledger-binding.v1",
  networkId: NetworkId.fromBytes(Buffer.alloc(32, 0x13)),
  policyChainGenesisHash: "35".repeat(32),
  checkpoint: { checkpointNorito: anchor },
};
function projection(changes = {}) {
  return {
    schema: "iroha.validation_fee.verified_policy_projection.v2", version: 2, ...inactiveRuntime(),
    network_id: binding.networkId.toString(), policy_chain_genesis_hash: binding.policyChainGenesisHash,
    registry_hash: "79".repeat(32), head_policy_version: 1, head_policy_hash: "ab".repeat(32),
    current_policy: null, conversion_policy: null,
    trusted_checkpoint_height: 100, trusted_checkpoint_context_id: "57".repeat(32),
    evaluated_block_height: 127, evaluated_context_id: "bd".repeat(32), evaluated_block_hash: "df".repeat(32),
    observed_ledger_tip_height: 190, more_available: true, ...changes,
  };
}
function api(verify, encode = () => Buffer.of(8)) {
  return createValidationFeeConsensusApi(createNativeRuntime({
    connectNoritoBridgeAbiVersion: () => 34,
    validationFeeCurrentPolicyProofRequestV2: encode,
    validationFeeVerifyCurrentPolicyProofV2: verify,
  }));
}
function check(owner) {
  return owner.verifyValidationFeeCurrentPolicyProofV2(Buffer.of(9), binding, binding.checkpoint, 753);
}

test("exact policy fields do not depend on declaration or object insertion order", () => {
  const expected = Object.freeze(["revision", "binding", "authority", "lifecycle_seal_hash"]);
  for (const fields of [expected, [...expected].reverse(), [...expected].sort()]) {
    const value = Object.fromEntries(fields.map((field) => [field, null]));
    assert.doesNotThrow(() => exactKeys(value, expected, "conversion policy"));
    assert.throws(() => exactKeys({ ...value, unknown: null }, expected, "conversion policy"));
    for (const field of expected) {
      const incomplete = { ...value };
      delete incomplete[field];
      assert.throws(() => exactKeys(incomplete, expected, "conversion policy"));
    }
  }
  assert.deepEqual(expected, ["revision", "binding", "authority", "lifecycle_seal_hash"]);
  assert.throws(() => exactKeys({ revision: 1, binding: null }, ["revision", "revision"], "conversion policy"));
});

test("full checkpoint bytes retain private immutable copies and exact subview bounds", () => {
  const bytes = Uint8Array.from([0, 100, 57, 0]);
  const checkpoint = normalizeValidationFeeCheckpointV1({ checkpointNorito: new DataView(bytes.buffer, 1, 2) });
  bytes.fill(0);
  checkpoint.checkpointNorito.fill(0);
  assert.deepEqual(checkpoint.checkpointNorito, anchor);
  assert.equal(Object.isFrozen(checkpoint), true);
  const owner = api(() => assert.fail("request must not verify a response"), (checkpointNorito) => {
    assert.deepEqual(checkpointNorito, anchor);
    return Buffer.of(8);
  });
  assert.deepEqual(owner.encodeValidationFeeCurrentPolicyProofRequestV2(checkpoint), Buffer.of(8));
});

test("retired scalar checkpoints and unbounded bytes fail before the native owner", () => {
  const owner = api(() => assert.fail("must not verify"), () => assert.fail("must not encode"));
  for (const checkpoint of [
    { height: 100, contextId: "57".repeat(32) },
    { checkpointNorito: anchor, height: 100 },
    { checkpointNorito: "0064" },
    { checkpointNorito: Buffer.alloc(0) },
    { checkpointNorito: new Uint8Array(68 * 1024 * 1024 + 1) },
  ]) assert.throws(() => owner.encodeValidationFeeCurrentPolicyProofRequestV2(checkpoint),
    /must contain exactly|ArrayBuffer|must contain 1/u);
});

test("fee verification forwards the complete pinned checkpoint and retains only actual native promotion", () => {
  const nativePromotion = Buffer.from(promoted);
  const owner = api((proof, network, genesis, checkpointNorito, prefix) => {
    assert.deepEqual(proof, Buffer.of(9));
    assert.deepEqual(network, Buffer.from(binding.networkId.toBytes()));
    assert.deepEqual(genesis, Buffer.from(binding.policyChainGenesisHash, "hex"));
    assert.deepEqual(checkpointNorito, anchor);
    assert.equal(prefix, 753);
    return { pageJson: JSON.stringify(verifiedPageFromProjection(projection())), promotedCheckpointNorito: nativePromotion };
  });
  const bytes = Uint8Array.from([0, 9, 0]);
  const result = owner.verifyValidationFeeCurrentPolicyProofV2(new DataView(bytes.buffer, 1, 1), binding, binding.checkpoint, 753);
  nativePromotion.fill(0);
  result.promotedCheckpoint.checkpointNorito.fill(0);
  assert.deepEqual(result.promotedCheckpoint.checkpointNorito, promoted);
  assert.equal(result.page.projection.evaluated_block_height, 127n);
  assert.equal(Object.isFrozen(result.page.projection), true);
  assert.equal(Object.isFrozen(result), true);
});

test("a projection alone never synthesizes a checkpoint and a native refusal propagates", () => {
  for (const result of [
    JSON.stringify(projection()),
    { pageJson: JSON.stringify(verifiedPageFromProjection(projection())) },
    { pageJson: JSON.stringify(verifiedPageFromProjection(projection())), promotedCheckpointNorito: Buffer.alloc(0) },
  ]) assert.throws(() => check(api(() => result)), /plain object|must contain exactly|must contain 1/u);
  const refusal = new Error("native exact pinned decision rejected");
  assert.throws(() => check(api(() => { throw refusal; })), (error) => error === refusal);
});

test("verified projections require both explicit policy fields", () => {
  for (const field of ["current_policy", "conversion_policy"]) {
    const incomplete = projection();
    delete incomplete[field];
    assert.throws(() => check(api(() => ({
      pageJson: JSON.stringify(verifiedPageFromProjection(incomplete)), promotedCheckpointNorito: promoted,
    }))), /verified projection must contain exactly/u);
  }
});

test("verified page metadata cannot regress or change immutable deployment bindings", () => {
  for (const changes of [
    { network_id: NetworkId.fromBytes(Buffer.alloc(32, 7)).toString() },
    { policy_chain_genesis_hash: "79".repeat(32) },
    { trusted_checkpoint_context_id: "02".repeat(32) },
    { evaluated_block_height: 99 }, { evaluated_block_height: 100 },
    { observed_ledger_tip_height: 126 }, { more_available: false },
  ]) assert.throws(() => check(api(() => ({
    pageJson: JSON.stringify(verifiedPageFromProjection(projection(changes))), promotedCheckpointNorito: promoted,
  }))), /immutable binding|canonical Iroha hash marker|did not advance/u);
});

test("catch-up passes native-promoted bytes to the next page without scalar reconstruction", async () => {
  const visited = [];
  const receiver = {
    async getValidationFeeCurrentPolicyProofPage(_binding, checkpoint) {
      visited.push(checkpoint.checkpointNorito);
      const first = visited.length === 1;
      return {
        proofNorito: Buffer.of(9),
        page: { trusted_checkpoint_height: first ? "100" : "127", evaluated_block_height: first ? "127" : "190", more_available: first, projection: first ? null : {} },
        promotedCheckpoint: normalizeValidationFeeCheckpointV1({ checkpointNorito: first ? promoted : Buffer.of(190, 1) }),
      };
    },
  };
  const result = await ToriiClient.prototype.catchUpValidationFeeCurrentPolicyProof.call(receiver, binding, {});
  assert.deepEqual(visited, [anchor, promoted]);
  assert.equal(result.pagesVerified, 2);
  assert.deepEqual(result.promotedCheckpoint.checkpointNorito, Buffer.of(190, 1));
});

function verifyPageFixture(page) {
  return check(api(() => ({ pageJson: JSON.stringify(page), promotedCheckpointNorito: promoted })));
}

test("V2 admits null projection only as advancing nonterminal checkpoint progress", () => {
  const page = verifiedPageFromProjection(projection(), { projection: null });
  const result = verifyPageFixture(page);
  assert.equal(result.page.projection, null);
  assert.equal(result.page.evaluated_block_height, "127");
  assert.deepEqual(result.promotedCheckpoint.checkpointNorito, promoted);
  assert.equal(Object.isFrozen(result.page), true);
  assert.throws(() => verifyPageFixture({ ...page, evaluated_block_height: "100" }), /did not advance/u);
  assert.throws(() => verifyPageFixture({ ...page, observed_ledger_tip_height: "127", more_available: false }), /nonnull projection/u);
  const missing = { ...page }; delete missing.projection;
  assert.throws(() => verifyPageFixture(missing), /must contain exactly/u);
  assert.throws(() => verifyPageFixture({ ...page, projection: "{}" }), /plain object/u);
});

test("V2 requires exact whole-page and ABI34 interfaces with no V1 aliases", () => {
  const page = verifiedPageFromProjection(projection());
  for (const result of [
    { projectionJson: JSON.stringify(page.projection), promotedCheckpointNorito: promoted },
    { pageJson: JSON.stringify(page), promotedCheckpointNorito: promoted, projectionJson: "{}" },
  ]) assert.throws(() => check(api(() => result)), /must contain exactly/u);
  for (const change of [{ schema: "iroha.validation_fee.verified_policy_page.v1" }, { version: 1 }]) {
    assert.throws(() => verifyPageFixture({ ...page, ...change }), /immutable binding/u);
  }
  const owner = api(() => assert.fail("not entered"));
  assert.equal(owner.verifyValidationFeeCurrentPolicyProofV1, undefined);
  assert.equal(owner.encodeValidationFeeCurrentPolicyProofRequestV1, undefined);
});

test("V2 page uint64 coordinates require canonical decimal strings", () => {
  for (const field of ["trusted_checkpoint_height", "evaluated_block_height", "observed_ledger_tip_height", "evaluated_timestamp_ms"]) {
    for (const value of [1, null, "", "01", "+1", "1.0", "1e2", "-1", "18446744073709551616"]) {
      const page = verifiedPageFromProjection(projection(), { projection: null, [field]: value });
      assert.throws(() => verifyPageFixture(page), /decimal string|bounded integer/u, `${field}=${value}`);
    }
  }
});

test("V2 compares every embedded projection coordinate with independent page metadata", () => {
  const page = verifiedPageFromProjection(projection());
  for (const change of [
    { network_id: NetworkId.fromBytes(Buffer.alloc(32, 7)).toString() },
    { trusted_checkpoint_height: 99 }, { trusted_checkpoint_context_id: "59".repeat(32) },
    { evaluated_block_height: 128 }, { evaluated_context_id: "bb".repeat(32) },
    { evaluated_block_hash: "dd".repeat(32) }, { observed_ledger_tip_height: 191 },
    { more_available: false },
  ]) assert.throws(() => verifyPageFixture({ ...page, projection: { ...page.projection, ...change } }),
    /immutable binding|differs from its verified page/u);
  assert.throws(() => verifyPageFixture({ ...page, projection: { ...page.projection, evaluated_block_height: "127" } }),
    /native unsigned integer token/u);
});

test("V2 preserves full uint64 height tokens without rounding", async () => {
  const { stringifyStrictLosslessIntegerJson } = await import("../src/strictLosslessJson.js");
  const value = projection({ trusted_checkpoint_height: 9007199254740993n,
    evaluated_block_height: 9007199254740994n, observed_ledger_tip_height: 18446744073709551615n });
  const page = verifiedPageFromProjection(value);
  const result = check(api(() => ({ pageJson: stringifyStrictLosslessIntegerJson(page, "fixture"), promotedCheckpointNorito: promoted })));
  assert.equal(result.page.trusted_checkpoint_height, "9007199254740993");
  assert.equal(result.page.projection.evaluated_block_height, 9007199254740994n);
  assert.equal(result.page.projection.observed_ledger_tip_height, 18446744073709551615n);
});

test("V2 requires explicit runtime and institutional status without inactive defaults", () => {
  for (const field of ["runtime", "institutional_protocol"]) {
    for (const value of [null, undefined, {}]) {
      const projected = { ...projection(), [field]: value };
      assert.throws(() => verifyPageFixture(verifiedPageFromProjection(projected)), /plain object|must contain exactly/u);
    }
  }
  for (const institutional_protocol of [{ kind: "Inactive" }, { kind: "inactive", content: null }, { kind: "selected" }]) {
    assert.throws(() => verifyPageFixture(verifiedPageFromProjection({ ...projection(), institutional_protocol })), /must contain exactly/u);
  }
  const page = verifiedPageFromProjection(projection());
  for (const root_scope of [{ kind: "Universal" }, { kind: "Universal", content: 0 },
    { kind: "DataSpace", content: "7" }, { kind: "DataSpace", content: -1 }, { kind: "unknown", content: null }]) {
    assert.throws(() => verifyPageFixture({ ...page, projection: { ...page.projection,
      runtime: { ...page.projection.runtime, root_scope } } }), /root_scope/u);
  }
  assert.equal(verifyPageFixture({ ...page, projection: { ...page.projection,
    runtime: { ...page.projection.runtime, root_scope: { kind: "DataSpace", content: 0 } } } }).page.projection.runtime.root_scope.content, 0);
});


test("V2 consumer matches actual Rust terminal and progress JSON capture", () => {
  const capture = JSON.parse(readFileSync(new URL("./fixtures/fee_page_v2_native_codec_capture.json", import.meta.url), "utf8"));
  assert.equal(capture.evidence_kind, "serialization_only_synthetic_values");
  for (const page of [capture.page_terminal, capture.page_progress]) {
    const pinned = { ...binding, networkId: NetworkId.parse(page.network_id),
      policyChainGenesisHash: capture.page_terminal.projection.policy_chain_genesis_hash };
    const owner = api(() => ({ pageJson: JSON.stringify(page), promotedCheckpointNorito: promoted }));
    const result = owner.verifyValidationFeeCurrentPolicyProofV2(Buffer.of(9), pinned, pinned.checkpoint, 753);
    assert.equal(result.page.evaluated_block_height, "42");
    assert.equal(result.page.evaluated_timestamp_ms, "1800000000000");
    assert.equal(result.page.more_available, page.more_available);
    if (page.projection === null) assert.equal(result.page.projection, null);
    else {
      assert.equal(result.page.projection.evaluated_block_height, 42n);
      assert.equal(result.page.projection.institutional_protocol.kind, "inactive");
      assert.equal(result.page.projection.runtime.root_scope.content, null);
    }
  }
});


test("V2 native page JSON has an independent exact UTF-8 output bound", () => {
  const limit = VALIDATION_FEE_VERIFIED_PAGE_MAX_JSON_BYTES;
  assert.equal(limit, 4 * 1024 * 1024);
  const page = JSON.stringify(verifiedPageFromProjection(projection()));
  // Whitespace padding exercises the JS byte boundary only, not native encoding.
  const atLimit = page + " ".repeat(limit - Buffer.byteLength(page));
  assert.equal(check(api(() => ({ pageJson: atLimit, promotedCheckpointNorito: promoted }))).page.evaluated_block_height, "127");
  for (const pageJson of [atLimit + " ", atLimit.slice(0, -1) + "é"]) {
    assert.throws(() => check(api(() => ({ pageJson, promotedCheckpointNorito: promoted }))), /bounded page JSON/u);
  }
});
