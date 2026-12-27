// One-shot faucet transport with the native envelope verifier isolated from HTTP.
import { test } from "node:test";
import assert from "node:assert/strict";
import { AccountAddress } from "../src/address.js";
import { _claimFaucetWithRuntime, solveFaucetPuzzle } from "../src/accountFaucet.js";
import { FaucetClaimError } from "../src/index.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { NetworkId } from "../src/networkId.js";
import { ToriiClient, TransactionStatusError, TransactionTimeoutError } from "../src/toriiClient.js";

const networkId = NetworkId.fromBytes(Buffer.alloc(32, 7));
const requestId = "a1".repeat(32);
const hash = "ab".repeat(32);
const faucet = "/v1/accounts/faucet";
const json = (value, status = 200, headers = {}) => new Response(
  typeof value === "string" ? value : JSON.stringify(value),
  { status, headers: { "content-type": "application/json", ...headers } },
);

function harness(t, respond, { prepare, policy } = {}) {
  t.mock.method(AccountAddress, "parseEncoded", (text) => ({
    chainDiscriminant: 369, address: { toI105: () => text },
  }));
  const calls = [];
  const waits = [];
  let binding;
  const runtime = createNativeRuntime({
    accountFaucetBindingJson(_claim, id, expiresAt) {
      binding = {
        schema: "iroha.prepared-operation.binding.v1", kind: "faucet", request_id: id,
        execution_expires_at_unix_ms: expiresAt, semantic_hash_hex: "a3".repeat(32),
      };
      return JSON.stringify(binding);
    },
    verifyAccountFaucetPreparedTransactionJson({ preparedJson }) {
      assert.equal(preparedJson, '{ "prepared": true }');
      return hash;
    },
  });
  const client = new ToriiClient("https://node.example", {
    maxRetries: 2, retryMethods: ["POST"], backoffInitialMs: 1,
    fetchImpl: async (url, init) => {
      const path = new URL(url).pathname;
      calls.push({ path, init });
      if (path === faucet + "/policy") return policy?.() ?? json({
        schema_version: 1, network_id: networkId.toString(), network_prefix: 369,
        authority: "authority", authority_public_key: "public", asset_definition_id: "asset", amount: "1",
      });
      if (path === faucet + "/puzzle") return json({
        algorithm: "scrypt-leading-zero-bits-v1", anchor_block_hash_hex: "ab".repeat(32),
        anchor_height: 7, chain_discriminant: 369, challenge_salt_hex: null,
        difficulty_bits: 1, max_anchor_age_blocks: 5, network_id: networkId.toString(),
        scrypt_log_n: 4, scrypt_r: 1, scrypt_p: 1,
      });
      if (path === faucet + "/prepare") return prepare?.(init) ?? json('{ "prepared": true }');
      assert.equal(path, faucet);
      assert.equal(init.body, '{ "prepared": true }');
      return respond({
        schema: "iroha.prepared-transaction-submit.v1", operation: "faucet", binding,
        transaction_hash_hex: hash, outcome: "Pending",
      }, init);
    },
  });
  client.waitForTransactionStatus = async (id) => {
    waits.push(id);
    return { hash: id, scope: "global", resolved_from: "state", status: { kind: "Applied", block_height: 7 } };
  };
  const claim = (options) => _claimFaucetWithRuntime(runtime, client, { networkId, accountId: "payee" },
    { requestId, concurrency: 1, ...options });
  return { calls, waits, claim, client, runtime };
}

test("the faucet sends each prepared claim once and keeps the verified identity on lost admission", async (t) => {
  const { calls, waits, claim } = harness(t, () => { throw new TypeError("connection lost"); });
  const error = await claim().catch((cause) => cause);
  assert.equal(calls.filter(({ path }) => path === faucet).length, 1);
  assert.ok(error instanceof FaucetClaimError);
  assert.throws(() => { error.hashHex = "different"; }, TypeError);
  assert.throws(() => { error.requestId = "different"; }, TypeError);
  assert.equal(error.hashHex, hash);
  assert.equal(error.requestId, requestId);
  assert.equal(error.retryable, false);
  assert.equal(error.submissionState, "unknown");
  assert.match(error.cause.message, /connection lost/u);
  assert.deepEqual(waits, []);
});

test("faucet acknowledgements must name the exact bound operation before polling", async (t) => {
  let reply;
  const { waits, claim } = harness(t, (receipt) => reply(receipt));
  for (const malformed of [
    (r) => json({ ...r, schema: "invalid" }),
    (r) => json({ ...r, transaction_hash_hex: "bd".repeat(32) }),
    (r) => json({ ...r, operation: "onboarding" }),
    (r) => json({ ...r, binding: null }),
    (r) => json({ ...r, binding: { ...r.binding, request_id: "ac".repeat(32) } }),
    (r) => json({ ...r, binding: { ...r.binding, execution_expires_at_unix_ms: 1 } }),
    (r) => json({ ...r, binding: { ...r.binding, semantic_hash_hex: "cd".repeat(32) } }),
    (r) => json({ ...r, binding: { ...r.binding, extra: true } }),
    (r) => json({ ...r, extra: true }),
    (r) => json({ ...r, outcome: "Unknown" }),
    (r) => json({ ...r, outcome: "Applied" }, 202),
    (r) => json(JSON.stringify(r).replace("{", '{"outcome":"Rejected",')),
    (r) => json(r, 202, { "x-iroha-reject-code": "denied" }),
    (r) => json(r, 202, { "content-type": "text/plain" }),
    (r) => json(r, 202, { "x-iroha-entrypoint-hash": "cd".repeat(32) }),
    (r) => ({
      status: 202, headers: json(r).headers, body: json(r).body, url: "https://node.example/elsewhere",
    }),
  ]) {
    reply = malformed;
    await assert.rejects(claim(), { name: "FaucetClaimError", hashHex: hash, requestId }, String(malformed));
  }
  assert.deepEqual(waits, []);
});

test("a matching faucet result still waits for exact execution and rejects explicit refusal", async (t) => {
  let outcome = "Rejected";
  const { calls, waits, claim } = harness(t, (r) => json({ ...r, outcome }, outcome === "Pending" ? 202 : 200));
  await assert.rejects(claim(), { submissionState: "rejected", message: /was rejected/u, hashHex: hash, requestId });
  assert.deepEqual(waits, []);
  for (outcome of ["Pending", "Applied"]) {
    assert.deepEqual(await claim(), { hash, blockHeight: 7 });
  }
  assert.deepEqual(waits, [hash, hash]);
  for (const { init } of calls) assert.equal(init.redirect, "error");
});

test("the faucet never dispatches with a pre-cancelled signal or an invalid claim budget", async (t) => {
  const { calls, claim } = harness(t, (r) => json(r));
  const reason = new Error("cancel before policy");
  await assert.rejects(claim({ signal: AbortSignal.abort(reason) }), (error) => error === reason);
  await assert.rejects(claim({ executionTtlMs: Number.MAX_SAFE_INTEGER }), /expir/iu);
  await assert.rejects(claim({ concurrency: 0 }), /concurrency/u);
  await assert.rejects(claim({ requestId: [requestId] }), /requestId/u);
  assert.deepEqual(calls, []);
});

test("a cancelled faucet dispatch retains the hash even when fetch ignores its signal", async (t) => {
  const controller = new AbortController();
  const { claim, waits } = harness(t, (r) => {
    controller.abort(new Error("lost acknowledgement"));
    return json(r, 202);
  });
  await assert.rejects(claim({ signal: controller.signal }), {
    name: "FaucetClaimError", hashHex: hash, requestId,
  });
  assert.deepEqual(waits, []);
});

test("faucet policy must identify the selected account network before any puzzle", async (t) => {
  let next;
  const { calls, claim } = harness(t, (r) => json(r), { policy: () => next() });
  for (const fields of [{ schema_version: 2 }, { network_prefix: 1 }]) {
    next = () => json({
      schema_version: 1, network_prefix: 369, network_id: networkId.toString(),
      authority_public_key: "public", ...fields,
    });
    await assert.rejects(claim(), /faucet policy must be V1/u);
  }
  next = () => json(" ".repeat(24 * 1024) + "{}");
  await assert.rejects(claim(), /24576/u);
  assert.deepEqual(calls.map(({ path }) => path), [faucet + "/policy", faucet + "/policy", faucet + "/policy"]);
});

test("an explicit stale-anchor refusal refreshes the puzzle with the same request and expiry", async (t) => {
  const prepared = [];
  const { calls, claim } = harness(t, (r) => json(r, 202), {
    prepare(init) {
      prepared.push(JSON.parse(init.body).binding);
      if (prepared.length === 1) return json({ code: "faucet_pow_anchor_stale", message: "stale" }, 400);
      return undefined;
    },
  });
  assert.deepEqual(await claim(), { hash, blockHeight: 7 });
  assert.equal(prepared.length, 2);
  assert.equal(prepared[1].request_id, requestId);
  assert.equal(prepared[0].execution_expires_at_unix_ms, prepared[1].execution_expires_at_unix_ms);
  assert.equal(calls.filter(({ path }) => path === faucet + "/puzzle").length, 2);
  assert.equal(calls.filter(({ path }) => path === faucet).length, 1);
});

test("a lost prepare response cannot cause automatic replay or a claim", async (t) => {
  const { calls, claim } = harness(t, (r) => json(r), {
    prepare() { throw new TypeError("prepare lost"); },
  });
  await assert.rejects(claim(), /prepare lost/u);
  assert.equal(calls.filter(({ path }) => path === faucet + "/prepare").length, 1);
  assert.equal(calls.filter(({ path }) => path === faucet).length, 0);
});

test("policy discovery does not consume the faucet execution lifetime", async (t) => {
  let now = 1000;
  t.mock.method(Date, "now", () => now);
  let expiresAt;
  const { claim } = harness(t, (r) => {
    expiresAt = r.binding.execution_expires_at_unix_ms;
    return json(r, 202);
  }, {
    policy() { now += 1000; },
  });
  await claim({ executionTtlMs: 100 });
  assert.equal(expiresAt, 2100);
});

test("proof of work stops between attempts at the execution deadline", async (t) => {
  let now = 1000;
  t.mock.method(Date, "now", () => now++);
  await assert.rejects(solveFaucetPuzzle(Buffer.alloc(32), {
    difficultyBits: 256, scrypt: { N: 16, r: 1, p: 1 },
  }, { concurrency: 1, maxAttempts: 4, expiresAt: 1001 }), /execution window expired/u);
});

test("an expired preparation cannot trigger submission or another puzzle", async (t) => {
  let now = 1000;
  t.mock.method(Date, "now", () => now);
  let stale = false;
  const { calls, waits, claim } = harness(t, (r) => json(r, 202), {
    prepare() {
      now += 100;
      return stale ? json({ code: "faucet_pow_anchor_stale", message: "stale" }, 400) : undefined;
    },
  });
  for (stale of [false, true]) {
    calls.length = 0;
    await assert.rejects(claim({ executionTtlMs: 100 }), /execution window expired/u);
    assert.deepEqual(calls.map(({ path }) => path), [
      faucet + "/policy", faucet + "/puzzle", faucet + "/prepare",
    ]);
  }
  assert.deepEqual(waits, []);
});

test("execution expiry after dispatch does not prevent reconciliation", async (t) => {
  let now = 1000;
  t.mock.method(Date, "now", () => now);
  const { claim, waits } = harness(t, (r) => {
    now += 100;
    return json(r, 202);
  });
  assert.deepEqual(await claim({ executionTtlMs: 100 }), { hash, blockHeight: 7 });
  assert.deepEqual(waits, [hash]);
});

test("faucet admission uses the same HTTP status for envelope and outcome checks", async (t) => {
  const { claim, waits } = harness(t, (r) =>
    Object.defineProperty(json({ ...r, outcome: "Applied" }, 202), "status", { value: 200 }));
  await assert.rejects(claim(), { hashHex: hash, requestId });
  assert.deepEqual(waits, []);
});

test("a failed status read keeps the admitted request and transaction available for recovery", async (t) => {
  const { client, claim, calls } = harness(t, (r) => json(r, 202));
  const cause = Object.freeze(new Error("poll failed"));
  client.waitForTransactionStatus = async () => { throw cause; };
  await assert.rejects(claim(), { hashHex: hash, requestId, cause, submissionState: "submitted" });
  assert.equal(calls.filter(({ path }) => path === faucet).length, 1);
});

test("faucet options cannot change while capturing the status callback", async (t) => {
  const { client, runtime } = harness(t, (r) => json(r, 202));
  const options = { requestId, concurrency: 1 };
  const read = client.waitForTransactionStatus;
  Object.defineProperty(client, "waitForTransactionStatus", {
    get() {
      options.requestId = "invalid";
      return read;
    },
  });
  const receipt = await _claimFaucetWithRuntime(runtime, client, { networkId, accountId: "payee" }, options);
  assert.deepEqual(receipt, { hash, blockHeight: 7 });
});

test("a faucet wait preserves typed, matching transaction diagnostics", async (t) => {
  const { client, claim } = harness(t, (r) => json(r, 202));
  for (const failure of [
    new TransactionTimeoutError("deadline", hash, 3, null),
    new TransactionStatusError(hash, "Rejected", { status: { kind: "Rejected" } }),
  ]) {
    client.waitForTransactionStatus = async () => { throw failure; };
    await assert.rejects(claim(), (error) => error === failure);
  }
});
