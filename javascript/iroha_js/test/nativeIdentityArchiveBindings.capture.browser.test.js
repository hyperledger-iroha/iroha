import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import { browser } from "./helpers/nativeAccountInspectionBrowserBundle.js";
import { nativeFixtureAccount, nativeFixtureInspection } from "./helpers/nativeAccountFixture.js";

const read = (name) => readFileSync(new URL(`./fixtures/${name}`, import.meta.url));
const sha = (raw) => createHash("sha256").update(raw).digest("hex");
const matrixRaw = read("native_account_required_inputs_capture_v1.json");
assert.equal(sha(matrixRaw), "e6bb6b42106fa318043c869bb04ed11c7322b01e7072fa63e6feb7646e2c8efa");
const matrix = JSON.parse(matrixRaw);
const archiveRaw = read("native_account_inspection_archive_capture_v1.json");
assert.equal(sha(archiveRaw), "36d1edcc9951a690f12117819ee40cce9544feb83f2c223e38d519a63b093260");
const archive = JSON.parse(archiveRaw);
const baseUrl = "https://torii.example.test/proxy";
const bare = (row) => Buffer.from(row.account_id_norito_base64, "base64").subarray(40);

function inspect(row, networkId) {
  const context = { accountId: row.account_id, networkId, baseUrl };
  return browser.inspectToriiAccountIdentityViaNativeTransport(context, async ({ body }) => nativeFixtureInspection(body, row));
}

test("all native literal and network capture rows keep the captured controller or native refusal", async () => {
  let accepted = 0;
  let refused = 0;
  assert.equal(matrix.rows.length, 46);
  for (const entry of matrix.rows) {
    const networkId = browser.NetworkId.parse(entry.inspection_context_network_id);
    const binding = { accountId: entry.account_id, networkId, baseUrl };
    if (entry.result.kind === "refused") {
      assert.ok(entry.declared_network_prefix !== entry.native_literal_discriminant);
      const refusal = new Error(entry.result.error);
      await assert.rejects(browser.inspectToriiAccountIdentityViaNativeTransport(binding, async () => { throw refusal; }), (error) => error === refusal);
      refused++;
      continue;
    }
    assert.equal(entry.result.kind, "accepted");
    const row = entry.result.response;
    assert.equal(row.account_id, entry.account_id);
    assert.equal(row.network_id, networkId.toString());
    const handle = await inspect(row, networkId);
    assert.equal(browser.assertNativeAccountIdentityArchiveV1(handle, binding, bare(row)), true);
    assert.equal(browser.requireToriiNativeIdentity(handle, binding).controller.kind, row.controller.kind);
    accepted++;
  }
  assert.deepEqual({ accepted, refused }, { accepted: 42, refused: 4 });
});

test("native Global, DataSpace zero and u64 maximum have separate exact asset archives", async () => {
  const networkId = browser.NetworkId.parse(archive.multisig.network_id);
  const handle = await inspect(archive.multisig, networkId);
  assert.deepEqual(archive.asset_scopes.map((row) => row.dataspace_id_decimal), [null, "0", "18446744073709551615"]);
  for (const entry of archive.asset_scopes) {
    const exact = Buffer.from(entry.bare_base64, "base64");
    assert.deepEqual(exact, Buffer.from(entry.frame_base64, "base64").subarray(40));
    assert.deepEqual(bare(archive.multisig), Buffer.from(entry.account_bare_base64, "base64"));
    for (const other of archive.asset_scopes) {
      const context = { assetId: other.literal, networkId, baseUrl };
      if (other === entry) assert.equal(browser.assertNativeAssetIdentityArchiveV1(handle, context, exact), true);
      else assert.throws(() => browser.assertNativeAssetIdentityArchiveV1(handle, context, exact));
    }
  }
});

test("actual sponsored Core original binds its program account, name and each charge-limit asset UUID", async () => {
  const raw = read("institutional-sponsored-maxima-cold-recovery-coherent7.json");
  assert.equal(sha(raw), "7665007c7113955471cc8bff26dc1f20fa94e4f6eee7602f6099b2a8cf9a785a");
  const { carrier } = JSON.parse(raw);
  const receipt = carrier.receipt.payload;
  const networkId = browser.NetworkId.parse(receipt.network_id);
  const view = browser.inspectInstitutionalTransactionOriginalV1(Buffer.from(carrier.payload_base64, "base64"), {
    networkId, networkPrefix: Number(receipt.chain_discriminant), signingPublicKey: receipt.owner.context.actorPublicKeyHex,
    termsNativeBytes: Buffer.from(carrier.terms_native_base64, "base64"),
  });
  const sponsor = nativeFixtureAccount("sponsor");
  const handle = await inspect(sponsor, networkId);
  const program = carrier.execution_fee_limits.payer.program_id;
  assert.equal(program.split("/")[0], sponsor.account_id);
  const archive = Buffer.from(view.executionFee.payer.programArchiveHex, "hex");
  const binding = { programId: program, baseUrl, networkId };
  assert.equal(browser.assertNativeFeeSponsorProgramArchiveV1(handle, binding, archive), true);
  assert.throws(() => browser.assertNativeFeeSponsorProgramArchiveV1(handle, { ...binding, programId: `${sponsor.account_id}/other` }, archive));
  const foreign = await inspect(nativeFixtureAccount("canonical"), networkId);
  assert.throws(() => browser.assertNativeFeeSponsorProgramArchiveV1(foreign, binding, archive));
  assert.equal(view.executionFee.chargeLimits.length, 2);
  for (const [index, limit] of view.executionFee.chargeLimits.entries()) {
    const expected = carrier.execution_fee_limits.charge_limits[index];
    const uuid = Buffer.from(limit.assetDefinitionUuidHex, "hex");
    assert.equal(browser.assertNativeAssetDefinitionUuidV1(expected.asset_definition_id, uuid), true);
    uuid[0] ^= 1;
    assert.throws(() => browser.assertNativeAssetDefinitionUuidV1(expected.asset_definition_id, uuid));
    assert.equal(limit.maxAmount, expected.max_amount);
  }
});
