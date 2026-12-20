// Browser polling controls exercised independently of native account conversion.
import assert from "node:assert/strict";
import test from "node:test";

import { ToriiBrowserClient } from "../src/toriiBrowserClient.js";

const hash = "ab".repeat(32);
const applied = { hash, scope: "global", resolved_from: "state", status: { kind: "Applied", block_height: 1 } };

test("browser polling validates the observer before a read or a submission", async () => {
  let calls = 0;
  const client = new ToriiBrowserClient("https://torii.example", {
    fetchImpl() { calls++; return Response.json(applied); },
  });
  const options = { onStatus: "invalid" };
  await assert.rejects(client.waitForTransactionStatus(hash, options), /onStatus must be a function/u);
  await assert.rejects(client.submitTransactionAndWait(new Uint8Array(), options), /onStatus must be a function/u);
  assert.equal(calls, 0);
});

test("browser polling honors an explicit null deadline and a finite attempt limit", async (t) => {
  let now = 0;
  t.mock.method(performance, "now", () => now);
  const client = new ToriiBrowserClient("https://torii.example");
  client.getTransactionStatus = () => {
    now += 60_001;
    return null;
  };
  await assert.rejects(client.waitForTransactionStatus(hash, {
    intervalMs: 0, timeoutMs: null, maxAttempts: 2,
  }), { name: "ToriiBrowserTransactionTimeoutError", attempts: 2, message: /after 2 attempts/u });
});

test("browser polling skips the derived attempt cap when maxAttempts is null", async (t) => {
  t.mock.method(performance, "now", () => 0);
  const client = new ToriiBrowserClient("https://torii.example");
  let attempts = 0;
  client.getTransactionStatus = () => (++attempts === 1 ? null : applied);
  const result = await client.waitForTransactionStatus(hash, {
    intervalMs: 0, timeoutMs: 1, maxAttempts: null,
  });
  assert.deepEqual(result, applied);
  assert.equal(attempts, 2);
});
