// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  buildBundleSummary,
  formatBytes,
} from "../scripts/report-bundle-size.mjs";

test("formatBytes scales values", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(512), "512 B");
  assert.equal(formatBytes(2048), "2 KB");
  assert.equal(formatBytes(4096), "4 KB");
  assert.equal(formatBytes(1048576), "1 MB");
});

test("buildBundleSummary sorts the largest files", () => {
  const summary = buildBundleSummary(
    {
      id: "@iroha/iroha-js@0.0.2",
      name: "@iroha/iroha-js",
      version: "0.0.2",
      entryCount: 3,
      files: [
        { path: "src/a.js", size: 100 },
        { path: "src/b.js", size: 400 },
        { path: "src/c.js", size: 50 },
      ],
    },
    {
      recordedAt: "2026-02-01T00:00:00.000Z",
      tarballBytes: 1234,
      tarballSha256: "abc",
      tarballPath: "tmp/iroha-js.tgz",
    },
  );

  assert.equal(summary.files.count, 3);
  assert.equal(summary.files.totalBytes, 550);
  assert.equal(summary.tarball.bytes, 1234);
  assert.equal(summary.tarball.sha256, "abc");
  assert.equal(summary.files.topFiles[0].path, "src/b.js");
  assert.equal(summary.files.topFiles[0].percent, Number(((400 / 550) * 100).toFixed(2)));
  assert.equal(summary.files.topFiles[1].path, "src/a.js");
  assert.equal(summary.files.topFiles[2].path, "src/c.js");
});

test("file totals include entries beyond the top ten and preserve equal-size order", () => {
  const files = Object.freeze([
    { path: "small", size: "5" },
    ...Array.from({ length: 11 }, (_, i) => ({ path: `file-${i}`, size: "10" })),
    { path: "unknown", size: "n/a" },
  ]);
  const summary = buildBundleSummary({ files });
  assert.equal(summary.files.count, 13);
  assert.equal(summary.files.totalBytes, 115);
  assert.deepEqual(
    summary.files.topFiles,
    Array.from({ length: 10 }, (_, i) => ({ path: `file-${i}`, bytes: 10, percent: 8.7 })),
  );
});

test("reported counts and unpacked size take precedence even when zero", () => {
  const files = [{ path: "index.js", size: 25 }];
  assert.deepEqual(buildBundleSummary({ files, entryCount: 0, unpackedSize: 0 }).files, {
    count: 0,
    totalBytes: 0,
    topFiles: [{ path: "index.js", bytes: 25, percent: 0 }],
  });
});

test("the bundle CLI reports the packed path and keeps it only on request", (t) => {
  // Use a tiny local package so npm pack never runs the SDK build.
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "bundle-report-")));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const pkg = path.join(root, "javascript", "fixture");
  const scripts = path.join(pkg, "scripts");
  fs.mkdirSync(scripts, { recursive: true });
  fs.writeFileSync(
    path.join(pkg, "package.json"),
    JSON.stringify({ name: "bundle-fixture", version: "1.0.0", files: ["index.js"] }),
  );
  fs.writeFileSync(path.join(pkg, "index.js"), "export const value = 1;\n");
  for (const file of ["report-bundle-size.mjs", "npm-command.mjs"]) {
    fs.copyFileSync(new URL(`../scripts/${file}`, import.meta.url), path.join(scripts, file));
  }
  const report = path.join(root, "report.json");
  const args = [path.join(scripts, "report-bundle-size.mjs"), "--out", report];
  for (const keep of [false, true]) {
    const stdout = execFileSync(process.execPath, keep ? [...args, "--keep-tarball"] : args, {
      encoding: "utf8",
      env: { ...process.env, TMPDIR: root, TMP: root, TEMP: root, npm_config_offline: "true" },
    });
    const { files, tarball } = JSON.parse(fs.readFileSync(report, "utf8"));
    assert.equal(files.count, 2);
    const archive = path.resolve(root, tarball.path);
    assert.equal(fs.existsSync(path.dirname(archive)), keep);
    if (keep) {
      assert.equal(fs.statSync(archive).size, tarball.bytes);
      assert.ok(stdout.includes(`Tarball retained at ${tarball.path}`));
    }
  }
});
