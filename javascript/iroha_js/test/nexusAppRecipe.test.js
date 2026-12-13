// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const PACKAGE_ROOT = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);

test("Nexus App transfer recipe executes the canonical native codec end to end", () => {
  const result = spawnSync(
    process.execPath,
    [path.join(PACKAGE_ROOT, "recipes/nexus_app_transfer.mjs")],
    {
      cwd: PACKAGE_ROOT,
      encoding: "utf8",
      // Native custody verification may take up to 180 seconds before the recipe runs.
      timeout: 240_000,
      env: { ...process.env, NO_COLOR: "1" },
    },
  );
  assert.equal(
    result.status,
    0,
    `recipe failed\nstdout:\n${result.stdout}\nstderr:\n${result.stderr}`,
  );
  const { expected } = JSON.parse(
    readFileSync(
      new URL("../../../fixtures/sdk/nexus_connect_transfer_v1.json", import.meta.url),
      "utf8",
    ),
  );
  const lines = result.stdout.split(/\r?\n/u);
  assert.ok(lines.includes(`payload hash: ${expected.payload_hash_hex}`), result.stdout);
  assert.ok(
    lines.includes(`signed transaction hash: ${expected.signed_transaction_hash_hex}`),
    result.stdout,
  );
  assert.match(result.stdout, /final status: Applied/u);
});
