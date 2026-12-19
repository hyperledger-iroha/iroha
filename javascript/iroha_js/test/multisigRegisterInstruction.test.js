"use strict";

import test from "node:test";
import assert from "node:assert/strict";
import { ed25519 } from "@noble/curves/ed25519.js";

import {
  buildRegisterMultisigInstruction,
  ValidationError,
  ValidationErrorCode,
} from "../src/index.js";
import { MultisigSpecBuilder } from "../src/multisig.js";
import { AccountAddress } from "../src/address.js";

const DOMAIN = "wonderland";
const deterministicPublicKey = (seedByte) =>
  Buffer.from(ed25519.getPublicKey(Buffer.alloc(32, seedByte)));
const ALICE_KEY = deterministicPublicKey(0x11);
const BOB_KEY = deterministicPublicKey(0x22);
const CONTROLLER_KEY = deterministicPublicKey(0x44);
const ALICE_ID = AccountAddress.fromAccount({ algorithm: "ed25519", publicKey: ALICE_KEY }).toI105();
const CONTROLLER_ID = AccountAddress.fromAccount({ algorithm: "ed25519", publicKey: CONTROLLER_KEY,
}).toI105();

const multihash = (key) => `ed0120${Buffer.from(key).toString("hex").toUpperCase()}`;

test("multisig register builder sends the policy spec of the data model", () => {
  const spec = new MultisigSpecBuilder()
    .setThreshold(2)
    .setTransactionTtlMs(60_000)
    .addMember(multihash(ALICE_KEY), 1)
    .addMember(multihash(BOB_KEY), 1)
    .build();

  // The account is the policy's commitment: the fixed 50-byte multisig ID.
  const multisigId = spec.accountAddress().toI105();
  assert.equal(spec.accountAddress().canonicalBytes().length, 50);
  const payload = buildRegisterMultisigInstruction({
    accountId: multisigId,
    spec,
  });

  assert.deepEqual(payload, {
    Custom: {
      payload: {
        Register: {
          account: multisigId,
          spec: spec.toPayload(),
          uaid: null,
        },
      },
    },
  });
  assert.deepEqual(Object.keys(spec.toPayload()), ["policy", "transaction_ttl_ms"]);
  assert.deepEqual(Object.keys(spec.toPayload().policy), ["version", "threshold", "members"]);
});

test("multisig register builder refuses an account the policy does not commit to", () => {
  const spec = new MultisigSpecBuilder()
    .setThreshold(1)
    .setTransactionTtlMs(10_000)
    .addMember(multihash(ALICE_KEY), 1)
    .build();
  const other = new MultisigSpecBuilder()
    .setThreshold(1)
    .setTransactionTtlMs(10_000)
    .addMember(multihash(BOB_KEY), 1)
    .build();
  for (const accountId of [CONTROLLER_ID, ALICE_ID, other.accountAddress().toI105()]) {
    assert.throws(
      () => buildRegisterMultisigInstruction({ accountId, spec }),
      (error) =>
        error instanceof ValidationError &&
        error.code === ValidationErrorCode.INVALID_ACCOUNT_ID &&
        /not the account the spec's policy commits to/.test(error.message),
    );
  }
  // The TTL cap is not part of the policy, so it does not change the account.
  const longer = new MultisigSpecBuilder()
    .setThreshold(1)
    .setTransactionTtlMs(20_000)
    .addMember(multihash(ALICE_KEY), 1)
    .build();
  assert.equal(longer.accountAddress().toI105(), spec.accountAddress().toI105());
});

test("multisig register builder refuses the retired signatories and quorum spec", () => {
  assert.throws(
    () =>
      buildRegisterMultisigInstruction({
        accountId: CONTROLLER_ID,
        spec: { signatories: { [ALICE_ID]: 1 }, quorum: 1, transaction_ttl_ms: 60_000 },
      }),
    (error) =>
      error instanceof ValidationError &&
      error.code === ValidationErrorCode.INVALID_OBJECT &&
      /retired signatories and quorum/.test(error.message),
  );
});

test("multisig register builder rejects domain-qualified account literals", () => {
  const spec = new MultisigSpecBuilder()
    .setThreshold(1)
    .setTransactionTtlMs(10_000)
    .addMember(multihash(ALICE_KEY), 1)
    .build();

  assert.throws(
    () =>
      buildRegisterMultisigInstruction({
        accountId: `${CONTROLLER_ID}@banka.dataspace`,
        spec,
      }),
    (error) =>
      error instanceof ValidationError &&
      error.code === ValidationErrorCode.INVALID_ACCOUNT_ID &&
      /must not include '@domain'/i.test(error.message),
  );
});
