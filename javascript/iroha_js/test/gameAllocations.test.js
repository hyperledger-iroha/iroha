// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { encodeGameValueV1, decodeGameValueV1 } from "../src/game.js";

const fixture = JSON.parse(readFileSync(new URL("fixtures/game-v1-codec.json", import.meta.url), "utf8"));

test("game payout claims preserve exact amounts, outstanding balances and slot order", () => {
  const open = fixture.vectors.find(row => row.name === "OpenGameSessionV1").value;
  const event = {
    session_id: open.session_id, revision: 2, phase: 6, dispute_root: open.manifest.profile_id,
    item_stakes: [], resources: [], terminal_at_height: 20,
    payout_claims: [
      { slot: 0, amount: "0.0000000000000000000000000001", remaining: "0" },
      { slot: 1, amount: "1234567890123456789012345678.5", remaining: "0.5" },
    ],
  };
  const encode = payout_claims => encodeGameValueV1("GameSessionEventV1", { ...event, payout_claims });
  const bytes = encode(event.payout_claims);
  assert.deepEqual(decodeGameValueV1("GameSessionEventV1", bytes), event);
  const [first, second] = event.payout_claims;
  assert.notDeepEqual(encode([second, first]), bytes);
  assert.notDeepEqual(encode([first, { ...second, remaining: "0" }]), bytes);
  for (const invalid of [
    { ...first, amount: "01" }, { ...second, remaining: "1.0" },
    { ...first, trusted_kills: 1 }, { slot: 0, amount: "1" },
  ]) assert.throws(() => encode([invalid]));
  const full = Array.from({ length: 32 }, (_, slot) => ({ slot, amount: "1", remaining: "1" }));
  assert.deepEqual(decodeGameValueV1("GameSessionEventV1", encode(full)).payout_claims, full);
  assert.throws(() => encode([...full, { ...first, slot: 32 }]), /bounded/);
});

test("only native payout policies are accepted and outcomes cannot supply payout amounts", () => {
  const manifest = {
    ...fixture.vectors.find(row => row.name === "GameManifestV1").value,
    access: { kind: "public", public_key: null },
  };
  const outcome = fixture.vectors.find(row => row.name === "GameOutcomeV1").value;
  const encode = payout_policy => encodeGameValueV1("GameManifestV1", { ...manifest, payout_policy });
  for (const kind of ["no_payout", "equal_winners_or_refund"]) {
    const policy = { kind, value: null };
    assert.deepEqual(decodeGameValueV1("GameManifestV1", encode(policy)).payout_policy, policy);
    assert.throws(() => encode({ kind, value: [] }), /null/);
  }
  for (const kind of ["verified_allocations", "slashed_kills", "operator_decides", "EqualWinnersOrRefund"]) {
    assert.throws(() => encode({ kind, value: null }), /unknown payout/);
  }
  assert.throws(() => encodeGameValueV1("GameOutcomeV1", {
    ...outcome, allocations: [{ slot: 0, amount: "1" }],
  }), /unknown fields/);
});

test("Arena application payloads match exact compact Rust vectors", () => {
  const arena = JSON.parse(readFileSync(new URL("fixtures/arena-v1-codec.json", import.meta.url), "utf8"));
  assert.equal(arena.version, 1);
  assert.deepEqual(arena.vectors.map(row => row.name),
    ["ArenaTermsV1", "ArenaParticipantV1", "GamePayoutAllocationV1", "ArenaResultV1"]);
  for (const { name, value, encoded_hex: hex } of arena.vectors) {
    const wire = Buffer.from(hex, "hex");
    assert.deepEqual(Buffer.from(encodeGameValueV1(name, value)), wire);
    assert.deepEqual(decodeGameValueV1(name, wire), value);
    assert.throws(() => decodeGameValueV1(name, wire.subarray(1)));
    assert.throws(() => decodeGameValueV1(name, Buffer.concat([wire, Buffer.of(0)])));
    assert.throws(() => encodeGameValueV1(name, { ...value, verified: true }));
  }
});

test("Arena limits cover the whole payload and require ordered, positive awards", () => {
  const encode = allocations => encodeGameValueV1("ArenaResultV1", { allocations, result: [] });
  const first = { slot: 0, amount: "1" };
  const last = { slot: 31, amount: "0.0000000000000000000000000001" };
  assert.deepEqual(decodeGameValueV1("ArenaResultV1", encode([first, last])).allocations, [first, last]);
  for (const invalid of [
    [first, first], [last, first], [{ slot: 32, amount: "1" }],
    [{ ...first, amount: "0" }], [{ ...first, amount: 0n }], [{ ...first, amount: "-1" }],
    [{ ...first, amount: "0.0" }], [{ ...first, amount: 1 }],
  ]) assert.throws(() => encode(invalid));
  const full = Array.from({ length: 32 }, (_, slot) => ({ slot, amount: "1" }));
  assert.equal(decodeGameValueV1("ArenaResultV1", encode(full)).allocations.length, 32);
  assert.throws(() => encode([...full, first]), /bounded/);
  for (const [name, value, key, limit] of [
    ["ArenaTermsV1", { minimum_deposit: "0" }, "parameters", 65_536],
    ["ArenaParticipantV1", { deposit: "0" }, "data", 4096],
    ["ArenaResultV1", { allocations: [] }, "result", 65_536],
  ]) {
    const original = { ...value, [key]: [] };
    assert.deepEqual(decodeGameValueV1(name, encodeGameValueV1(name, original)), original);
    assert.throws(() => encodeGameValueV1(name, { ...value, [key]: Array(limit).fill(7) }), /payload limit/);
    assert.throws(() => decodeGameValueV1(name, Buffer.alloc(limit + 1)), /payload limit/);
  }
});
