import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("../scripts/run-named-tests.mjs", import.meta.url));

function gate(t, ...args) {
  const directory = mkdtempSync(path.join(os.tmpdir(), "iroha-named-tests-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  writeFileSync(path.join(directory, "sample.test.mjs"), `
    import test from "node:test";
    test("alpha passes", () => {});
    test("beta fails", () => { throw new Error("beta"); });
    test("gamma is skipped", { skip: "no native binding" }, () => {});
  `);
  // A nested runner refuses to run while the outer test context is inherited.
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT;
  const { status, stderr } = spawnSync(process.execPath, [SCRIPT, ...args], {
    cwd: directory, env, encoding: "utf8",
  });
  return { status, stderr };
}

test("a named-test gate passes when every name selects a passing test", (t) => {
  assert.deepEqual(gate(t, "sample.test.mjs", "--", "alpha passes"), { status: 0, stderr: "" });
});

test("a named-test gate fails when one name selects no test", (t) => {
  // The file name is not a test name, although Node reports the file itself.
  for (const stale of ["alpha was renamed", "sample[.]test"]) {
    assert.deepEqual(gate(t, "sample.test.mjs", "--", "alpha", stale), {
      status: 1, stderr: `named test gate: ${stale}: selects no test\n`,
    });
  }
});

test("a named-test gate fails on skipped and on failing tests", (t) => {
  assert.deepEqual(gate(t, "sample.test.mjs", "--", "gamma"), {
    status: 1, stderr: "named test gate: gamma: selects only skipped tests\n",
  });
  assert.equal(gate(t, "sample.test.mjs", "--", "alpha", "beta").status, 1);
});

test("overlapping selectors share a pass and unmatched names keep their order", (t) => {
  assert.deepEqual(gate(t, "sample.test.mjs", "--", "alpha|gamma", "gamma", "alpha", "absent", "gamma"), {
    status: 1,
    stderr: "named test gate: gamma: selects only skipped tests\n" +
      "named test gate: absent: selects no test\n" +
      "named test gate: gamma: selects only skipped tests\n",
  });
});

test("a named-test gate refuses a missing file and missing names", (t) => {
  assert.deepEqual(gate(t, "absent.test.mjs", "--", "alpha"), {
    status: 2, stderr: "named test gate: test files do not exist: absent.test.mjs\n",
  });
  assert.equal(gate(t, "sample.test.mjs").status, 2);
  assert.equal(gate(t, "sample.test.mjs", "--", "").status, 2);
});
