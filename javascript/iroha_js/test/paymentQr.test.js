import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { AccountIdBytes } from "../src/accountIdCommitment.js";
import { decodePaymentQrV1, encodePaymentQrV1, NetworkId } from "../src/index.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { createPaymentQrV1Codec } from "../src/paymentQr.js";

const fixture = (name) => JSON.parse(readFileSync(new URL(`../../../fixtures/sdk/${name}.json`, import.meta.url)));
const vectors = fixture("payment_qr_v1");
const { accountId, chainDiscriminant } = vectors;
const networkId = NetworkId.parse(vectors.networkId);
const context = { networkId, chainDiscriminant };
const sample = vectors.valid.find(({ name }) => name === "ml-dsa-65");

// Bind the native I105 boundary to one known account. Compute its commitment
// independently from the ML-DSA-65 public key in the shared transfer vector.
const approval = fixture("nexus_connect_transfer_ml_dsa_v1").connect.approval_frame;
const id = AccountIdBytes.singleKey(approval.signature_algorithm, Buffer.from(approval.signing_public_key_hex, "hex"));
const codec = createPaymentQrV1Codec(createNativeRuntime({
  accountAddressParseEncoded(input) {
    if (input !== approval.account_id) throw new TypeError("unexpected account");
    return { canonicalBytes: id.bytes, networkPrefix: chainDiscriminant };
  },
  accountAddressRender(bytes, prefix) {
    assert.deepEqual(bytes, id.bytes);
    assert.equal(prefix, chainDiscriminant);
    return { canonicalHex: id.canonicalHex, i105: approval.account_id };
  },
}));

test("payment QR reproduces shared digits and preserves every UTF-8 field", () => {
  assert.equal(accountId, approval.account_id);
  assert.equal(id.bytes.length, 50);
  for (const { name, fields, digits } of vectors.valid) {
    const reversed = Object.fromEntries(Object.entries(fields).reverse());
    assert.equal(codec.encodePaymentQrV1({ accountId, fields: reversed }, context), digits, name);
    const decoded = codec.decodePaymentQrV1(digits, context);
    assert.deepEqual(decoded, { accountId, fields }, name);
    assert.equal(codec.encodePaymentQrV1(decoded, context), digits, name);
  }
});

test("payment QR rejects every malformed vector before calling the native address renderer", () => {
  let calls = 0;
  const decoder = createPaymentQrV1Codec(createNativeRuntime({
    accountAddressRender() { calls++; throw new Error("unexpected render"); },
  }));
  for (const { name, digits } of vectors.invalid) {
    assert.throws(() => decoder.decodePaymentQrV1(digits, context), name);
    assert.equal(calls, 0, name);
  }
});

test("payment QR requires an exact trusted network, discriminant and account", () => {
  const request = { accountId, fields: sample.fields };
  for (const invalid of [
    {}, { networkId }, { networkId, chainDiscriminant: "369" },
    { networkId: vectors.networkId, chainDiscriminant },
    { networkId, chainDiscriminant: 65536 },
  ]) {
    assert.throws(() => encodePaymentQrV1(request, invalid), TypeError);
    assert.throws(() => decodePaymentQrV1(sample.digits, invalid), TypeError);
  }
  const other = NetworkId.fromBytes(new Uint8Array(32).fill(1));
  assert.throws(() => decodePaymentQrV1(sample.digits, { networkId: other, chainDiscriminant }), /different network/);
  assert.throws(() => encodePaymentQrV1({ ...request, amount: "3" }, context), /exactly accountId and fields/);
  assert.throws(() => codec.encodePaymentQrV1(request, { networkId, chainDiscriminant: 753 }));
  assert.throws(() => codec.encodePaymentQrV1({ ...request, accountId: ` ${accountId}` }, context));
});

test("payment QR accepts the exact maximum positive quantity and refuses the next integer", () => {
  const { assetDefinitionId } = sample.fields;
  const upper = 1n << 511n;
  const fields = { assetDefinitionId, amount: String(upper - 1n) };
  const digits = codec.encodePaymentQrV1({ accountId, fields }, context);
  assert.deepEqual(codec.decodePaymentQrV1(digits, context).fields, fields);
  assert.throws(() => codec.encodePaymentQrV1({
    accountId, fields: { assetDefinitionId, amount: String(upper) },
  }, context), { code: "mantissa_overflow" });
});

test("payment QR rejects invalid encoder inputs and overlong escaped JSON", () => {
  const { assetDefinitionId } = sample.fields;
  const limit = vectors.valid.find(({ name }) => name === "limit-frame").fields;
  for (const fields of [
    null, {}, [], { assetId: assetDefinitionId }, { description: undefined },
    { amount: "12.5" }, { amount: 12.5, assetDefinitionId },
    { amount: "12.50", assetDefinitionId }, { amount: "0", assetDefinitionId },
    { assetDefinitionId: ` ${assetDefinitionId}` }, { assetDefinitionId: `${assetDefinitionId}#${accountId}` },
    { description: "" }, { description: "\ud800" }, { description: "🍣".repeat(33) },
    { description: "a\u2066b" }, { description: "\u0085" }, { description: "\u061c" },
    { ...limit, description: limit.description.replace("a", '"') },
  ]) {
    assert.throws(() => codec.encodePaymentQrV1({ accountId, fields }, context));
  }
});

test("payment QR types require request details and a trusted network", () => {
  const result = spawnSync(process.execPath, [
    "./node_modules/typescript/bin/tsc", "--noEmit", "--strict", "--exactOptionalPropertyTypes",
    "--module", "NodeNext", "--moduleResolution", "NodeNext", "--target", "ES2022",
    "--types", "node", "./test/fixtures/typescript/paymentQr.types.ts",
  ], { cwd: fileURLToPath(new URL("..", import.meta.url)), encoding: "utf8" });
  assert.equal(result.status, 0, [result.stdout, result.stderr].join("\n"));
});
