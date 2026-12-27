// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

// Run with Node from a reviewed Iroha checkout. This builds a test-only
// module from that checkout. It never replaces the installed wallet binding.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { checkStockNativeIntegration, checkStockWalletIntegration } from "./stockNativeIntegration.js";

const root = fileURLToPath(new URL("../../../../", import.meta.url));
const run = (exe, args, targetDir) => execFileSync(exe, args, {
  env: targetDir ? { ...process.env, CARGO_TARGET_DIR: targetDir } : process.env,
  cwd: root, maxBuffer: 32 * 1024 * 1024, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"],
});
run("python3", ["-B", "scripts/check_stock_replay_profile.py"]);
const vector = run("cargo", [
  "test", "--locked", "-p", "iroha_core_privacy", "--lib",
  "execution_proofs::stock::tests::stock_native_wallet_vector", "--", "--exact", "--nocapture",
], process.env.STOCK_REPLAY_TARGET_DIR).split("\n").filter(line => line.startsWith("STOCK_VECTOR="));
assert.equal(vector.length, 1, "expected exactly one Rust-generated Stock vector");
const outputs = run("cargo", [
  "build", "--locked", "-p", "iroha_js_host", "--lib", "--message-format=json-render-diagnostics",
], process.env.STOCK_HOST_TARGET_DIR).trim().split("\n").map(line => JSON.parse(line))
  .filter(item => item.reason === "compiler-artifact" && item.target.name === "iroha_js_host")
  .flatMap(item => item.filenames.filter(name => /\.(?:so|dll|dylib)$/u.test(name)));
assert.equal(outputs.length, 1, "expected the current native test artifact");
const dir = mkdtempSync(join(tmpdir(), "iroha-stock-native-"));
try {
  run("python3", ["-B", "scripts/check_stock_replay_profile.py"]);
  const path = join(dir, "iroha_js_host.node");
  copyFileSync(outputs[0], path);
  const binding = createRequire(import.meta.url)(path);
  const checked = await checkStockNativeIntegration(binding, vector[0].slice("STOCK_VECTOR=".length));
  // The signed wallet fixture has a real two-minute expiry. Build and run it
  // last, then submit its public artifacts to the browser review immediately.
  const receipts = run("cargo", [
    "test", "--locked", "-p", "iroha_wallet", "--lib",
    "stock::signing::tests::stock_wallet_authenticates_its_own_relay_and_full_payout_at_successive_heights",
    "--", "--exact", "--nocapture",
  ], process.env.STOCK_HOST_TARGET_DIR).split("\n").filter(line => line.startsWith("STOCK_WALLET="));
  assert.equal(receipts.length, 1, "expected exactly one wallet settlement and claim");
  const wallet = await checkStockWalletIntegration(binding, receipts[0].slice("STOCK_WALLET=".length));
  run("python3", ["-B", "scripts/check_stock_replay_profile.py"]);
  process.stdout.write(JSON.stringify({ ...checked, wallet }) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
