import assert from "node:assert/strict";
import test from "node:test";

import { extractConfidentialGasConfig, extractToriiFeatureConfig } from "../src/config.js";

test("feature settings default missing numbers to zero and report the original field name", () => {
  const { connect, isoBridge } = extractToriiFeatureConfig({
    config: {
      connect: { ws_max_sessions: "20", ping_interval_ms: "", p2p_ttl_hops: 3 },
      torii: { iso_bridge: { dedupe_ttl_secs: null } },
    },
  });
  assert.equal(connect.wsMaxSessions, 20);
  assert.equal(connect.pingIntervalMs, 0);
  assert.equal(connect.pingMissTolerance, 0);
  assert.equal(connect.p2pTtlHops, 3);
  assert.equal(isoBridge.dedupeTtlSecs, 0);
  assert.throws(
    () => extractToriiFeatureConfig({ connect: { ping_min_interval_ms: "invalid" } }),
    { name: "TypeError", message: "connect.ping_min_interval_ms must be a finite number" },
  );
});

test("gas schedules require every field and validate later fields even if earlier ones are missing", () => {
  const gas = {
    proof_base: "0",
    per_public_input: 2,
    per_proof_byte: 3,
    per_nullifier: 4,
    per_commitment: 5,
  };
  const schedule = extractConfidentialGasConfig({ confidential_gas: gas });
  assert.equal(schedule.proofBase, 0);
  assert.deepEqual(extractConfidentialGasConfig({ config: { confidential: { gas } } }), schedule);
  assert.equal(extractConfidentialGasConfig({ confidential: { gas: {} }, confidential_gas: gas }), null);
  assert.throws(
    () => extractConfidentialGasConfig({ confidential_gas: { per_commitment: Infinity } }),
    { name: "TypeError", message: "confidential.gas.per_commitment must be a finite number" },
  );
});
