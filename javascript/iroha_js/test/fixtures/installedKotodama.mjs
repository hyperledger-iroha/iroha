// Copied into a fresh npm consumer. Resolve every SDK entry through its public exports.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, realpathSync } from "node:fs";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";
import { computeIvmArtifactHashes } from "@iroha/iroha-js/ivm-artifact";
import { compileKotodamaProgram } from "@iroha/iroha-js/kotodama-compiler";

const sha = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");
const [nativeSha256, nativeManifestSha256] = process.argv.slice(2);
const native = join(process.env.IROHA_JS_NATIVE_DIR, "iroha_js_host.node");
const manifest = join(process.env.IROHA_JS_NATIVE_DIR, "iroha_js_host.checksums.json");
assert.equal(sha(native), nativeSha256);
assert.equal(sha(manifest), nativeManifestSha256);
const sdkEntry = realpathSync(fileURLToPath(import.meta.resolve("@iroha/iroha-js/kotodama-compiler")));
assert.equal(sdkEntry, realpathSync("node_modules/@iroha/iroha-js/dist/kotodamaCompiler/index.js"));

const fixture = JSON.parse(readFileSync("current_rust_contract_artifact.json", "utf8"));
assert.equal(fixture.source, "current_rust_contract_artifact.ko");
const source = readFileSync(fixture.source, "utf8");
const compiled = await compileKotodamaProgram(source, { sourceName: fixture.source });
assert.equal(compiled.ok, true);
const { artifactBytes, codeHashHex, abiHashHex, sourceMap, budgetReport } = compiled.output;
assert.deepEqual(Buffer.from(artifactBytes), Buffer.from(fixture.artifact_base64, "base64"));
assert.equal(codeHashHex, fixture.artifact_semantics.code_hash_hex);
assert.equal(abiHashHex, fixture.artifact_semantics.abi_hash_hex);
assert.deepEqual(structuredClone(compiled.output.manifest), fixture.manifest);
const hashes = computeIvmArtifactHashes(artifactBytes);
assert.equal(hashes.artifactSha256Hex, fixture.artifact_sha256);
assert.equal(hashes.codeHashHex, codeHashHex);
assert.ok(sourceMap.some((row) => row.source_kind === "function" && row.source_path === fixture.source));
assert.ok(budgetReport.length && budgetReport.every((row) => row.source_path === fixture.source));

// Check the unchanged specification against a mutation that increases the progress measure.
const drain = readFileSync("drain.ko", "utf8");
assert.equal(drain.split("pending -= 1;").length, 2);
const invalid = drain.replace("pending -= 1;", "pending += 1;");
const refused = await compileKotodamaProgram(invalid, { sourceName: "drain.ko" });
assert.equal(refused.ok, false);
assert.ok(!Object.hasOwn(refused, "output"));
assert.ok(refused.diagnostics.some((row) => row.code === "E_VERIFY_REFUTED" && row.severity === "error"));

const images = process.report.getReport().sharedObjects.filter((path) => basename(path) === `${nativeSha256}.node`);
assert.equal(images.length, 1, "exactly one verified native compiler image must have been loaded");
const loadedImageSha256 = sha(images[0]);
assert.equal(loadedImageSha256, nativeSha256);
assert.equal(sha(native), nativeSha256);
assert.equal(sha(manifest), nativeManifestSha256);
console.log(JSON.stringify({
  kind: "installed-kotodama", sdkEntry, sdkEntrySha256: sha(sdkEntry), nativeSha256,
  nativeManifestSha256, loadedImageSha256, passed: 2, failed: 0, skipped: 0,
  cases: [
    { sourceSha256: sha(fixture.source), ...hashes, abiHashHex, compiler: compiled.output.compilerFingerprint },
    { sourceSha256: createHash("sha256").update(invalid).digest("hex"), diagnostic: "E_VERIFY_REFUTED" },
  ],
}));
