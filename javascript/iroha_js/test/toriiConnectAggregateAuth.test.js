import assert from "node:assert/strict";
import { test } from "node:test";

import { NetworkId, ToriiClient } from "../src/index.js";
import { makeTestOperatorSigningContext } from "./toriiClientTestHelpers.js";


const NETWORK_ID = NetworkId.parse(
  "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0",
);

test("Connect aggregate status requires operator context before dispatch", async () => {
  let dispatched = false;
  const client = new ToriiClient("https://torii.example", {
    fetchImpl: async () => {
      dispatched = true;
      throw new Error("unexpected dispatch");
    },
  });

  await assert.rejects(
    () => client.getConnectStatus(),
    /requires an immutable OperatorSigningContext/,
  );
  assert.equal(dispatched, false);
});

test("Connect aggregate validates required policy limits before optional counters", async () => {
  const payload = { policy: { ws_max_sessions: 0 }, p2p_ttl_drops_total: -1 };
  const client = new ToriiClient("https://torii.example", {
    operatorSigningContext: makeTestOperatorSigningContext(NETWORK_ID),
    fetchImpl: async () => Response.json(payload),
  });
  await assert.rejects(() => client.getConnectStatus(), {
    name: "ValidationError",
    message: "connect status response.policy.ws_per_ip_max_sessions must be a non-negative integer",
  });
  delete payload.policy;
  await assert.rejects(() => client.getConnectStatus(), {
    name: "RangeError",
    message: "connect status response.p2p_ttl_drops_total must be non-negative",
  });
});

test("Connect aggregate status signs the exact one-shot target", async () => {
  const calls = [];
  const client = new ToriiClient("https://torii.example", {
    operatorSigningContext: makeTestOperatorSigningContext(NETWORK_ID),
    retry: { maxRetries: 9, retryOnMethods: ["GET"], retryOnStatus: [503] },
    fetchImpl: async (url, init) => {
      calls.push({ url: String(url), init });
      return new Response(JSON.stringify({ enabled: true }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    },
  });

  assert.deepEqual(await client.getConnectStatus(), {
    enabled: true,
    sessionsTotal: 0,
    sessionsActive: 0,
    perIpSessions: [],
    bufferedSessions: 0,
    totalBufferBytes: 0,
    dedupeSize: 0,
    framesInTotal: 0,
    framesOutTotal: 0,
    ciphertextTotal: 0,
    dedupeDropsTotal: 0,
    bufferDropsTotal: 0,
    plaintextControlDropsTotal: 0,
    monotonicDropsTotal: 0,
    sequenceViolationClosesTotal: 0,
    roleDirectionMismatchTotal: 0,
    pingMissTotal: 0,
    p2pRebroadcastsTotal: 0,
    p2pRebroadcastSkippedTotal: 0,
    p2pAuthFailuresTotal: 0,
    p2pTtlDropsTotal: 0,
    p2pUnknownSessionDropsTotal: 0,
    p2pSessionClaimsInTotal: 0,
    p2pSessionClaimsInstalledTotal: 0,
    p2pSessionClaimConflictsTotal: 0,
    p2pRoleConsumedTotal: 0,
    p2pSessionTerminatedTotal: 0,
    policy: null,
  });
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, "https://torii.example/v1/connect/status/aggregate");
  assert.equal(calls[0].init.method, "GET");
  assert.equal(calls[0].init.redirect, "error");
  const headers = new Headers(calls[0].init.headers);
  assert.equal(headers.has("x-iroha-operator-public-key"), true);
  assert.equal(headers.has("x-iroha-operator-timestamp-ms"), true);
  assert.equal(headers.has("x-iroha-operator-nonce"), true);
  assert.equal(headers.has("x-iroha-operator-signature"), true);
});
