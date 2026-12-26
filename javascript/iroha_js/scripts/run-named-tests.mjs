#!/usr/bin/env node
// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

/**
 * Run the tests a gate names, and fail when a name selects nothing.
 *
 * `node --test --test-name-pattern` succeeds when a pattern matches no test, so
 * a renamed or removed test leaves its gate silently. Here every name must
 * select at least one test that ran and passed; a skipped test does not count.
 *
 * Usage: node scripts/run-named-tests.mjs FILE... -- NAME...
 * Each NAME is the source of a regular expression over test names.
 */

import { existsSync } from "node:fs";
import path from "node:path";
import process from "node:process";
import { run } from "node:test";
import { spec } from "node:test/reporters";
import { fileURLToPath } from "node:url";

export function parseArguments(argv) {
  const separator = argv.indexOf("--");
  const files = separator < 0 ? [] : argv.slice(0, separator);
  const names = separator < 0 ? [] : argv.slice(separator + 1);
  if (files.length === 0 || names.length === 0 || names.some((name) => name === "")) {
    throw new Error("usage: run-named-tests.mjs FILE... -- NAME...");
  }
  const missing = files.filter((file) => !existsSync(file));
  if (missing.length !== 0) {
    throw new Error(`test files do not exist: ${missing.join(", ")}`);
  }
  return { files: files.map((file) => path.resolve(file)), names };
}

export async function runNamedTests({ files, names, output = process.stdout }) {
  const patterns = names.map((name) => new RegExp(name, "u"));
  const outcome = names.map(() => ({ passed: 0, skipped: 0 }));
  let failed = 0;
  const events = run({ files, testNamePatterns: patterns });
  events.on("test:fail", (event) => {
    if (event.todo === undefined) failed += 1;
  });
  events.on("test:pass", (event) => {
    // Node reports a file without a selected test as one passing test.
    if (files.includes(path.resolve(event.name))) return;
    patterns.forEach((pattern, index) => {
      if (!pattern.test(event.name)) return;
      if (event.skip === undefined && event.todo === undefined) outcome[index].passed += 1;
      else outcome[index].skipped += 1;
    });
  });
  const report = events.compose(spec);
  report.pipe(output, { end: false });
  await new Promise((resolve, reject) => {
    report.once("end", resolve);
    report.once("error", reject);
  });
  const unmatched = names.flatMap((name, index) => {
    if (outcome[index].passed !== 0) return [];
    return [`${name}: ${outcome[index].skipped === 0 ? "selects no test" : "selects only skipped tests"}`];
  });
  return { failed, unmatched };
}

if (process.argv[1] !== undefined && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const { failed, unmatched } = await runNamedTests(parseArguments(process.argv.slice(2)));
    for (const line of unmatched) process.stderr.write(`named test gate: ${line}\n`);
    process.exitCode = failed !== 0 || unmatched.length !== 0 ? 1 : 0;
  } catch (error) {
    process.stderr.write(`named test gate: ${error.message}\n`);
    process.exitCode = 2;
  }
}
