#!/usr/bin/env node
// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync } from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import { buildDistribution } from "./build-dist.mjs";
import { collectTestFiles } from "./run-tests.mjs";

const SCRIPT_DIRECTORY = path.dirname(fileURLToPath(import.meta.url));
const SDK_DIRECTORY = path.resolve(SCRIPT_DIRECTORY, "..");
const TEST_DIRECTORY = path.join(SDK_DIRECTORY, "test");

const PROFILE_FILES = Object.freeze({
  heavy: Object.freeze(["sorafsChunker.oneGib.test.js"]),
  "native-provenance": Object.freeze(["nativeBuildProvenance.test.js"]),
  "payment-native": Object.freeze(["nativePayment.native.test.js", "nativePayment.positive.native.test.js"]),
  "sorafs-native": Object.freeze([
    "cancelAssetLockV1.test.js",
    "sorafsAppealFinanceValidation.test.js",
    "sorafsFixtureBundleValidation.test.js",
    "sorafsGatewayKaigi.native.test.js",
    "sorafsOrderbookSubmission.test.js",
    "sorafsOrchestrator.parity.test.js",
    "sorafsPdpValidation.test.js",
  ]),
});

const UNIT_EXCLUSIONS = new Set([
  "integrationTorii.test.js",
  // The positive boundary suite consumes a fresh Rust-generated proof corpus.
  "nativePayment.positive.native.test.js",
  ...PROFILE_FILES.heavy,
]);

function selectedTests(profile) {
  if (profile === "unit") {
    // Profiles sort complete paths using the same separator on every platform.
    return collectTestFiles(TEST_DIRECTORY)
      .map((file) => path.relative(TEST_DIRECTORY, file).split(path.sep).join("/"))
      .filter((file) => !UNIT_EXCLUSIONS.has(file))
      .sort();
  }
  const files = PROFILE_FILES[profile];
  if (!files) {
    throw new Error(
      `unknown JavaScript test profile ${JSON.stringify(profile)}; expected unit, native-provenance, payment-native, sorafs-native, or heavy`,
    );
  }
  // Node ignores a listed file that does not exist when another one does.
  const missing = files.filter((file) => !existsSync(path.join(TEST_DIRECTORY, file)));
  if (missing.length > 0) {
    throw new Error(`JavaScript test profile ${profile} names missing files: ${missing.join(", ")}`);
  }
  return files;
}

function relayAndInspect(stream, destination, unsatisfied) {
  let pending = "";
  function inspect(line) {
    if (/# (?:SKIP|TODO)(?:\s|$)/u.test(line)) unsatisfied.push(line.trim());
  }

  stream.setEncoding("utf8");
  stream.on("data", (chunk) => {
    destination.write(chunk);
    const lines = (pending + chunk).split(/\r?\n/u);
    pending = lines.pop();
    lines.forEach(inspect);
  });
  stream.on("end", () => inspect(pending));
}

async function run(profile) {
  const files = selectedTests(profile);
  if (files.length === 0) {
    throw new Error(`JavaScript test profile ${profile} selected no tests`);
  }
  const testArguments = ["--test", "--test-reporter=tap"];
  if (profile === "unit") {
    // Publish before readers start, then isolate tests that change publication state.
    await buildDistribution();
    testArguments.push("--test-concurrency=1");
  }
  testArguments.push(...files.map((file) => path.join("test", file)));
  const child = spawn(process.execPath, testArguments, {
    cwd: SDK_DIRECTORY,
    stdio: ["inherit", "pipe", "pipe"],
  });
  const unsatisfied = [];
  relayAndInspect(child.stdout, process.stdout, unsatisfied);
  relayAndInspect(child.stderr, process.stderr, unsatisfied);

  // Wait for both output streams to drain before checking the final TAP lines.
  const [code, signal] = await once(child, "close");
  if (signal) {
    throw new Error(`JavaScript test profile ${profile} terminated by ${signal}`);
  }
  if (code !== 0) {
    throw new Error(`JavaScript test profile ${profile} exited with code ${code}`);
  }
  if (unsatisfied.length !== 0) {
    throw new Error(
      `JavaScript test profile ${profile} reported skipped or todo tests:\n${unsatisfied.join("\n")}`,
    );
  }
}

const profile = process.argv[2] ?? "unit";
run(profile).catch((error) => {
  console.error(`[javascript-tests] ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 1;
});
