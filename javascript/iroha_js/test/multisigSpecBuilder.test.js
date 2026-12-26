"use strict";

import test from "node:test";
import assert from "node:assert/strict";

import { MultisigSpecBuilder, parseMultisigMemberPublicKey } from "../src/multisig.js";

// RFC 8032 test keys 1 and 2, as `PublicKey` multihash text.
const ALICE = "ed0120D75A980182B10AB7D54BFED3C964073A0EE172F3DAA62325AF021A68F707511A";
const BOB = "ed01203D4017C3E843895A92B70AA74D1B7EBC9C982CCF2EC4968CC0CD55F12AF4660C";
// A secp256k1 key (multicodec 0xe7): "secp256k1" sorts after "ed25519".
const CAROL = `e7012102${"11".repeat(32)}`;

test("builder writes the data model's MultisigSpec with members in canonical order", () => {
  const builder = new MultisigSpecBuilder()
    .setThreshold(3)
    .setTransactionTtlMs(60_000)
    .addMember(CAROL, 1)
    .addMember(ALICE, 2)
    .addMember(BOB.toLowerCase(), 1);

  const spec = builder.build();
  assert.equal(spec.policy.threshold, 3);
  assert.equal(spec.transactionTtlMs, 60_000);
  // Algorithm name first ("ed25519" < "secp256k1"), then key bytes (0x3d < 0xd7).
  assert.deepEqual(spec.toPayload(), {
    policy: {
      version: 1,
      threshold: 3,
      members: [
        { public_key: BOB, weight: 1 },
        { public_key: ALICE, weight: 2 },
        { public_key: `e7012102${"11".repeat(32)}`, weight: 1 },
      ],
    },
    transaction_ttl_ms: 60_000,
  });
  assert.match(builder.toJSON(true), /"transaction_ttl_ms": 60000/);
  assert.equal(Object.isFrozen(spec.policy.members[0]), true);
});

test("builder refuses a threshold above the members' total weight and empty policies", () => {
  assert.throws(
    () => new MultisigSpecBuilder().setThreshold(3).setTransactionTtlMs(1).addMember(ALICE, 2).build(),
    /threshold 3 exceeds total member weight 2/,
  );
  assert.throws(
    () => new MultisigSpecBuilder().setThreshold(1).setTransactionTtlMs(1).build(),
    /at least one member/,
  );
  assert.throws(() => new MultisigSpecBuilder().setThreshold(0), /greater than zero/);
  assert.throws(() => new MultisigSpecBuilder().setThreshold(0x1_0000), /supported maximum/);
  assert.throws(() => new MultisigSpecBuilder().addMember(ALICE, 0), /greater than zero/);
  assert.throws(() => new MultisigSpecBuilder().addMember(ALICE, 0x1_0000), /supported maximum/);
});

test("a repeated member key replaces its weight; removeMember drops it", () => {
  const builder = new MultisigSpecBuilder()
    .setThreshold(1)
    .setTransactionTtlMs(1)
    .addMember(ALICE, 1)
    .addMember(ALICE.toLowerCase(), 5)
    .addMember(BOB, 1);
  assert.equal(builder.hasMember(ALICE), true);
  builder.removeMember(BOB);
  assert.deepEqual(builder.build().toPayload().policy.members, [{ public_key: ALICE, weight: 5 }]);
});

test("member keys must be well-formed multihash text of a known algorithm", () => {
  assert.deepEqual(
    { ...parseMultisigMemberPublicKey(ALICE.toLowerCase()), payload: undefined },
    { publicKey: ALICE, algorithm: "ed25519", curve: 1, payload: undefined },
  );
  for (const bad of [
    "",
    "ed0120",
    `ed0121${"00".repeat(32)}`,
    `ff0120${"00".repeat(32)}`,
    `ed810020${"00".repeat(32)}`,
    "ed0120zz",
    42,
  ]) {
    assert.throws(() => new MultisigSpecBuilder().addMember(bad, 1), TypeError, String(bad));
  }
});

test("proposal ttl preview clamps overrides above the policy cap", () => {
  const spec = new MultisigSpecBuilder()
    .setThreshold(1)
    .setTransactionTtlMs(60_000)
    .addMember(ALICE, 1)
    .build();

  const preview = spec.previewProposalExpiry({ requestedTtlMs: 120_000, nowMs: 0 });
  assert.equal(preview.wasCapped, true);
  assert.equal(preview.policyCapMs, 60_000);
  assert.equal(preview.effectiveTtlMs, 60_000);
  assert.equal(preview.expiresAtMs, 60_000);
});

test("enforceProposalTtl rejects overrides above the policy cap", () => {
  const spec = new MultisigSpecBuilder()
    .setThreshold(1)
    .setTransactionTtlMs(10_000)
    .addMember(ALICE, 1)
    .build();

  assert.throws(
    () => spec.enforceProposalTtl({ requestedTtlMs: 10_001 }),
    /exceeds the policy cap/,
  );
});

test("enforceProposalTtl returns preview for shorter overrides", () => {
  const spec = new MultisigSpecBuilder()
    .setThreshold(1)
    .setTransactionTtlMs(10_000)
    .addMember(ALICE, 1)
    .build();

  const preview = spec.enforceProposalTtl({ requestedTtlMs: 2_000, nowMs: 100 });
  assert.equal(preview.wasCapped, false);
  assert.equal(preview.effectiveTtlMs, 2_000);
  assert.equal(preview.expiresAtMs, 2_100);
});

test("builder rejects oversized integer inputs", () => {
  const builder = new MultisigSpecBuilder()
    .setThreshold(1)
    .setTransactionTtlMs(10_000);
  const tooLarge = BigInt(Number.MAX_SAFE_INTEGER) + 1n;
  assert.throws(
    () => builder.addMember(ALICE, tooLarge),
    /safe integer/i,
  );
});
