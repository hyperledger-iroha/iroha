//! Standalone transaction submission with an injected signer and offline Torii client.
import assert from "node:assert/strict";
import { test } from "node:test";

import { createNativeRuntime } from "../src/nativeRuntime.js";
import { NetworkId } from "../src/networkId.js";
import { ToriiBrowserClient } from "../src/toriiBrowserClient.js";
import { ToriiClient } from "../src/toriiClient.js";
import { isIdempotentSubmissionRejection, ToriiHttpError } from "../src/toriiErrors.js";
import { _createTransactionApi } from "../src/transaction.js";

const wire = Buffer.from([1, 0xaa]);
const hash = "ab".repeat(32);
const applied = {
  hash,
  scope: "global",
  resolved_from: "state",
  status: { kind: "Applied", block_height: 1 },
};

function fixture(input = wire) {
  const calls = [];
  const api = _createTransactionApi(createNativeRuntime({
    signTransaction() {
      calls.push("sign");
      return wire;
    },
    hashSignedTransaction() {
      calls.push("hash");
      return Buffer.from(hash, "hex");
    },
  }));
  const client = new ToriiClient("https://torii.example", {
    fetchImpl: () => assert.fail("unexpected fetch"),
  });
  client.submitTransaction = async () => {
    calls.push("submit");
    return { accepted: true };
  };
  client.waitForTransactionStatus = async (id, { intervalMs, timeoutMs }) => {
    calls.push({ id, intervalMs, timeoutMs });
    return applied;
  };
  return { calls, client, submit: (options) => api.submitSignedTransaction(client, input, options) };
}

test("submitSignedTransaction checks wait options before signing, hashing or submission", async () => {
  const { calls, submit } = fixture();
  const signing = {
    networkId: NetworkId.fromBytes(new Uint8Array(32).fill(1)),
    privateKey: Buffer.alloc(32, 1),
  };
  for (const [options, error] of [
    [null, /plain object/u],
    [[], /plain object/u],
    [{ ...signing, waitForCommit: "false" }, /waitForCommit/u],
    [{ ...signing, waitForCommit: true, pollIntervalMs: -1 }, /intervalMs/u],
    [{ ...signing, waitForCommit: true, timeoutMs: 0.5 }, /timeoutMs/u],
    [{ ...signing, timeoutMs: Infinity }, /timeoutMs/u],
  ]) {
    await assert.rejects(submit(options), error);
  }
  assert.deepEqual(calls, []);
});

test("submitSignedTransaction retains the original wait options across the POST", async () => {
  const { calls, submit } = fixture();
  const options = { waitForCommit: true, pollIntervalMs: 0, timeoutMs: 1200 };
  const pending = submit(options);
  Object.assign(options, { waitForCommit: false, pollIntervalMs: -1, timeoutMs: -1 });
  assert.deepEqual(await pending, { hash, submission: { accepted: true }, status: applied });
  assert.deepEqual(calls, ["hash", "submit", { id: hash, intervalMs: 0, timeoutMs: 1200 }]);
});

test("submitSignedTransaction checks cancellation before signing and before dispatch", async () => {
  const signing = {
    waitForCommit: true,
    networkId: NetworkId.fromBytes(new Uint8Array(32).fill(1)),
    privateKey: Buffer.alloc(32, 1),
  };
  for (const phase of ["before signing", "waiter lookup", "submitter lookup", "key lookup"]) {
    const { client, calls, submit } = fixture();
    const controller = new AbortController();
    const reason = new Error(phase);
    const options = { ...signing, signal: controller.signal };
    if (phase === "before signing") {
      controller.abort(reason);
    } else if (phase === "key lookup") {
      Object.defineProperty(options, "privateKey", {
        get() {
          controller.abort(reason);
          return signing.privateKey;
        },
      });
    } else {
      const key = phase === "waiter lookup" ? "waitForTransactionStatus" : "submitTransaction";
      const method = client[key];
      Object.defineProperty(client, key, {
        get() {
          controller.abort(reason);
          return method;
        },
      });
    }
    await assert.rejects(submit(options), (error) => error === reason);
    assert.deepEqual(calls, []);
  }
});

test("submitSignedTransaction cancels a stalled submission or wait without another operation", async () => {
  for (const phase of ["submit", "submit and wait", "wait"]) {
    const { client, calls, submit } = fixture();
    const controller = new AbortController();
    const { signal } = controller;
    const ready = Promise.withResolvers();
    const pending = Promise.withResolvers();
    const block = (_value, options) => {
      options?.signal?.addEventListener("abort", (event) => event.stopImmediatePropagation());
      ready.resolve(options?.signal);
      return pending.promise;
    };
    if (phase === "wait") client.waitForTransactionStatus = block;
    else client.submitTransaction = block;
    const result = submit({ waitForCommit: phase !== "submit", signal }).catch((reason) => reason);
    const delegated = await ready.promise;
    controller.abort(null);
    try {
      assert.equal(await Promise.race([result, new Promise((resolve) => setImmediate(resolve))]), null, phase);
      assert.equal(delegated.aborted, true);
      assert.equal(delegated.reason, null);
    } finally {
      pending.reject(new Error("late failure"));
      await result;
    }
    assert.deepEqual(calls, phase === "wait" ? ["hash", "submit"] : ["hash"]);
  }
});

test("submitSignedTransaction keeps an explicit null deadline when waiting for finality", async (t) => {
  let elapsed = 0;
  t.mock.method(performance, "now", () => elapsed);
  const { client, submit } = fixture();
  client.waitForTransactionStatus = (_hash, { timeoutMs }) => {
    elapsed += 30_001;
    assert.equal(timeoutMs, null);
    return applied;
  };
  assert.deepEqual((await submit({ waitForCommit: true, timeoutMs: null })).status, applied);
});

test("submitSignedTransaction checks and retains its waiter before dispatch", async () => {
  const { client, calls, submit } = fixture();
  const wait = client.waitForTransactionStatus;
  client.waitForTransactionStatus = undefined;
  await assert.rejects(submit({ waitForCommit: true }), /waitForTransactionStatus/u);
  assert.deepEqual(calls, []);
  assert.equal((await submit({ waitForCommit: false })).hash, hash);
  client.waitForTransactionStatus = wait;
  client.submitTransaction = async () => { client.waitForTransactionStatus = undefined; };
  assert.deepEqual((await submit({ waitForCommit: true })).status, applied);
});

test("submitSignedTransaction validates delegated finality after duplicate admission", async () => {
  const { client, submit } = fixture();
  client.submitTransaction = async () => {
    throw new ToriiHttpError({ status: 409, expected: [202], envelopeCode: "already_committed" });
  };
  for (const status of [
    undefined, { ...applied, hash: "cd".repeat(32) }, { ...applied, scope: "local" },
    { ...applied, resolved_from: "cache" }, { ...applied, status: { kind: "Rejected" } },
    { ...applied, status: { kind: "Applied", block_height: 0 } },
  ]) {
    client.waitForTransactionStatus = async () => status;
    await assert.rejects(submit({ waitForCommit: true }),
      (error) => error.hashHex === hash && /Applied/u.test(error.message));
  }
});

test("submitSignedTransaction polls the local hash after typed duplicate responses only when waiting", async () => {
  for (const envelopeCode of ["already_committed", "already_enqueued"]) {
    const { calls, client, submit } = fixture();
    const rejectCode = `PRTRY:${envelopeCode.toUpperCase()}`;
    const duplicate = new ToriiHttpError({
      status: 409, envelopeCode, rejectCode, details: { reject_code: rejectCode },
    });
    client.submitTransaction = async () => { throw duplicate; };
    await assert.rejects(submit({ waitForCommit: false }), (error) => error === duplicate);
    assert.deepEqual(await submit({ waitForCommit: true }), { hash, submission: null, status: applied });
    assert.deepEqual(calls, ["hash", "hash", { id: hash, intervalMs: 500, timeoutMs: 30_000 }]);
  }
});

test("duplicate recovery binds every supplied transaction identity to the local hash", async () => {
  const otherHash = "cd".repeat(32);
  for (const key of ["entrypoint_hash", "tx_hash"]) {
    const { client, calls, submit } = fixture();
    const duplicate = (value) => new ToriiHttpError({
      status: 409, expected: [202], envelopeCode: "already_enqueued", details: { [key]: value },
    });
    for (const value of [otherHash, hash.toUpperCase(), ""]) {
      const error = duplicate(value);
      client.submitTransaction = async () => { throw error; };
      await assert.rejects(submit({ waitForCommit: true }), (received) => received === error);
    }
    assert.deepEqual(calls, ["hash", "hash", "hash"]);
    client.submitTransaction = async () => { throw duplicate(hash); };
    assert.deepEqual(await submit({ waitForCommit: true }), { hash, submission: null, status: applied });
  }
});

test("submitSignedTransaction propagates unrelated submission errors without polling", async () => {
  const { calls, client, submit } = fixture();
  const failures = [
    new ToriiHttpError({ status: 409, envelopeCode: "transaction_rejected" }),
    new ToriiHttpError({ status: 400, envelopeCode: "already_committed" }),
    new ToriiHttpError({ status: 409, expected: [200], envelopeCode: "already_committed" }),
    new ToriiHttpError({ status: 409, envelopeCode: "already_committed", code: "transaction_rejected" }),
    new Error("already_enqueued"),
  ];
  for (const failure of failures) {
    client.submitTransaction = async () => { throw failure; };
    await assert.rejects(submit({ waitForCommit: true }), (error) => error === failure);
  }
  assert.deepEqual(calls, failures.map(() => "hash"));
});

test("Node and browser 409 decoding requires a duplicate envelope and consistent reject codes", async () => {
  const committed = "PRTRY:ALREADY_COMMITTED";
  const enqueued = "PRTRY:ALREADY_ENQUEUED";
  const client = new ToriiClient("https://torii.example", {
    fetchImpl: () => assert.fail("unexpected fetch"),
  });
  for (const [code, header, details, expected] of [
    ["already_committed", null, undefined, true],
    ["already_enqueued", null, { reject_code: enqueued }, true],
    ["already_committed", committed, { reject_code: committed }, true],
    [undefined, committed, undefined, false],
    ["transaction_rejected", committed, { reject_code: committed }, false],
    ["already_committed", "transaction_rejected", { reject_code: committed }, false],
    ["already_enqueued", committed, undefined, false],
    ["already_committed", committed, { reject_code: enqueued }, false],
    ["already_committed", committed, { axt: { code: "transaction_rejected" } }, false],
  ]) {
    const response = () => Response.json({ code, message: "queue result", details }, {
      status: 409,
      headers: header ? { "x-iroha-reject-code": header } : {},
    });
    const nodeError = await client._buildHttpError(response(), [202]);
    assert.equal(isIdempotentSubmissionRejection(nodeError, hash), expected);
    const browser = new ToriiBrowserClient("https://torii.example", { fetchImpl: response });
    await assert.rejects(
      browser._json("POST", "/v1/pipeline/transactions", { rawBody: wire, successStatuses: [202] }),
      (error) => {
        assert.ok(error instanceof ToriiHttpError);
        assert.equal(isIdempotentSubmissionRejection(error, hash), expected);
        return true;
      },
    );
  }
});

test("submitSignedTransaction takes ownership of the bytes before consulting a delegate", async () => {
  const input = Buffer.from(wire);
  const { client, submit } = fixture(input);
  const wait = client.waitForTransactionStatus;
  Object.defineProperty(client, "waitForTransactionStatus", {
    get() {
      input.fill(0);
      return wait;
    },
  });
  client.submitTransaction = async (sent) => assert.deepEqual(sent, wire);
  assert.deepEqual((await submit({ waitForCommit: true })).status, applied);
});
