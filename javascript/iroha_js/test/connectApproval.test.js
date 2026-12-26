// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import test from "node:test";
import { connectSignatureSuite, verifyConnectSignature } from "../src/connectApproval.js";
import { generateKeyPair, sign } from "../src/crypto.js";
import { CRYPTO_ALGORITHMS } from "../src/cryptoAlgorithms.js";

test("browser approval verification matches native signatures for every registered account algorithm", () => {
  const message = new TextEncoder().encode("Connect v1 wallet approval test");
  const changed = Uint8Array.from(message);
  changed[0] ^= 1;
  const algorithms = Object.values(CRYPTO_ALGORITHMS);
  const tested = [];
  for (let tag = 0; tag < algorithms.length; tag++) {
    const { algorithm, signatureLength } = connectSignatureSuite(tag);
    const keys = generateKeyPair({ algorithm, seed: new Uint8Array(32).fill(tag + 1) });
    const signature = sign(message, keys.privateKey, { algorithm });
    assert.equal(signature.length, signatureLength, algorithm);
    assert.ok(verifyConnectSignature(tag, signature, message, keys.publicKey), algorithm);
    assert.equal(verifyConnectSignature(tag, signature, changed, keys.publicKey), false, algorithm);
    tested.push(algorithm);
  }
  assert.deepEqual(tested.sort(), algorithms.sort());
  assert.throws(() => connectSignatureSuite(algorithms.length), /unknown/);
});

test("Aigis Connect verification matches the PQMagic empty-context fixture", async () => {
  const { readFileSync } = await import("node:fs");
  const fixture = readFileSync(new URL("../../../crates/iroha_aigis/tests/fixtures/empty-context.bin", import.meta.url));
  const key = fixture.subarray(0, 1312);
  const signature = fixture.subarray(1312);
  const message = new TextEncoder().encode("Iroha Aigis-Sig2 SM3");
  assert.equal(verifyConnectSignature(12, signature, message, key), true);
  assert.equal(verifyConnectSignature(12, signature, message.subarray(1), key), false);
  for (const index of [0, 2304, 2400, 2405, 2444]) {
    const altered = Uint8Array.from(signature);
    altered[index] ^= 128;
    assert.equal(verifyConnectSignature(12, altered, message, key), false);
  }
  const malformedKey = Uint8Array.from(key);
  malformedKey[32] = 237;
  assert.equal(verifyConnectSignature(12, signature, message, malformedKey), false);
});
