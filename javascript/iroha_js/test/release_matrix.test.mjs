import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  buildMarkdownSummary,
  buildPrometheusMetrics,
  sanitizeLabel,
} from "../scripts/release-matrix.mjs";

const scriptPath = fileURLToPath(new URL("../scripts/release-matrix.mjs", import.meta.url));

test("matrix CLI accepts mixed option forms and the last name overrides the config", async (t) => {
  const cwd = await fs.mkdtemp(path.join(os.tmpdir(), "iroha-matrix-"));
  t.after(() => fs.rm(cwd, { recursive: true, force: true }));
  await fs.writeFile(path.join(cwd, "config.json"), '{"matrixName":"config","targets":[]}');
  const run = spawnSync(process.execPath, [
    scriptPath, "--config", "config.json", "--out-dir=runs",
    "--matrix-name", "first", "--matrix-name=final name",
    "--metrics-out", "report.prom", "--textfile-dir=mirror",
  ], { cwd, encoding: "utf8" });
  assert.equal(run.status, 0, run.stderr);
  const [directory] = await fs.readdir(path.join(cwd, "runs"));
  assert.match(directory, /^final_name_/u);
  const report = await fs.readFile(path.join(cwd, "report.prom"), "utf8");
  assert.match(report, /js_release_matrix_targets_total\{matrix_name="final name",git_rev="[^"]*"\} 0/u);
  assert.equal(await fs.readFile(path.join(cwd, "mirror", "js_release_matrix.prom"), "utf8"), report);
});

test("matrix CLI distinguishes missing paths, missing names and unknown arguments", () => {
  for (const [arg, message] of [
    ["--config", "--config requires a path"],
    ["--matrix-name", "--matrix-name requires a value"],
    ["--unknown=test", "Unknown argument: --unknown=test"],
  ]) {
    const run = spawnSync(process.execPath, [scriptPath, arg], { encoding: "utf8" });
    assert.equal(run.status, 1);
    assert.ok(run.stderr.includes(message), run.stderr);
  }
});

test("sanitizeLabel normalizes whitespace and punctuation", () => {
  assert.equal(sanitizeLabel(" Node 20 / Linux "), "Node_20_Linux");
  assert.equal(sanitizeLabel("node-20"), "node-20");
});

test("sanitizeLabel uses target for empty labels", () => {
  assert.equal(sanitizeLabel("   \t"), "target");
  assert.equal(sanitizeLabel("🚀"), "target");
});

test("buildMarkdownSummary renders release table", () => {
  const summary = {
    generated_at: "2026-01-27T00:00:00Z",
    git_rev: "abc123",
    matrix_name: "demo",
    targets: [
      {
        label: "node20",
        status: "passed",
        duration_ms: 1200,
        node_version: "v20.19.0",
        log_file: "artifacts/matrix/node20.log",
      },
      {
        label: "node22",
        status: "failed",
        duration_ms: undefined,
        node_version: undefined,
        log_file: "artifacts/matrix/node22.log",
      },
    ],
  };

  const markdown = buildMarkdownSummary(summary);
  assert.ok(markdown.includes("JS SDK Release Matrix (demo)"));
  assert.ok(
    markdown.includes("| node20 | passed | 1.2 | v20.19.0 | artifacts/matrix/node20.log |"),
  );
  assert.ok(markdown.includes("| node22 | failed | n/a | n/a | artifacts/matrix/node22.log |"));
});

test("buildPrometheusMetrics emits gauges and target details", () => {
  const summary = {
    generated_at: "2026-01-27T00:00:00Z",
    git_rev: "abc123",
    matrix_name: "demo",
    targets: [
      {
        label: "node20",
        status: "passed",
        duration_ms: 1200,
        node_version: "v20.19.0",
        log_file: "artifacts/matrix/node20.log",
        exit_code: 0,
      },
      {
        label: "node22",
        status: "failed",
        duration_ms: undefined,
        node_version: undefined,
        log_file: "artifacts/matrix/node22.log",
        exit_code: 1,
      },
    ],
  };
  const metrics = buildPrometheusMetrics(summary);
  assert.ok(
    metrics.includes(
      'js_release_matrix_targets_total{matrix_name="demo",git_rev="abc123"} 2',
    ),
  );
  assert.ok(
    metrics.includes(
      'js_release_matrix_target_duration_seconds{matrix_name="demo",git_rev="abc123",target="node20",status="passed",node_version="v20.19.0",log_file="artifacts/matrix/node20.log"} 1.2',
    ),
  );
  assert.ok(
    metrics.includes(
      'js_release_matrix_target_exit_code{matrix_name="demo",git_rev="abc123",target="node22",status="failed",log_file="artifacts/matrix/node22.log"} 1',
    ),
  );
});

test("release matrix timeout path does not use SIGKILL escalation", async () => {
  const script = await fs.readFile(scriptPath, "utf8");
  assert.ok(script.includes('child.kill("SIGTERM")'));
  assert.ok(!script.includes("SIGKILL"));
});
