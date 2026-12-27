import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { npmCommand } from "../scripts/npm-command.mjs";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { buildDistribution } from "../scripts/build-dist.mjs";
import { findForbiddenBrowserInputs } from "../scripts/bundle-size-check.mjs";

test("packed finalized-game worker browser entry preserves native requests and historical segmented report JSON with strict DOM-only types", async () => {
  const sdk = fileURLToPath(new URL("..", import.meta.url));
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "iroha-game-worker-package-"));
  try {
    const source = path.join(work, "source"); fs.mkdirSync(source);
    fs.cpSync(path.join(sdk, "src"), path.join(source, "src"), { recursive: true });
    for (const name of fs.readdirSync(sdk)) if (name.endsWith(".d.ts") || ["package.json", "README.md", "LICENSE"].includes(name)) fs.copyFileSync(path.join(sdk, name), path.join(source, name));
    await buildDistribution({ root: source });
    const packed = spawnSync(...npmCommand(["pack", "--ignore-scripts", "--json", "--pack-destination", work]), { cwd: source, encoding: "utf8" });
    assert.equal(packed.status, 0, packed.stdout + packed.stderr);
    const archive = JSON.parse(packed.stdout)[0].filename;
    const tar = spawnSync("tar", ["-xzf", archive], { cwd: work, encoding: "utf8" });
    assert.equal(tar.status, 0, tar.stderr);
    const installed = path.join(work, "node_modules", "@iroha", "iroha-js");
    fs.mkdirSync(path.dirname(installed), { recursive: true });
    fs.renameSync(path.join(work, "package"), installed);
    const entry = path.join(work, "entry.mjs");
    fs.writeFileSync(entry, 'export * from "@iroha/iroha-js/game-proof-worker";\n');
    const bundle = await build({ entryPoints: [entry], absWorkingDir: work, nodePaths: [path.join(sdk, "node_modules")], bundle: true, platform: "browser", target: "es2020", format: "esm", minify: true, write: false, metafile: true });
    const inputs = Object.keys(bundle.metafile.inputs);
    assert.deepEqual(findForbiddenBrowserInputs(inputs), []);
    assert.ok(inputs.some(input => /dist[/\\]gameProofWorker\.js$/.test(input)));
    assert.ok(inputs.some(input => /dist[/\\]native\.browser\.js$/.test(input)));
    assert.doesNotMatch(bundle.outputFiles[0].text, /(?:globalThis|window|global)\.Buffer\s*=/);
    const browser = await import(`data:text/javascript;base64,${Buffer.from(bundle.outputFiles[0].contents).toString("base64")}`);
    const raw = fs.readFileSync(new URL("fixtures/game-finalized-v1/request.nrt", import.meta.url));
    const decoded = browser.decodeGameVerificationRequestV1(new Uint8Array(raw));
    assert.deepEqual(Buffer.from(browser.encodeGameVerificationRequestV1(decoded)), raw);
    // This retained earlier native report predates the required proof count.
    // Preserve its exact bytes as a rejection control; never fill in that count.
    const retiredReport = fs.readFileSync(new URL("fixtures/game-finalized-v1/report.json", import.meta.url), "utf8");
    assert.equal(Object.hasOwn(JSON.parse(retiredReport), "proofs"), false);
    assert.throws(() => browser.parseGameExecutionReportV1(retiredReport), /u32 fields require integer tokens/);
    let segmentedRequestBytes = 0;
    for (const [name, components, proofs] of [["zero-motion", 1, 1], ["six-motion", 13, 3]]) {
      const root = new URL(`fixtures/game-finalized-segmented-v1/${name}/`, import.meta.url);
      const provenance = JSON.parse(fs.readFileSync(new URL("provenance.json", root), "utf8"));
      assert.equal(provenance.case, name);
      assert.equal(provenance.components, components);
      assert.equal(provenance.proofs, proofs);
      for (const file of provenance.files) {
        assert.ok(["request.nrt", "report.json"].includes(file.file));
        const bytes = fs.readFileSync(new URL(file.file, root));
        assert.equal(bytes.length, file.bytes);
        assert.equal(createHash("sha256").update(bytes).digest("hex"), file.sha256);
      }
      // Exact historical native output, used only for request codec / report JSON
      // transport parity. This parser does not verify a proof or ledger finality.
      const requestBytes = fs.readFileSync(new URL("request.nrt", root));
      const request = browser.decodeGameVerificationRequestV1(new Uint8Array(requestBytes));
      assert.deepEqual(Buffer.from(browser.encodeGameVerificationRequestV1(request)), requestBytes);
      segmentedRequestBytes += requestBytes.length;
      const nativeJson = JSON.parse(fs.readFileSync(new URL("report.json", root), "utf8"));
      const report = browser.parseGameExecutionReportV1(fs.readFileSync(new URL("report.json", root), "utf8"));
      const expected = { ...nativeJson };
      for (const key of ["revision", "carrier_height", "proof_bytes", "replay_bytes"]) expected[key] = String(expected[key]);
      assert.deepEqual(report, expected);
      assert.equal(report.components, components);
      assert.equal(report.proofs, proofs);
      assert.equal(report.network_id, request.network_id);
      assert.equal(report.session_id, request.session_id);
      assert.equal(report.revision, String(request.revision));
      assert.equal(report.carrier_height, String(request.target_height));
      assert.equal(report.carrier_hash, request.target_block_hash);
      assert.equal(report.outcome.terminal_tick, request.terminal_tick);
      assert.equal(report.settlement_verified, false);
      assert.equal(report.composed_security_qualified, false);
      const { proofs: omitted, ...oldReport } = nativeJson;
      assert.equal(omitted, proofs);
      assert.throws(() => browser.parseGameExecutionReportV1(JSON.stringify(oldReport)));
      for (const invalid of ["1", 0, components + 1, 0x1_0000_0000]) {
        assert.throws(() => browser.parseGameExecutionReportV1(JSON.stringify({ ...nativeJson, proofs: invalid })));
      }
    }
    const declarations = fs.readFileSync(path.join(installed, "game-proof-worker.d.ts"), "utf8");
    assert.doesNotMatch(declarations, /reference types=["']node|from ["']node:|from ["']\.\/index/);
    fs.writeFileSync(path.join(work, "consumer.mts"), `
import { createFinalizedGameWorkerClientV1, decodeGameVerificationRequestV1, type GameVerificationRequestV1, type GameExecutionReportV1 } from '@iroha/iroha-js/game-proof-worker';
const value: GameVerificationRequestV1 = decodeGameVerificationRequestV1(new Uint8Array());
const client = createFinalizedGameWorkerClientV1({ origin: 'https://example.com', fetchImpl: fetch });
const job = await client.reserve(new Uint8Array());
await job.uploadReplay(new Blob());
const result = await job.downloadProof(async (bytes: Uint8Array) => { void bytes; });
const report: GameExecutionReportV1 = result.report;
const proofs: number = report.proofs;
const components: number = report.components;
const { proofs: omitted, ...oldReport } = report;
// @ts-expect-error proof count is required in this first-release report schema
const missingProofs: GameExecutionReportV1 = oldReport;
void value; void proofs; void components; void omitted; void missingProofs;
// @ts-expect-error old JSON requests cannot use the new binary transport
await client.reserve({ statement: {} });
// @ts-expect-error proof resume URLs and offsets are not supported
await job.downloadProof(() => {}, { offset: 2 });
`);
    fs.writeFileSync(path.join(work, "tsconfig.json"), JSON.stringify({ compilerOptions: { strict: true, noEmit: true, target: "ES2020", module: "NodeNext", moduleResolution: "NodeNext", lib: ["ES2020", "DOM"], types: [], skipLibCheck: false }, files: ["consumer.mts"] }));
    const typed = spawnSync(process.execPath, [path.join(sdk, "node_modules/typescript/bin/tsc"), "-p", work], { encoding: "utf8" });
    assert.equal(typed.status, 0, typed.stdout + typed.stderr);
  } finally { fs.rmSync(work, { recursive: true, force: true }); }
});
