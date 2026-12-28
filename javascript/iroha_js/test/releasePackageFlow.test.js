import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { assertKotodamaProducer } from "../scripts/package-install-smoke.mjs";

const packageJson = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
const provenanceScript = readFileSync(
  new URL("../scripts/record-release-provenance.mjs", import.meta.url),
  "utf8",
);

test("installed Kotodama cannot fall through to portable checks with an overridden native loader", () => {
  const smoke = fileURLToPath(new URL("../scripts/package-install-smoke.mjs", import.meta.url));
  const result = spawnSync(process.execPath, [smoke, "--native-kotodama"], {
    encoding: "utf8",
    env: { ...process.env, NODE_OPTIONS: "", IROHA_JS_NATIVE_DIR: "foreign", npm_config_offline: "true" },
  });
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stderr, /requires an unoverridden native loader/u);
});

test("installed compiler binds both source identities, release profile and exact approved image", () => {
  const source = { sourceTreeClean: true, sourceGitRevision: "a".repeat(40), sourceTreeSha256: "b".repeat(64) };
  const publishedHash = "c".repeat(64);
  const producer = {
    cargo_profile: "release", native_sha256: publishedHash, source_tree_clean: true,
    source_git_revision: source.sourceGitRevision, source_tree_sha256: source.sourceTreeSha256,
  };
  const verification = { ...source, ok: true, cargoProfile: "release", expectedSha256: publishedHash, sha256: publishedHash };
  assertKotodamaProducer(source, producer, verification, publishedHash);
  // verifyNativeBinding exposes the Darwin checksum entry as macosBuild.
  const macosBuild = { deployment_target: "11.0", sdk_settings_sha256: "d".repeat(64) };
  const darwinProducer = { ...producer, macos_build: macosBuild };
  assertKotodamaProducer(source, darwinProducer, { ...verification, macosBuild }, publishedHash);
  for (const records of [
    [source, darwinProducer, verification],
    [source, producer, { ...verification, macosBuild }],
    [source, darwinProducer, { ...verification, macosBuild: { ...macosBuild, deployment_target: "12.0" } }],
    [{ ...source, sourceTreeClean: false }, producer, verification],
    [source, { ...producer, cargo_profile: "debug" }, verification],
    [source, { ...producer, source_git_revision: "f".repeat(40) }, verification],
    [source, { ...producer, source_tree_sha256: "f".repeat(64) }, verification],
    [source, { ...producer, native_sha256: "f".repeat(64) }, verification],
    [source, producer, { ...verification, cargoProfile: "debug" }],
    [source, producer, { ...verification, sourceTreeClean: false }],
    [source, producer, { ...verification, sourceGitRevision: "f".repeat(40) }],
    [source, producer, { ...verification, sourceTreeSha256: "f".repeat(64) }],
    [source, producer, { ...verification, expectedSha256: "f".repeat(64) }],
    [source, producer, { ...verification, ok: false }],
  ]) {
    assert.throws(() => assertKotodamaProducer(...records, publishedHash), assert.AssertionError);
  }
});

test("publish lifecycle builds dist before tests and verifies the immutable packed install", () => {
  const lifecycle = packageJson.scripts.prepublishOnly;
  const expectedOrder = [
    "npm run check:node-engine",
    "npm run check:changelog",
    "npm run build:dist",
    "npm run lint:test",
    "npm run bundle:check",
    "npm run test:pack-install",
    "npm run release:provenance",
  ];
  let previous = -1;
  for (const command of expectedOrder) {
    const index = lifecycle.indexOf(command);
    assert.ok(index > previous, `${command} must appear in release order after its predecessor`);
    previous = index;
  }
  assert.equal(packageJson.scripts["test:pack-install"], "node ./scripts/package-install-smoke.mjs");
  assert.equal(packageJson.scripts["release:publish"], "npm publish --access public --provenance");
  assert.equal(packageJson.scripts.prepare, undefined);
  assert.match(
    provenanceScript,
    /\["pack", "--ignore-scripts", "--json", "--pack-destination", packDir\]/u,
    "provenance packing inside prepublish must not recursively run prepublishOnly",
  );
});
