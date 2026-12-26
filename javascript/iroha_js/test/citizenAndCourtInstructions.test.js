// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import baseTest from "node:test";
import { fileURLToPath } from "node:url";

import * as sdk from "../src/instructionBuilders.js";
import { noritoDecodeInstruction, noritoEncodeInstruction } from "../src/norito.js";
import { makeNativeTest } from "./helpers/native.js";

// The Rust codec decodes the same instructions and writes them back byte for byte.
const FIXTURE = JSON.parse(readFileSync(new URL(
  "../../../fixtures/governance/citizen_and_court_instructions_v1.json", import.meta.url,
), "utf8"));
const test = makeNativeTest(baseTest, { require: [] });
const example = (builder) => {
  const found = FIXTURE.cases.find((entry) => entry.builder === builder);
  return structuredClone(found.options);
};

test("citizen and court builders write the shared canonical instructions", () => {
  assert.equal(new Set(FIXTURE.cases.map(({ builder }) => builder)).size, 10);
  for (const { builder, options, instruction } of FIXTURE.cases) {
    const before = structuredClone(options);
    assert.deepEqual(sdk[builder](options), instruction, builder);
    assert.deepEqual(options, before, builder);
    assert.throws(() => sdk[builder]({ ...options, extra: 1 }), /extra/u, builder);
    assert.throws(() => sdk[builder](null), /plain object/u, builder);
  }
});

test("the native codec frames every built instruction and reads it back unchanged", () => {
  // The account prefix of the fixture's literals.
  const prefix = 369;
  for (const { builder, options, instruction } of FIXTURE.cases) {
    const frame = noritoEncodeInstruction(sdk[builder](options), prefix);
    assert.deepEqual(
      JSON.parse(noritoDecodeInstruction(frame, prefix, { parseJson: false })), instruction, builder,
    );
  }
});

test("every field except evidence and the details digest is required", () => {
  const optional = new Set(["detailsDigest", "evidenceHashes"]);
  for (const { builder, options } of FIXTURE.cases) {
    for (const field of Object.keys(options)) {
      const partial = { ...options };
      delete partial[field];
      if (optional.has(field)) assert.doesNotThrow(() => sdk[builder](partial), builder);
      else assert.throws(() => sdk[builder](partial), new RegExp(field, "u"), `${builder} ${field}`);
    }
  }
});

test("a referendum refuses the selectors, words and windows that the ledger refuses", () => {
  const builder = "buildCreateCitizenReferendumInstruction";
  const build = (edit) => sdk[builder]({ ...example(builder), ...edit });
  for (const [edit, pattern] of [
    [{ referendumId: "a/b" }, /referendumId/u],
    [{ referendumId: "ab".repeat(32) }, /proposal identifier/u],
    [{ referendumId: `0X${"AB".repeat(32)}` }, /proposal identifier/u],
    [{ title: "" }, /title/u],
    [{ title: "é".repeat(81) }, /1 to 160 UTF-8 bytes/u],
    [{ title: "two\nlines" }, /control or text-direction/u],
    [{ title: " padded" }, /start or end/u],
    [{ title: "\u202egpj" }, /control or text-direction/u],
    [{ question: "q".repeat(2_001) }, /1 to 2000 UTF-8 bytes/u],
    [{ question: "Yes?\n" }, /start or end/u],
    [{ question: "a\tb" }, /control or text-direction/u],
    [{ question: "\ud800" }, /question/u],
    [{ detailsDigest: "hash:00" }, /detailsDigest/u],
    [{ startHeight: 9, endHeight: 8 }, /endHeight/u],
    [{ startHeight: 1.5 }, /startHeight/u],
  ]) {
    assert.throws(() => build(edit), pattern, JSON.stringify(edit));
  }
  // Joiners shape Persian text and emoji.
  const { title } = build({ title: "می\u200cخواهم 👩\u200d🚀" }).CreateCitizenReferendumV1;
  assert.equal(title, "می\u200cخواهم 👩\u200d🚀");
  const last = 2n ** 64n - 1n;
  assert.equal(build({ endHeight: last }).CreateCitizenReferendumV1.end_height, last);
});

test("bonds and offers are positive, and a court may give one side nothing", () => {
  const register = "buildRegisterCitizenInstruction";
  const open = "buildOpenAssetEscrowInstruction";
  const resolve = "buildResolveEscrowDisputeInstruction";
  for (const builder of [register, open]) {
    assert.throws(() => sdk[builder]({ ...example(builder), amount: "0" }), /amount/u, builder);
    assert.throws(() => sdk[builder]({ ...example(builder), amount: 5 }), /lossless/u, builder);
  }
  const decision = sdk[resolve]({ ...example(resolve), buyerAmount: "0", sellerAmount: 7n });
  assert.equal(decision.ResolveEscrowDispute.buyer_amount, "0");
  assert.equal(decision.ResolveEscrowDispute.seller_amount, "7");
  const [hash] = example(open).evidenceHashes;
  assert.throws(
    () => sdk[open]({ ...example(open), evidenceHashes: Array(65).fill(hash) }),
    /at most 64/u,
  );
});

baseTest("the public types admit exactly these builder inputs", () => {
  const result = spawnSync(process.execPath, [
    fileURLToPath(new URL("../node_modules/typescript/bin/tsc", import.meta.url)),
    "--ignoreConfig", "--noEmit", "--strict", "--target", "ES2022", "--module", "NodeNext",
    "--moduleResolution", "NodeNext", "--types", "node",
    fileURLToPath(new URL("./fixtures/typescript/citizenAndCourtInstructions.types.ts", import.meta.url)),
  ], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stdout + result.stderr);
});
