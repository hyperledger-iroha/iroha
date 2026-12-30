// SPDX-License-Identifier: Apache-2.0
// These cases require the current authenticated Node binding. No SDK-side prover substitutes.
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { AnonymousBallotWalletV1, NetworkId } from "../src/index.js";
import { getNativeBinding } from "../src/native.js";

const native = getNativeBinding();
const fixture = (name) => readFileSync(new URL(
  "../../../fixtures/governance/anonymous_ballot_http_v1/" + name, import.meta.url,
));
const { network, account, assignment } = JSON.parse(fixture("wallet.json"));
const pin = NetworkId.parse(network);
const board = fixture("board.nrt");
const registration = { accountId: account, assignmentId: assignment, bodyContext: fixture("body.nrt") };

function seat(t) {
  const parent = realpathSync(mkdtempSync(join(tmpdir(), "iroha-local-ballot-")));
  t.after(() => rmSync(parent, { recursive: true, force: true }));
  return join(parent, "seat");
}

test("native wallet jobs are opaque, cancellable and single-use", async (t) => {
  const directory = seat(t);
  for (const forged of [{}, Object.create(null), 0, null, directory]) {
    assert.throws(() => native.parliamentWalletCancelV1(forged));
    assert.throws(() => native.parliamentWalletFinishV1(forged));
  }
  const handle = native.parliamentWalletStartBallotV1(directory, network, board, board, "nay", "wrong");
  // No pending result can be published before the single native finish decision.
  assert.equal(native.parliamentWalletCancelV1(handle), true);
  assert.equal(native.parliamentWalletCancelV1(handle), true);
  await assert.rejects(native.parliamentWalletFinishV1(handle), /operation cancelled/u);
  await assert.rejects(native.parliamentWalletFinishV1(handle), /result already taken/u);
  const completed = native.parliamentWalletStartBallotV1(directory, network, board, board, "nay", "wrong");
  await assert.rejects(native.parliamentWalletFinishV1(completed), /not acknowledged/u);
  assert.equal(native.parliamentWalletCancelV1(completed), false);
  assert.equal(existsSync(directory), false);
});

test("native admission refuses shared and oversized inputs even through raw binding calls", (t) => {
  const directory = seat(t);
  const shared = new Uint8Array(new SharedArrayBuffer(1));
  Object.defineProperty(shared, "buffer", { value: new ArrayBuffer(1) });
  const detached = new Uint8Array(1);
  structuredClone(detached, { transfer: [detached.buffer] });
  for (const value of [shared, detached, new Uint16Array(1), new Uint8Array(), new Uint8Array(684_033)]) {
    assert.throws(() => native.parliamentWalletDisclosureV1(network, value, board));
    assert.throws(() => native.parliamentWalletStartBallotV1(directory, network, board, value, "aye", "no"));
  }
  assert.throws(() => native.parliamentWalletStartRegistrationV1(
    directory, network, account, new Uint8Array(163_841), assignment,
  ));
  for (const value of ["", "\ud800", "\0", "x".repeat(4097), "界".repeat(1366)]) {
    assert.throws(() => native.parliamentWalletStartRegistrationV1(
      directory, network, value, registration.bodyContext, assignment,
    ), /invalid Parliament wallet input/u);
    assert.throws(() => native.parliamentWalletStartBallotV1(
      directory, network, board, board, "aye", value,
    ), /invalid Parliament wallet input/u);
  }
  assert.throws(() => native.parliamentWalletDisclosureV1("n".repeat(129), board, board));
  assert.throws(() => native.parliamentWalletStartBallotV1(directory, network, board, board, "abstain!", "yes"));
  assert.equal(existsSync(directory), false);
});

test("disclosure snapshots both inputs and binds the network, roster and choice acknowledgement", async (t) => {
  const directory = seat(t);
  const wallet = new AnonymousBallotWalletV1(directory, pin);
  const copy = Buffer.from(board);
  const pending = wallet.disclosure({ authenticatedSeal: copy, board: copy });
  copy.fill(0);
  const acknowledgement = await pending;
  assert.ok(acknowledgement.includes(network));
  for (const text of ["running counts are public", "exactly 3 sealed seats", "a unanimous result",
    "no anonymity guarantee", "Network metadata"]) {
    assert.ok(acknowledgement.includes(text), text);
  }
  const records = { authenticatedSeal: board, board };
  const other = new AnonymousBallotWalletV1(directory, NetworkId.fromBytes(Buffer.alloc(32, 0x05)));
  await assert.rejects(other.disclosure(records), /mismatched Parliament board/u);
  await assert.rejects(wallet.disclosure({ ...records, board: copy }), /mismatched Parliament board/u);
  const choice = { ...records, choice: "abstain", acknowledgement };
  await assert.rejects(wallet.prepareBallot({ ...choice, acknowledgement: acknowledgement + " " }), /not acknowledged/u);
  // The authenticated fixture has opened. Only this local seat is missing.
  await assert.rejects(wallet.prepareBallot(choice), /wallet storage unavailable or inconsistent/u);
  assert.equal(existsSync(directory), false);
});

test("the native wallet joins after abort and refuses an assignment from another seat", async (t) => {
  const directory = seat(t);
  const wallet = new AnonymousBallotWalletV1(directory, pin);
  await assert.rejects(wallet.prepareRegistration({ ...registration, assignmentId: "ea".repeat(32) }),
    /conflicting Parliament enrollment/u);
  assert.equal(existsSync(directory), false);
  const stop = new AbortController();
  stop.signal.addEventListener("abort", (event) => event.stopImmediatePropagation());
  const pending = wallet.prepareRegistration(registration, stop.signal);
  stop.abort();
  await assert.rejects(pending, { name: "AbortError" });
  assert.equal(existsSync(join(directory, "registration.nrt")), false);
});

test("the public draft contains the genuine enrollment proof and retries return the same local frame", async (t) => {
  const directory = seat(t);
  const wallet = new AnonymousBallotWalletV1(directory, pin);
  const bodyContext = Buffer.from(registration.bodyContext);
  const pending = wallet.prepareRegistration({ ...registration, bodyContext });
  bodyContext.fill(0);
  const result = await pending;
  assert.equal(Buffer.from(result.instruction.registration.proof, "base64").length, 160_148);
  assert.ok(readFileSync(join(directory, "registration.nrt")).equals(result.expectedFrame));
  const reopened = new AnonymousBallotWalletV1(directory, pin);
  const retry = await reopened.prepareRegistration(registration);
  assert.ok(retry.expectedFrame.equals(result.expectedFrame));
  assert.ok(JSON.stringify(retry.instruction) === JSON.stringify(result.instruction));
});
