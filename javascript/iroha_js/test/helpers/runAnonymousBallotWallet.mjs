// SPDX-License-Identifier: Apache-2.0
// Offline cross-SDK exercise. Pass the compiled scripts/tests/parliament_sdk_board.rs helper.
// Only public inputs leave this process. The fixture has no real-chain authority.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { isAbsolute, join } from "node:path";
import { AnonymousBallotWalletV1, NetworkId } from "../../src/index.js";

const [helper] = process.argv.slice(2);
assert.ok(process.argv.length === 3 && isAbsolute(helper), "Expected one absolute SDK board helper path");
const fixture = (name) => readFileSync(new URL(
  "../../../../fixtures/governance/anonymous_ballot_http_v1/" + name, import.meta.url,
));
const { network, account, assignment } = JSON.parse(fixture("wallet.json"));
const parent = realpathSync(mkdtempSync(join(tmpdir(), "iroha-local-ballot-")));
try {
  const directory = join(parent, "seat");
  const open = () => new AnonymousBallotWalletV1(directory, NetworkId.parse(network));
  const wallet = open();
  const registration = await wallet.prepareRegistration({
    accountId: account, assignmentId: assignment, bodyContext: fixture("body.nrt"),
  });
  const proof = join(parent, "public-registration.nrt");
  const boardPath = join(parent, "board.nrt");
  const votePath = join(parent, "vote.nrt");
  writeFileSync(proof, registration.expectedFrame, { flag: "wx", mode: 0o600 });
  const board = execFileSync(helper, ["seal", proof]);
  const records = { authenticatedSeal: board, board };
  const acknowledgement = await wallet.disclosure(records);
  assert.ok(acknowledgement.includes("exactly 3 sealed seats"));
  const vote = { ...records, choice: "aye", acknowledgement };
  const stop = new AbortController();
  const intent = join(directory, "ballot-intent.nrt");
  const ready = join(directory, "ready-ballot.nrt");
  const timer = setInterval(() => {
    if (existsSync(intent)) stop.abort();
  }, 10);
  try {
    await assert.rejects(wallet.prepareBallot(vote, stop.signal), { name: "AbortError" });
  } finally {
    clearInterval(timer);
  }
  assert.equal(existsSync(intent), true);
  assert.equal(existsSync(ready), false);
  const restored = open();
  await assert.rejects(restored.prepareBallot({ ...vote, choice: "nay" }), /confirmed choice/u);
  const envelope = await restored.prepareBallot(vote);
  assert.ok(Buffer.from(envelope).equals(await open().prepareBallot(vote)));
  writeFileSync(boardPath, board, { flag: "wx", mode: 0o600 });
  writeFileSync(votePath, envelope, { flag: "wx", mode: 0o600 });
  const result = execFileSync(helper, ["check", boardPath, votePath], { encoding: "utf8" });
  assert.equal(result.trim(), "stamp_bits=28 proof=valid accepted=1 duplicate=1");
  console.log("registration=valid cancellation=joined retry=identical relock=refused", result.trim());
} finally {
  rmSync(parent, { recursive: true, force: true });
}
