import { test } from "node:test";
import assert from "node:assert/strict";

import { ConnectRetryPolicy } from "../src/connectRetryPolicy.js";

const ZERO_SEED = new Uint8Array(32);
const SEQ_SEED = Uint8Array.from(Array.from({ length: 32 }, (_, i) => i));

test("connect retry cap saturates", () => {
  const policy = new ConnectRetryPolicy();
  assert.equal(policy.capMillis(0), 5_000);
  assert.equal(policy.capMillis(1), 10_000);
  assert.equal(policy.capMillis(2), 20_000);
  assert.equal(policy.capMillis(3), 40_000);
  assert.equal(policy.capMillis(4), 60_000);
  assert.equal(policy.capMillis(42), 60_000);
});

test("connect retry deterministic series for zero seed", () => {
  const policy = new ConnectRetryPolicy();
  const expected = [2_236, 4_203, 9_051, 15_827, 44_159, 3_907];
  const actual = expected.map((_, attempt) =>
    policy.delayMillis(attempt, ZERO_SEED),
  );
  assert.deepStrictEqual(actual, expected);
});

test("connect retry deterministic series for sequential seed", () => {
  const policy = new ConnectRetryPolicy();
  const expected = [4_133, 1_579, 16_071, 30_438, 7_169, 20_790];
  const actual = expected.map((_, attempt) =>
    policy.delayMillis(attempt, SEQ_SEED),
  );
  assert.deepStrictEqual(actual, expected);
});

test("connect retry delay bounded by cap", () => {
  const policy = new ConnectRetryPolicy();
  const seeds = [ZERO_SEED, SEQ_SEED];
  for (let attempt = 0; attempt < 12; attempt += 1) {
    const cap = policy.capMillis(attempt);
    for (const seed of seeds) {
      const value = policy.delayMillis(attempt, seed);
      assert.ok(value <= cap, `attempt ${attempt} exceeded cap`);
    }
  }
});

test("connect retry accepts array-like seeds", () => {
  const policy = new ConnectRetryPolicy();
  const buffer = ZERO_SEED.buffer.slice(0);
  const view = new DataView(buffer);
  const arraySeed = Array.from(ZERO_SEED);
  const values = [
    policy.delayMillis(0, buffer),
    policy.delayMillis(0, view),
    policy.delayMillis(0, arraySeed),
  ];
  for (const value of values) {
    assert.ok(value >= 0);
  }
});

test("Connect jitter includes the trailing partial chunk of a seed view", () => {
  const policy = new ConnectRetryPolicy();
  assert.equal(policy.delayMillis(1, SEQ_SEED.subarray(1, 12)), 6_683);
  assert.equal(policy.delayMillis(1, new DataView(SEQ_SEED.buffer, 1, 11)), 6_683);
});

test("connect retry rejects non-byte seeds", () => {
  const policy = new ConnectRetryPolicy();
  assert.throws(
    () => policy.delayMillis(0, [256]),
    (error) => error instanceof TypeError && /seed\[0\]/i.test(error.message),
  );
});

test("attempts outside the unsigned 32-bit range cannot mix one cap with another sample", () => {
  const policy = new ConnectRetryPolicy();
  for (const attempt of [-1, 0.5, "1", NaN, Infinity, 2 ** 32]) {
    assert.throws(() => policy.capMillis(attempt), /attempt/u);
    assert.throws(() => policy.delayMillis(attempt, ZERO_SEED), /attempt/u);
  }
  assert.equal(policy.capMillis(0xffff_ffff), 60_000);
});

test("unrepresentable millisecond values and coercible seed bytes fail before sampling", () => {
  for (const invalid of [1.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1, "5000"]) {
    assert.throws(() => new ConnectRetryPolicy(invalid, 1), /baseDelayMs/u);
    assert.throws(() => new ConnectRetryPolicy(1, invalid), /maxDelayMs/u);
  }
  const policy = new ConnectRetryPolicy();
  for (const seed of [[false], [""], [null], [1n], {length: 2 ** 32}, {length: 0.25}, {length: -1}]) {
    assert.throws(() => policy.delayMillis(0, seed), /seed/u);
  }
});
