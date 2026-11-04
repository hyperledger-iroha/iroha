import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import test from "node:test";
import { fileURLToPath } from "node:url";

test("fee V2 declarations retain nullable progress, exact coordinates and immutable protocol selection", () => {
  const result = spawnSync(process.execPath, [
    fileURLToPath(new URL("../node_modules/typescript/bin/tsc", import.meta.url)),
    "--noEmit", "--strict", "--exactOptionalPropertyTypes", "--noUncheckedIndexedAccess",
    "--module", "NodeNext", "--moduleResolution", "NodeNext", "--target", "ES2022", "--types", "node",
    fileURLToPath(new URL("./fixtures/typescript/validationFeeV2.types.ts", import.meta.url)),
  ], { encoding: "utf8" });
  assert.equal(result.status, 0, `tsc failed:\n${result.stdout}\n${result.stderr}`);
});


test("source and packaged fee APIs expose only the current V2 proof surface", async () => {
  for (const entrypoint of ["../src/index.js", "../dist/index.js"]) {
    const sdk = await import(entrypoint);
    assert.equal(sdk.VALIDATION_FEE_REQUIRED_BRIDGE_ABI_VERSION, 34);
    assert.equal(sdk.VALIDATION_FEE_VERIFIED_PAGE_MAX_JSON_BYTES, 4194304);
    assert.equal(sdk.VALIDATION_FEE_VERIFIED_PAGE_SCHEMA, "iroha.validation_fee.verified_policy_page.v2");
    assert.equal(typeof sdk.encodeValidationFeeCurrentPolicyProofRequestV2, "function");
    assert.equal(typeof sdk.verifyValidationFeeCurrentPolicyProofV2, "function");
    assert.equal(sdk.encodeValidationFeeCurrentPolicyProofRequestV1, undefined);
    assert.equal(sdk.verifyValidationFeeCurrentPolicyProofV1, undefined);
  }
});
