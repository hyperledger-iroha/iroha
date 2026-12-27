import assert from "node:assert/strict";
import test from "node:test";

import {
  DEFAULT_RETRY_PROFILE_PIPELINE,
  DEFAULT_RETRY_PROFILE_STREAMING,
  DEFAULT_TORII_CLIENT_CONFIG,
  resolveToriiClientConfig,
} from "../src/config.js";

test("default retry profile exports stay aligned with policy", () => {
  assert.equal(
    DEFAULT_RETRY_PROFILE_PIPELINE.maxRetries,
    5,
    "pipeline profile maxRetries should match policy",
  );
  assert.deepEqual(
    DEFAULT_RETRY_PROFILE_PIPELINE.retryStatuses,
    [408, 425, 429, 500, 502, 503, 504],
    "pipeline retryable statuses should match policy",
  );
  assert.deepEqual(
    DEFAULT_RETRY_PROFILE_PIPELINE.retryMethods,
    ["GET", "POST", "HEAD"],
    "pipeline retryable methods should match policy",
  );

  assert.equal(
    DEFAULT_RETRY_PROFILE_STREAMING.maxRetries,
    6,
    "streaming profile maxRetries should match policy",
  );
  assert.deepEqual(
    DEFAULT_RETRY_PROFILE_STREAMING.retryStatuses,
    [408, 425, 429, 500, 502, 503, 504],
    "streaming retryable statuses should match policy",
  );
  assert.deepEqual(
    DEFAULT_RETRY_PROFILE_STREAMING.retryMethods,
    ["GET"],
    "streaming retryable methods should match policy",
  );
});

test("resolveToriiClientConfig populates retry profile map from defaults", () => {
  const resolved = resolveToriiClientConfig();
  assert.equal(resolved.maxRetries, DEFAULT_TORII_CLIENT_CONFIG.maxRetries);

  const pipeline = resolved.retryProfiles.pipeline;
  assert.equal(pipeline.maxRetries, DEFAULT_RETRY_PROFILE_PIPELINE.maxRetries);
  assert.deepEqual(
    Array.from(pipeline.retryStatuses).sort(),
    [...DEFAULT_RETRY_PROFILE_PIPELINE.retryStatuses].sort(),
  );
  assert.deepEqual(
    Array.from(pipeline.retryMethods).sort(),
    [...DEFAULT_RETRY_PROFILE_PIPELINE.retryMethods].sort(),
  );

  const streaming = resolved.retryProfiles.streaming;
  assert.equal(streaming.maxRetries, DEFAULT_RETRY_PROFILE_STREAMING.maxRetries);
  assert.deepEqual(
    Array.from(streaming.retryMethods).sort(),
    [...DEFAULT_RETRY_PROFILE_STREAMING.retryMethods].sort(),
  );
});

test("resolveToriiClientConfig applies retry profile overrides", () => {
  const resolved = resolveToriiClientConfig({
    config: {
      retryProfiles: {
        pipeline: {
          maxRetries: 9,
          backoffInitialMs: 150,
          retryMethods: ["get", "post"],
          retryStatuses: [502, 503],
        },
      },
    },
  });

  const pipeline = resolved.retryProfiles.pipeline;
  assert.equal(pipeline.maxRetries, 9);
  assert.equal(pipeline.backoffInitialMs, 150);
  assert.deepEqual(Array.from(pipeline.retryMethods).sort(), ["GET", "POST"]);
  assert.deepEqual(Array.from(pipeline.retryStatuses).sort(), [502, 503]);
});

test("resolveToriiClientConfig rejects fractional retry integers", () => {
  assert.throws(
    () =>
      resolveToriiClientConfig({
        config: { toriiClient: { maxRetries: 1.5 } },
      }),
    /maxRetries/,
  );
});

test("explicit settings mask environment values, including zero and empty lists", () => {
  const resolved = resolveToriiClientConfig({
    env: {
      IROHA_TORII_TIMEOUT_MS: "250",
      IROHA_TORII_MAX_RETRIES: "invalid",
      IROHA_TORII_BACKOFF_INITIAL_MS: "0",
      IROHA_TORII_BACKOFF_MULTIPLIER: "1.25",
      IROHA_TORII_MAX_BACKOFF_MS: "900",
      IROHA_TORII_RETRY_STATUSES: "401",
      IROHA_TORII_RETRY_METHODS: " get, GET, post ",
    },
    config: { toriiClient: { maxRetries: 2, retryStatuses: [] } },
    overrides: { maxRetries: 0 },
  });
  assert.equal(resolved.timeoutMs, 250);
  assert.equal(resolved.maxRetries, 0);
  assert.equal(resolved.backoffInitialMs, 0);
  assert.equal(resolved.backoffMultiplier, 1.25);
  assert.equal(resolved.maxBackoffMs, 900);
  assert.deepEqual([...resolved.retryStatuses], []);
  assert.deepEqual([...resolved.retryMethods], ["GET", "POST"]);
});

test("custom profiles inherit independent sets and built-ins keep their own defaults", () => {
  const { retryProfiles: profiles } = resolveToriiClientConfig({
    config: { retryProfiles: {
      default: { backoffMultiplier: 3, retryStatuses: new Set(["429", 503]) },
      batch: { maxRetries: 8, retryMethods: ["post"] },
    } },
    overrides: { retryProfiles: {
      batch: { backoffMultiplier: 0.5, retryMethods: "put" },
      pipeline: { backoffMultiplier: 0.5 },
    } },
  });
  assert.equal(profiles.batch.maxRetries, 8);
  assert.equal(profiles.batch.backoffMultiplier, 3);
  assert.deepEqual([...profiles.batch.retryMethods], ["PUT"]);
  assert.equal(profiles.pipeline.backoffMultiplier, DEFAULT_RETRY_PROFILE_PIPELINE.backoffMultiplier);
  profiles.batch.retryStatuses.clear();
  assert.deepEqual([...profiles.default.retryStatuses], [429, 503]);
});

test("retry validation identifies the setting that supplied an invalid value", () => {
  assert.throws(
    () => resolveToriiClientConfig({ env: { IROHA_TORII_BACKOFF_MULTIPLIER: "0" } }),
    { name: "RangeError", message: "IROHA_TORII_BACKOFF_MULTIPLIER must be at least 1" },
  );
  assert.throws(
    () => resolveToriiClientConfig({ overrides: { retryProfiles: { batch: { retryStatuses: [-1] } } } }),
    { name: "TypeError", message: "retryProfiles.retryStatuses must be non-negative" },
  );
});
