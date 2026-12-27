// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { test } from "node:test";
import { ToriiClient } from "../src/toriiClient.js";

const BASE_URL = "https://torii.example";

test("Connect policy updates round-trip every control and preserve extensions", async () => {
  const controls = {
    relayEnabled: false,
    wsMaxSessions: 0,
    wsPerIpMaxSessions: 2,
    wsRatePerIpPerMin: 3,
    sessionTtlMs: 4000,
    frameMaxBytes: 5000,
    sessionBufferMaxBytes: 6000,
    pingIntervalMs: 700,
    pingMissTolerance: 8,
    pingMinIntervalMs: 90,
  };
  const extra = { extension: { count: 11 } };
  const raw = {
    ...extra,
    relay_enabled: false,
    ws_max_sessions: 0,
    ws_per_ip_max_sessions: 2,
    ws_rate_per_ip_per_min: 3,
    session_ttl_ms: 4000,
    frame_max_bytes: 5000,
    session_buffer_max_bytes: 6000,
    ping_interval_ms: 700,
    ping_miss_tolerance: 8,
    ping_min_interval_ms: 90,
  };
  const client = new ToriiClient(BASE_URL, {
    fetchImpl: async (url, init) => {
      assert.equal(url, `${BASE_URL}/v1/connect/app/policy`);
      assert.equal(init.method, "POST");
      assert.equal(init.body, JSON.stringify(raw));
      return Response.json({ policy: raw });
    },
  });
  const result = await client.updateConnectAppPolicy({ ...controls, ...extra });
  assert.deepEqual(result, { ...controls, extra, raw });
});

test("Connect policy prefers non-null wire values and omits absent controls", async () => {
  const client = new ToriiClient(BASE_URL, {
    fetchImpl: async (_url, init) => {
      assert.deepEqual(JSON.parse(init.body), { relay_enabled: false, frame_max_bytes: 25 });
      return Response.json({ ping_interval_ms: null, pingIntervalMs: "15", relay_enabled: "0" });
    },
  });
  const result = await client.updateConnectAppPolicy({
    relay_enabled: false, relayEnabled: true, frame_max_bytes: null, frameMaxBytes: 25,
    pingIntervalMs: null,
  });
  assert.equal(result.relayEnabled, false);
  assert.equal(result.pingIntervalMs, 15);
  assert.equal(result.wsMaxSessions, null);
  assert.deepEqual(result.extra, {});
});

test("Connect policy errors name the first invalid wire field in policy order", async () => {
  const client = new ToriiClient(BASE_URL, {
    fetchImpl: async () => Response.json({ pingIntervalMs: 0.5, frameMaxBytes: "invalid" }),
  });
  await assert.rejects(client.getConnectAppPolicy(), {
    name: "RangeError",
    message: "connect app policy response.frame_max_bytes must be a safe integer",
  });
});
