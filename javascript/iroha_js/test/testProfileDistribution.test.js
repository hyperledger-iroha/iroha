import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

function profileFixture(t, distributionBuilder, testSource) {
  const root = mkdtempSync(join(tmpdir(), "iroha-js-profile-distribution-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "scripts"));
  mkdirSync(join(root, "test"));
  writeFileSync(join(root, "package.json"), '{"type":"module"}\n');
  for (const script of ["run-test-profile.mjs", "run-tests.mjs"]) {
    copyFileSync(new URL(`../scripts/${script}`, import.meta.url), join(root, "scripts", script));
  }
  writeFileSync(join(root, "scripts", "build-dist.mjs"), distributionBuilder);
  writeFileSync(join(root, "test", "publication.test.js"), testSource);
  return root;
}

function runUnitProfile(root) {
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT;
  return spawnSync(process.execPath, ["scripts/run-test-profile.mjs", "unit"], {
    cwd: root,
    env,
    encoding: "utf8",
    timeout: 15_000,
  });
}

test("unit profile publishes the distribution before starting its test readers", (t) => {
  const root = profileFixture(t,
    `import { writeFile } from "node:fs/promises";
export async function buildDistribution() {
  await writeFile(new URL("../published", import.meta.url), "current source");
}
`,
    `import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
test("reads current distribution", () => {
  assert.equal(readFileSync(new URL("../published", import.meta.url), "utf8"), "current source");
});
`,
  );
  const result = runUnitProfile(root);
  assert.equal(result.status, 0, result.stderr + result.stdout);
  assert.match(result.stdout, /# pass 1/u);
});

test("unit discovery orders full paths and excludes only the named root files", (t) => {
  const source = (name) => `import test from "node:test"; test("${name}", () => {});\n`;
  const root = profileFixture(t, "export function buildDistribution() {}", source("root-file"));
  const directory = join(root, "test");
  mkdirSync(join(directory, "publication"));
  writeFileSync(join(directory, "publication", "integrationTorii.test.js"), source("nested-file"));
  writeFileSync(join(directory, "z.test.mjs"), source("module-file"));
  for (const file of ["integrationTorii.test.js", "sorafsChunker.oneGib.test.js", "helper.js"]) {
    writeFileSync(join(directory, file), 'throw new Error("must not run");');
  }
  const result = runUnitProfile(root);
  assert.equal(result.status, 0, result.stderr + result.stdout);
  assert.match(result.stdout, /root-file.*nested-file.*module-file/su);
  assert.match(result.stdout, /# pass 3/u);
});

test("unit profile reports both skipped and todo results even when Node succeeds", (t) => {
  const root = profileFixture(t, "export function buildDistribution() {}", `
    import test from "node:test";
    test("first", { skip: true }, () => {});
    test("last", { todo: true }, () => {});
  `);
  const result = runUnitProfile(root);
  assert.equal(result.status, 1, result.stderr + result.stdout);
  assert.match(result.stderr, /reported skipped or todo tests:.*first # SKIP.*last # TODO/su);
});

test("distribution publication failure prevents the unit corpus from starting", (t) => {
  const root = profileFixture(t,
    `export async function buildDistribution() {
  throw new Error("distribution publication failed");
}
`,
    `import { writeFileSync } from "node:fs";
writeFileSync(new URL("../test-started", import.meta.url), "started");
`,
  );
  const result = runUnitProfile(root);
  assert.equal(result.status, 1, result.stderr + result.stdout);
  assert.match(result.stderr, /distribution publication failed/u);
  assert.equal(existsSync(join(root, "test-started")), false);
});
