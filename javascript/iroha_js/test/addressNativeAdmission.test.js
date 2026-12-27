"use strict";

import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { bls12_381 } from "@noble/curves/bls12-381.js";
import { AccountAddress, AccountAddressErrorCode, validatePublicKeyForCurve } from "../src/address.js";
import { AccountAddress as DistAccountAddress } from "../dist/address.js";
import { AccountAddress as PublicAccountAddress } from "@iroha/iroha-js/address";
import { getCurveEntryById } from "../src/curveRegistry.js";
import { makeNativeTest, nativeBinding } from "./helpers/native.js";

const VALID_KEY_HEX = "68f4b6017d0f876a55c80a82b8388a54aad264d367269e2de8be079c935b5f96";
const OTHER_KEY_HEX = "7ea0e3bd52e207c9d3b0eba65c0704e66fca2d8e165a175218b174fc4160e413";
import { BAD_KEYS } from "./fixtures/malformedAccountKeys.js";
const nativeTest = makeNativeTest(test, {
  require: ["accountAddressParseEncoded", "accountAddressRender", "accountPublicKeyAdmit"],
});

nativeTest("native receipt key admission agrees with the browser for both BLS groups", () => {
  for (const [curve, group] of [[3, bls12_381.G1], [5, bls12_381.G2]]) {
    assert.equal(nativeBinding.accountPublicKeyAdmit(curve, group.Point.BASE.toBytes(true)), undefined);
    assert.throws(() => nativeBinding.accountPublicKeyAdmit(curve, group.Point.ZERO.toBytes(true)),
      /ERR_INVALID_PUBLIC_KEY/u);
  }
});

// An account ID carries no key (specs/account_id_commitment.md section 2), so
// only the constructors that commit to a key can refuse one.
nativeTest("every account constructor rejects all twelve malformed key vectors", () => {
  for (const [name, curve, hex] of BAD_KEYS) {
    const publicKey = Buffer.from(hex, "hex");
    for (const Address of [AccountAddress, DistAccountAddress, PublicAccountAddress]) {
      for (const call of [
        () => Address.fromAccount({ publicKey, algorithm: getCurveEntryById(curve).algorithm }),
        () => Address.fromMultisigPolicy({ threshold: 1, members: [{ curve, weight: 1, publicKey }] }),
      ]) {
        assert.throws(call, { code: AccountAddressErrorCode.INVALID_PUBLIC_KEY }, name);
      }
    }
  }
});

nativeTest("key admission refuses all twelve malformed key vectors without building an account", () => {
  // Rust `CurveId::admit_public_key` on the key alone (spec section 6.7).
  nativeBinding.accountPublicKeyAdmit(1, Buffer.from(VALID_KEY_HEX, "hex"));
  for (const [name, curve, hex] of BAD_KEYS) {
    const publicKey = Buffer.from(hex, "hex");
    assert.throws(() => nativeBinding.accountPublicKeyAdmit(curve, publicKey), /ERR_INVALID_PUBLIC_KEY: /u, name);
    assert.throws(
      () => validatePublicKeyForCurve(curve, publicKey, "public key"),
      { code: AccountAddressErrorCode.INVALID_PUBLIC_KEY },
      name,
    );
  }
  // The host draft refuses these two with this code (series6-js-host.patch).
  for (const curve of [255, 256]) {
    assert.throws(() => nativeBinding.accountPublicKeyAdmit(curve, Buffer.from(VALID_KEY_HEX, "hex")), /ERR_UNKNOWN_CURVE: /u);
  }
});

nativeTest("canonical decoders report the fault Rust's decoder reports first", () => {
  // Section 2.3 order: empty input, extension flag, class, version,
  // normalization version, length, curve byte. Each input carries two faults.
  const id = [...AccountAddress.fromAccount({
    algorithm: "ed25519",
    publicKey: Buffer.from(VALID_KEY_HEX, "hex"),
  }).canonicalBytes()];
  const {
    INVALID_CURVE_BYTE, INVALID_HEADER_VERSION, INVALID_LENGTH, INVALID_NORM_VERSION,
    UNEXPECTED_EXTENSION_FLAG, UNKNOWN_ADDRESS_CLASS,
  } = AccountAddressErrorCode;
  const cases = [
    ["extension flag, then an unknown class", [0x1d, ...id.slice(1)], UNEXPECTED_EXTENSION_FLAG],
    ["unknown class, then a reserved version", [0x3c, ...id.slice(1)], UNKNOWN_ADDRESS_CLASS],
    ["reserved version, then normalization version 1", [0x22, ...id.slice(1)], INVALID_HEADER_VERSION],
    ["normalization version 1, then a short ID", [0x02, ...id.slice(1, -1)], INVALID_NORM_VERSION],
    ["short ID, then no curve", [0x04, 0x00, ...id.slice(2, -1)], INVALID_LENGTH],
    ["single key without a curve", [0x04, 0x00, ...id.slice(2)], INVALID_CURVE_BYTE],
    ["multisig with a curve", [0x0c, 0x01, ...id.slice(2)], INVALID_CURVE_BYTE],
  ];
  for (const [name, bytes, expected] of cases) {
    const canonical = Uint8Array.from(bytes);
    assert.throws(
      () => nativeBinding.accountAddressRender(canonical, 753),
      (error) => /^([A-Z_][A-Z0-9_]*): /u.exec(error.message)?.[1] === expected,
      `Rust: ${name}`,
    );
    for (const Address of [AccountAddress, DistAccountAddress]) {
      assert.throws(() => Address.fromCanonicalBytes(canonical), { code: expected }, name);
    }
  }
});

nativeTest("account IDs are isolated from caller and property mutation", () => {
  for (const Address of [AccountAddress, DistAccountAddress, PublicAccountAddress]) {
    let forgedReceiverReads = 0;
    const forgedReceiver = new Proxy(Object.create(Address.prototype), {
      get() { forgedReceiverReads += 1; throw new Error("receiver state must remain private"); },
    });
    for (const receiver of [undefined, null, {}, forgedReceiver]) {
      assert.throws(() => Address.prototype.canonicalBytes.call(receiver), TypeError);
    }
    assert.equal(forgedReceiverReads, 0);
    assert.throws(() => new Address({ version: 0, classId: 0, normVersion: 1, extFlag: false }, {}), TypeError);
    const publicKey = Buffer.from(VALID_KEY_HEX, "hex");
    const address = Address.fromAccount({ algorithm: "ed25519", publicKey });
    const original = address.canonicalHex();
    assert.ok(Object.isFrozen(address));
    assert.equal(address.canonicalBytes().length, 50);
    publicKey.fill(0);
    assert.equal(address.canonicalHex(), original);
    const bytes = address.canonicalBytes();
    bytes.fill(0);
    assert.equal(address.canonicalHex(), original);
    const text = address.toI105();
    assert.equal(Address.parseEncoded(text).address.canonicalHex(), original);
    for (const padded of [` ${text}`, `${text} `, `\t${text}\n`]) {
      assert.throws(() => Address.parseEncoded(padded));
      assert.throws(() => Address.fromI105(padded));
    }
  }
});

nativeTest("multisig IDs commit to the canonical member order and copy their inputs", () => {
  for (const Address of [AccountAddress, DistAccountAddress, PublicAccountAddress]) {
    const members = [
      { curve: 1, weight: 2, publicKey: Buffer.from(OTHER_KEY_HEX, "hex") },
      { curve: 1, weight: 1, publicKey: Buffer.from(VALID_KEY_HEX, "hex") },
    ];
    const policy = { version: 1, threshold: 2, members };
    const address = Address.fromMultisigPolicy(policy);
    const reordered = Address.fromMultisigPolicy({ ...policy, members: [...members].reverse() });
    assert.equal(reordered.canonicalHex(), address.canonicalHex());
    const canonical = address.canonicalHex();
    const literal = address.toI105();
    assert.deepEqual([...address.canonicalBytes().subarray(0, 2)], [0x0c, 0x00]);
    for (const member of members) member.publicKey.fill(0);
    members.length = 0;
    policy.threshold = 99;
    assert.equal(address.canonicalHex(), canonical);
    assert.equal(address.toI105(), literal);
    assert.equal(Address.fromI105(literal).canonicalHex(), canonical);
  }
});

nativeTest("ML-DSA account IDs are 50-byte commitments of the whole key", () => {
  const key = Buffer.from(readFileSync(
    new URL("../../../fixtures/account/ml_dsa_public_key.hex", import.meta.url), "utf8",
  ).trim(), "hex");
  for (const Address of [AccountAddress, DistAccountAddress, PublicAccountAddress]) {
    const address = Address.fromAccount({ algorithm: "ml-dsa", publicKey: key });
    const canonical = address.canonicalHex();
    assert.deepEqual([...address.canonicalBytes().subarray(0, 2)], [0x04, 0x02]);
    assert.equal(address.canonicalBytes().length, 50);
    const other = Buffer.from(key);
    other[other.length - 1] ^= 1;
    assert.notEqual(Address.fromAccount({ algorithm: "ml-dsa", publicKey: other }).canonicalHex(), canonical);
    key.fill(0x5a, 0, 1);
    assert.equal(address.canonicalHex(), canonical);
  }
});

nativeTest("the published payment QR API agrees with native I105 admission for ML-DSA", async () => {
  const { NetworkId, encodePaymentQrV1, decodePaymentQrV1 } = await import("@iroha/iroha-js");
  const vectors = JSON.parse(readFileSync(
    new URL("../../../fixtures/sdk/payment_qr_v1.json", import.meta.url), "utf8",
  ));
  const { accountId, chainDiscriminant } = vectors;
  const context = { networkId: NetworkId.parse(vectors.networkId), chainDiscriminant };
  for (const { name, fields, digits } of vectors.valid) {
    assert.equal(encodePaymentQrV1({ accountId, fields }, context), digits, name);
    assert.deepEqual(decodePaymentQrV1(digits, context), { accountId, fields }, name);
  }
  const { fields } = vectors.valid[0];
  assert.throws(() => encodePaymentQrV1({ accountId, fields }, { ...context, chainDiscriminant: 753 }));
});

test("account address declarations expose only the ID and its constructors", () => {
  const result = spawnSync(process.execPath, [
    fileURLToPath(new URL("../node_modules/typescript/bin/tsc", import.meta.url)),
    "--noEmit", "--strict", "--exactOptionalPropertyTypes", "--noUncheckedIndexedAccess",
    "--module", "NodeNext",
    "--moduleResolution", "NodeNext", "--target", "ES2022", "--types", "node",
    fileURLToPath(new URL("./fixtures/typescript/accountAddress.types.ts", import.meta.url)),
  ], { cwd: fileURLToPath(new URL("..", import.meta.url)), encoding: "utf8" });
  assert.equal(result.status, 0, `tsc failed:\n${result.stdout}\n${result.stderr}`);
});

test("account admission fails closed without a verified native binding", () => {
  const script = `
    import assert from 'node:assert/strict';
    for (const path of ['./src/address.js', './dist/address.js', '@iroha/iroha-js/address']) {
      const { AccountAddress } = await import(path);
      const publicKey = Buffer.from('${VALID_KEY_HEX}', 'hex');
      for (const call of [
        () => AccountAddress.fromAccount({algorithm: "ed25519", publicKey}),
        () => AccountAddress.fromMultisigPolicy({threshold: 1, members: [{curve: 1, weight: 1, publicKey}]}),
      ]) assert.throws(call, {code:'ERR_IROHA_NATIVE_BINDING',nativeStatus:'missing_file'});
    }
  `;
  const child = spawnSync(process.execPath, ["--input-type=module", "--eval", script], {
    cwd: fileURLToPath(new URL("..", import.meta.url)),
    env: { ...process.env, IROHA_JS_NATIVE_DIR: fileURLToPath(new URL("./missing-address-native", import.meta.url)) },
    encoding: "utf8",
  });
  assert.equal(child.status, 0, child.stderr || child.stdout);
});

test("browser account admission has no structural validation fallback", async () => {
  const bundled = await build({
    stdin: {
      contents: 'export { AccountAddress } from "@iroha/iroha-js/address";',
      resolveDir: fileURLToPath(new URL("..", import.meta.url)),
    },
    platform: "browser",
    format: "esm",
    bundle: true,
    write: false,
  });
  const { AccountAddress: BrowserAddress } = await import(
    `data:text/javascript;base64,${Buffer.from(bundled.outputFiles[0].contents).toString("base64")}`
  );
  const publicKey = Buffer.from(VALID_KEY_HEX, "hex");
  for (const call of [
    () => BrowserAddress.fromAccount({ algorithm: "ed25519", publicKey }),
    () => BrowserAddress.fromMultisigPolicy({ threshold: 1, members: [{ curve: 1, weight: 1, publicKey }] }),
  ]) assert.throws(call, { code: "ERR_IROHA_NATIVE_BINDING", nativeStatus: "browser_unavailable" });
});
