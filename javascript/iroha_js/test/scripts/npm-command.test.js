// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import test from "node:test";

import { npmCommand } from "../../scripts/npm-command.mjs";

test("Windows npm tasks keep shell metacharacters and spaces in individual arguments", () => {
  const execPath = String.raw`C:\Program Files\nodejs\node.exe`;
  const npm = String.raw`C:\npm & tools\npm\bin\npm-cli.js`;
  const args = ["pack", "--pack-destination", String.raw`C:\Temp\wallet & package (1)%`];
  const windows = { platform: "win32", execPath, env: { npm_execpath: npm } };
  assert.deepEqual(npmCommand(args, windows), [execPath, [npm, ...args]]);
  assert.deepEqual(npmCommand(args, { ...windows, env: {} }), [
    execPath, [String.raw`C:\Program Files\nodejs\node_modules\npm\bin\npm-cli.js`, ...args],
  ]);
  for (const invalid of ["npm-cli.js", "npm.cmd", String.raw`C:\Tools\npm.cmd`]) {
    assert.throws(() => npmCommand(args, { ...windows, env: { npm_execpath: invalid } }), /npm-cli\.js/u);
  }
  assert.deepEqual(npmCommand(args, { platform: "linux" }), ["npm", args]);
});

test("the host npm entry point executes without a shell", () => {
  const child = spawnSync(...npmCommand(["--version"]), { encoding: "utf8" });
  assert.ifError(child.error);
  assert.equal(child.status, 0, child.stderr);
  assert.match(child.stdout.trim(), /^\d+\.\d+\.\d+/u);
});
