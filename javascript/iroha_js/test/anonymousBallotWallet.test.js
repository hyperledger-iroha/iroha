// SPDX-License-Identifier: Apache-2.0
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { AnonymousBallotWalletV1, NetworkId } from "../src/index.js";

const fixture = (name) => readFileSync(new URL(
  "../../../fixtures/governance/anonymous_ballot_http_v1/" + name, import.meta.url,
));
const { network, account, assignment } = JSON.parse(fixture("wallet.json"));
const pin = NetworkId.parse(network);
const board = fixture("board.nrt");
const registration = { accountId: account, bodyContext: fixture("body.nrt"), assignmentId: assignment };
const records = { authenticatedSeal: board, board };
const vote = { ...records, choice: "aye", acknowledgement: "example" };

test("the Node wallet requires a pinned network, a private absolute path and exact fields", async () => {
  for (const directory of ["", "relative", "/a\0b", "/a\ud800", "/" + "a".repeat(4096)]) {
    assert.throws(() => new AnonymousBallotWalletV1(directory, pin), TypeError);
  }
  assert.throws(() => new AnonymousBallotWalletV1(tmpdir(), { literal: network }), /NetworkId/u);
  const wallet = new AnonymousBallotWalletV1(tmpdir(), pin);
  assert.equal(JSON.stringify(wallet), "{}");
  await assert.rejects(wallet.prepareRegistration({ ...registration, seed: "reject" }), TypeError);
  await assert.rejects(wallet.prepareRegistration({ ...registration, accountId: "\0" }), TypeError);
  await assert.rejects(wallet.prepareRegistration({ ...registration, assignmentId: assignment.toUpperCase() }), TypeError);
  await assert.rejects(wallet.prepareBallot({ ...vote, choice: "yes" }), TypeError);
  await assert.rejects(wallet.prepareBallot({ ...vote, acknowledgement: true }), TypeError);
  await assert.rejects(wallet.prepareBallot({ ...vote, privateKey: "reject" }), TypeError);
  await assert.rejects(wallet.disclosure(Object.create(records)), TypeError);
  let read = false;
  await assert.rejects(wallet.disclosure({ ...records, get board() { read = true; } }), TypeError);
  assert.equal(read, false);
});

test("local wallet rejects shared, detached, empty and oversized frames before invoking native code", async () => {
  const wallet = new AnonymousBallotWalletV1(tmpdir(), pin);
  const detached = new Uint8Array(16);
  structuredClone(detached, { transfer: [detached.buffer] });
  const shared = new Uint8Array(new SharedArrayBuffer(128));
  Object.defineProperty(shared, "buffer", { value: new ArrayBuffer(128) });
  const oversized = new Uint8Array(684_033);
  Object.defineProperty(oversized, "byteLength", { value: 1 });
  for (const invalid of [shared, detached, oversized, new Uint8Array(), new Uint16Array(3)]) {
    await assert.rejects(wallet.disclosure({ ...records, authenticatedSeal: invalid }), /authenticatedSeal/u);
    await assert.rejects(wallet.prepareBallot({ ...vote, board: invalid }), /board/u);
  }
  await assert.rejects(wallet.prepareRegistration({ ...registration, bodyContext: new Uint8Array(163_841) }), /bodyContext/u);
  await assert.rejects(wallet.prepareBallot({ ...vote, acknowledgement: "a".repeat(4097) }), /acknowledgement/u);
});

test("already aborted wallet calls perform no enrollment or choice write", async (t) => {
  const temp = mkdtempSync(join(tmpdir(), "iroha-ballot-preflight-"));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const directory = join(temp, "seat");
  const wallet = new AnonymousBallotWalletV1(directory, pin);
  const stop = AbortSignal.abort();
  await assert.rejects(wallet.prepareRegistration(registration, stop), { name: "AbortError" });
  await assert.rejects(wallet.prepareBallot(vote, stop), { name: "AbortError" });
  assert.equal(existsSync(directory), false);
});

test("the wallet types connect public enrollment drafts and credential-free envelope submission", () => {
  const result = spawnSync(process.execPath, [
    "./node_modules/typescript/bin/tsc", "--noEmit", "--strict", "--skipLibCheck", "--module",
    "NodeNext", "--moduleResolution", "NodeNext", "--target", "ES2022", "--types", "node",
    "./fixtures/typescript/anonymousBallotWallet.types.ts",
  ], { cwd: fileURLToPath(new URL("..", import.meta.url)), encoding: "utf8" });
  assert.equal(result.status, 0, [result.stdout, result.stderr].filter(Boolean).join("\n"));
});
