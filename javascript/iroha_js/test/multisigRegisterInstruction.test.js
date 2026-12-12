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

  const payload = buildRegisterMultisigInstruction({
    accountId: CONTROLLER_ID,
    spec,
  });

  assert.deepEqual(payload, {
    Custom: {
      payload: {
        Register: {
          account: CONTROLLER_ID,
          spec: spec.toPayload(),
          uaid: null,
        },
      },
    },
  });
  assert.deepEqual(Object.keys(spec.toPayload()), ["policy", "transaction_ttl_ms"]);
  assert.deepEqual(Object.keys(spec.toPayload().policy), ["version", "threshold", "members"]);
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
