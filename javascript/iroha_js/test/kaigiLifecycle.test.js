import assert from "node:assert/strict";
import test from "node:test";
import { NetworkId } from "../src/networkId.js";
import { LocalSigningContext, ToriiClient } from "../src/toriiClient.js";

const network = NetworkId.parse(
  "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0",
);
const callId = "kaigi.universal:meeting";
const shared = {
  call_id: callId,
  privacy_mode: "private",
  roster_root_hex: "11".repeat(32),
  segments_recorded: 0,
  expires_at_ms: 86_400_001,
};
const call = {
  ...shared,
  domain: "kaigi.universal",
  call_name: "meeting",
  gas_rate_per_minute: 0,
  metadata: {},
  room_policy: "authenticated",
  commitment_count: 1,
  nullifier_count: 2,
  usage_commitment_count: 0,
  created_at_ms: 1,
  total_duration_ms: 0,
  total_billed_gas: 0,
};
const standing = {
  ...shared,
  is_host: false,
  admission_granted: false,
  sequence: 1,
  original_account_id: "member@kaigi.universal",
};

function client(summary, participation) {
  return new ToriiClient("https://localhost:8080", {
    localSigningContext: new LocalSigningContext(network, 753),
    canonicalRequestAuth: {
      accountId: "member@kaigi.universal",
      privateKey: Buffer.alloc(32, 5),
    },
    fetchImpl: async (url, init) => {
      const signed = url.endsWith("/participation");
      if (signed) {
        assert.ok(init.headers["X-Iroha-Signature"]);
      }
      return new Response(JSON.stringify(signed ? participation : summary), {
        headers: { "content-type": "application/json" },
      });
    },
  });
}

test("Kaigi call and signed standing use the committed status and cutoff", async () => {
  for (const status of ["active", "expired", "ended"]) {
    const active = status === "active";
    const torii = client(
      { ...call, status, ...(status === "ended" ? { ended_at_ms: 80 } : {}) },
      {
        ...standing,
        status,
        active,
        ...(active ? { active_commitment_hex: "12".repeat(32) } : {}),
      },
    );
    const summary = await torii.getKaigiCall(callId);
    const member = await torii.getKaigiCallParticipation(callId);
    assert.equal(summary.status, status);
    assert.equal(member.status, status);
    assert.equal(summary.expires_at_ms, shared.expires_at_ms);
    assert.equal(member.expires_at_ms, shared.expires_at_ms);
    assert.equal(member.active, active);
    assert.equal(member.active_commitment_hex !== undefined, active);
  }
});

test("Kaigi rejects closed calls retaining active rights or ambiguous timestamps", async () => {
  for (const status of ["expired", "ended"]) {
    for (const inconsistent of [{ active: true }, { active_commitment_hex: "12".repeat(32) }]) {
      const torii = client(null, { ...standing, status, active: false, ...inconsistent });
      await assert.rejects(torii.getKaigiCallParticipation(callId), /after expiry or end/u);
    }
  }
  for (const invalid of [{ expires_at_ms: 0 }, { expires_at_ms: undefined }, { ended_at_ms: 5 }]) {
    const torii = client({ ...call, status: "expired", ...invalid }, null);
    await assert.rejects(torii.getKaigiCall(callId), /expires_at_ms|ended_at_ms|canonical/u);
  }
});

test("Kaigi admission belongs only to the signed caller before joining", async () => {
  const pending = { ...standing, status: "active", active: false, admission_granted: true };
  const own = await client(null, pending).getKaigiCallParticipation(callId);
  assert.equal(own.admission_granted, true);
  assert.equal(own.host_account_id, undefined);
  for (const invalid of [
    { status: "expired" },
    { status: "ended" },
    { active: true },
    { is_host: true },
    { admission_granted: "true" },
    { admission_granted: undefined },
  ]) {
    await assert.rejects(
      client(null, { ...pending, ...invalid }).getKaigiCallParticipation(callId),
      /admission_granted|fields are not canonical/u,
    );
  }
  await assert.rejects(
    client({ ...call, status: "active", admission_granted: true }, null).getKaigiCall(callId),
    /fields are not canonical/u,
  );
});
