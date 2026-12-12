"use strict";

import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { AccountAddress, AccountAddressErrorCode, validatePublicKeyForCurve } from "../src/address.js";
import { AccountAddress as DistAccountAddress } from "../dist/address.js";
import { AccountAddress as PublicAccountAddress } from "@iroha/iroha-js/address";
import { getCurveEntryById } from "../src/curveRegistry.js";
import { makeNativeTest, nativeBinding } from "./helpers/native.js";

const VALID_KEY_HEX = "68f4b6017d0f876a55c80a82b8388a54aad264d367269e2de8be079c935b5f96";
const HEADER = { version: 0, classId: 0, normVersion: 1, extFlag: false };
import { BAD_KEYS } from "./fixtures/malformedAccountKeys.js";
const nativeTest = makeNativeTest(test, {
  require: ["accountAddressParseEncoded", "accountAddressRender", "accountPublicKeyAdmit"],
});

function canonicalKey(curve, key) {
  const length = key.length;
  return Buffer.concat([
    Buffer.from(length > 255 ? [2, 2, curve, length >> 8, length & 255] : [2, 0, curve, length]),
    key,
  ]);
}

nativeTest("every account constructor and decoder rejects all twelve malformed key vectors", () => {
  for (const [name, curve, hex] of BAD_KEYS) {
    const publicKey = Buffer.from(hex, "hex");
    const canonical = canonicalKey(curve, publicKey);
    assert.throws(() => nativeBinding.accountAddressRender(canonical, 753), undefined, name);
    for (const Address of [AccountAddress, DistAccountAddress, PublicAccountAddress]) {
      for (const call of [
        () => Address.fromAccount({ publicKey, algorithm: getCurveEntryById(curve).algorithm }),
        () => Address.fromCanonicalBytes(canonical),
        () => new Address(HEADER, { tag: 0, curve, publicKey }),
        () => new Address({ ...HEADER, classId: 1 }, {
          tag: 1, version: 1, threshold: 1, members: [{ curve, weight: 1, publicKey }],
        }),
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
  // Each input carries two faults. Rust's AccountAddress::from_canonical_bytes
  // (decode::controller) checks a curve as it reads it, walks every multisig
  // member before it checks any key, checks each member's key and then its
  // weight, then the policy, and reports trailing bytes last.
  const key = [...Buffer.from(VALID_KEY_HEX, "hex")];
  const short = new Array(31).fill(7);
  const { INVALID_LENGTH, INVALID_MULTISIG_POLICY, INVALID_PUBLIC_KEY, UNKNOWN_CURVE } = AccountAddressErrorCode;
  const cases = [
    ["unknown curve, then no key length", [0x02, 0x00, 0x63], UNKNOWN_CURVE],
    ["unknown curve, then a short key", [0x02, 0x00, 0x63, 0x20, 1, 2, 3], UNKNOWN_CURVE],
    ["unknown curve, then trailing bytes", [0x02, 0x00, 0x63, 0x20, ...key, 0], UNKNOWN_CURVE],
    ["unknown curve, then a short extended length", [0x02, 0x02, 0x63, 0x00, 0x20, ...key], UNKNOWN_CURVE],
    ["malformed key, then trailing bytes", [0x02, 0x00, 0x01, 0x1f, ...short, 0], INVALID_PUBLIC_KEY],
    ["malformed key of member 0, member 1 truncated",
      [0x0a, 0x01, 0x01, 0, 1, 0, 2, 0x01, 0, 1, 0, 0x1f, ...short, 0x01, 0x00], INVALID_LENGTH],
    ["unknown curve of member 0, member 1 truncated",
      [0x0a, 0x01, 0x01, 0, 1, 0, 2, 0x63, 0, 1, 0, 0x20, ...key, 0x01, 0x00], UNKNOWN_CURVE],
    ["malformed member key, then trailing bytes",
      [0x0a, 0x01, 0x01, 0, 1, 0, 1, 0x01, 0, 1, 0, 0x1f, ...short, 0], INVALID_PUBLIC_KEY],
    ["unknown member curve, then trailing bytes",
      [0x0a, 0x01, 0x01, 0, 1, 0, 1, 0x63, 0, 1, 0, 0x20, ...key, 0], UNKNOWN_CURVE],
    ["zero threshold, then trailing bytes",
      [0x0a, 0x01, 0x01, 0, 0, 0, 1, 0x01, 0, 1, 0, 0x20, ...key, 0], INVALID_MULTISIG_POLICY],
    ["zero weight of member 0, malformed key of member 1",
      [0x0a, 0x01, 0x01, 0, 1, 0, 2, 0x01, 0, 0, 0, 0x20, ...key, 0x01, 0, 1, 0, 0x1f, ...short], INVALID_MULTISIG_POLICY],
    ["malformed key of member 0 with zero weight",
      [0x0a, 0x01, 0x01, 0, 1, 0, 1, 0x01, 0, 0, 0, 0x1f, ...short], INVALID_PUBLIC_KEY],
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

nativeTest("canonical decoders report the header fault Rust's decoder reports first", () => {
  // Rust's AddressHeader::decode checks the extension flag, then the class, then
  // the version, then the normalization version.
  const controller = [0x00, 0x01, 0x20, ...Buffer.from(VALID_KEY_HEX, "hex")];
  const { INVALID_HEADER_VERSION, UNEXPECTED_EXTENSION_FLAG, UNKNOWN_ADDRESS_CLASS } = AccountAddressErrorCode;
  const cases = [
    ["unknown class, then a version and normalization fault", 0x38, UNKNOWN_ADDRESS_CLASS],
    ["unknown class, then a version fault", 0x3a, UNKNOWN_ADDRESS_CLASS],
    ["extension flag, then a class and normalization fault", 0x19, UNEXPECTED_EXTENSION_FLAG],
    ["extension flag, then class, version and normalization faults", 0xb9, UNEXPECTED_EXTENSION_FLAG],
    ["version, then a normalization fault", 0x20, INVALID_HEADER_VERSION],
  ];
  for (const [name, header, expected] of cases) {
    const canonical = Uint8Array.from([header, ...controller]);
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

nativeTest("admitted account controller is isolated from caller and property mutation", () => {
  for (const Address of [AccountAddress, DistAccountAddress, PublicAccountAddress]) {
    let forgedReceiverReads = 0;
    const forgedReceiver = new Proxy(Object.create(Address.prototype), {
      get() { forgedReceiverReads += 1; throw new Error("receiver state must remain private"); },
    });
    for (const receiver of [undefined, null, {}, forgedReceiver]) {
      assert.throws(() => Address.prototype.controllerInfo.call(receiver), TypeError);
    }
    assert.equal(forgedReceiverReads, 0);
    const publicKey = Buffer.from(VALID_KEY_HEX, "hex");
    const header = { ...HEADER };
    const controller = { tag: 0, curve: 1, publicKey };
    const address = new Address(header, controller);
    const original = address.canonicalHex();
    const snapshot = address.controllerInfo();
    assert.deepEqual(snapshot, {
      tag: 0, curve: 1, publicKey: Uint8Array.from(publicKey),
    });
    assert.ok(Object.isFrozen(snapshot));
    assert.throws(() => { snapshot.curve = 99; }, TypeError);
    assert.throws(() => { snapshot.publicKey = new Uint8Array(32); }, TypeError);
    snapshot.publicKey.fill(0);
    publicKey.fill(0);
    header.classId = 1;
    controller.curve = 99;
    address._header = header;
    address._controller = controller;
    assert.equal(address.canonicalHex(), original);
    const freshSnapshot = address.controllerInfo();
    assert.notStrictEqual(freshSnapshot, snapshot);
    assert.notStrictEqual(freshSnapshot.publicKey, snapshot.publicKey);
    assert.equal(freshSnapshot.tag, 0);
    assert.equal(freshSnapshot.curve, 1);
    assert.equal(Buffer.from(freshSnapshot.publicKey).toString("hex"), VALID_KEY_HEX);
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

nativeTest("controller snapshots preserve normalized multisig policy and nested key isolation", () => {
  const otherKeyHex = "7ea0e3bd52e207c9d3b0eba65c0704e66fca2d8e165a175218b174fc4160e413";
  for (const Address of [AccountAddress, DistAccountAddress, PublicAccountAddress]) {
    const members = [
      { curve: 1, weight: 2, publicKey: Buffer.from(otherKeyHex, "hex") },
      { curve: 1, weight: 1, publicKey: Buffer.from(VALID_KEY_HEX, "hex") },
    ];
    const policy = { tag: 1, version: 1, threshold: 2, members };
    const address = new Address({ ...HEADER, classId: 1 }, policy);
    const canonical = address.canonicalHex();
    const literal = address.toI105();
    const snapshot = address.controllerInfo();
    assert.equal(snapshot.tag, 1);
    assert.equal(snapshot.version, 1);
    assert.equal(snapshot.threshold, 2);
    assert.deepEqual(snapshot.members.map(({ curve, weight, publicKey }) => ({
      curve, weight, publicKey: Buffer.from(publicKey).toString("hex"),
    })), [
      { curve: 1, weight: 1, publicKey: VALID_KEY_HEX },
      { curve: 1, weight: 2, publicKey: otherKeyHex },
    ]);
    assert.ok(Object.isFrozen(snapshot));
    assert.ok(Object.isFrozen(snapshot.members));
    for (const member of snapshot.members) {
      assert.ok(Object.isFrozen(member));
      assert.deepEqual(Object.keys(member).sort(), ["curve", "publicKey", "weight"]);
      assert.throws(() => { member.weight = 99; }, TypeError);
      assert.throws(() => { member.publicKey = new Uint8Array(32); }, TypeError);
      member.publicKey.fill(0);
    }
    assert.throws(() => { snapshot.threshold = 99; }, TypeError);
    assert.throws(() => snapshot.members.push({}), TypeError);
    for (const member of members) member.publicKey.fill(0);
    members.length = 0;
    policy.threshold = 99;
    address._controller = { tag: 0, curve: 99, publicKey: new Uint8Array(32) };
    assert.equal(address.canonicalHex(), canonical);
    assert.equal(address.toI105(), literal);
    const fresh = address.controllerInfo();
    assert.notStrictEqual(fresh, snapshot);
    assert.notStrictEqual(fresh.members, snapshot.members);
    assert.equal(fresh.threshold, 2);
    for (let index = 0; index < fresh.members.length; index += 1) {
      assert.notStrictEqual(fresh.members[index], snapshot.members[index]);
      assert.notStrictEqual(fresh.members[index].publicKey, snapshot.members[index].publicKey);
    }
    assert.deepEqual(fresh.members.map(({ publicKey }) => Buffer.from(publicKey).toString("hex")),
      [VALID_KEY_HEX, otherKeyHex]);
    assert.deepEqual(Address.fromI105(literal).controllerInfo(), fresh);
  }
});

nativeTest("controller snapshots normalize extended single-key wire controllers", () => {
  const key = Buffer.from(readFileSync(
    new URL("../../../fixtures/account/ml_dsa_public_key.hex", import.meta.url), "utf8",
  ).trim(), "hex");
  for (const Address of [AccountAddress, DistAccountAddress, PublicAccountAddress]) {
    const address = Address.fromAccount({ algorithm: "ml-dsa", publicKey: key });
    const canonical = address.canonicalHex();
    assert.equal(address.canonicalBytes()[1], 2);
    const snapshot = address.controllerInfo();
    assert.equal(snapshot.tag, 0);
    assert.equal(getCurveEntryById(snapshot.curve).algorithm, "ml-dsa");
    assert.deepEqual(Buffer.from(snapshot.publicKey), key);
    snapshot.publicKey.fill(0);
    assert.deepEqual(Buffer.from(address.controllerInfo().publicKey), key);
    assert.equal(address.canonicalHex(), canonical);
  }
});

test("account controller snapshot declarations narrow tags and protect policy metadata", () => {
  const result = spawnSync(process.execPath, [
    fileURLToPath(new URL("../node_modules/typescript/bin/tsc", import.meta.url)),
    "--noEmit", "--strict", "--exactOptionalPropertyTypes", "--noUncheckedIndexedAccess",
    "--module", "NodeNext",
    "--moduleResolution", "NodeNext", "--target", "ES2022", "--types", "node",
    fileURLToPath(new URL("./fixtures/typescript/accountControllerInfo.types.ts", import.meta.url)),
  ], { cwd: fileURLToPath(new URL("..", import.meta.url)), encoding: "utf8" });
  assert.equal(result.status, 0, `tsc failed:\n${result.stdout}\n${result.stderr}`);
});

test("account admission fails closed without a verified native binding", () => {
  const script = `
    import assert from 'node:assert/strict';
    for (const path of ['./src/address.js', './dist/address.js', '@iroha/iroha-js/address']) {
      const { AccountAddress } = await import(path);
      const publicKey = Buffer.from('${VALID_KEY_HEX}', 'hex');
      const canonical = Buffer.concat([Buffer.from([2,0,1,32]),publicKey]);
      for (const call of [
        () => AccountAddress.fromAccount({algorithm: "ed25519", publicKey}),
        () => AccountAddress.fromCanonicalBytes(canonical),
        () => new AccountAddress(${JSON.stringify(HEADER)}, {tag:0,curve:1,publicKey}),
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
    () => BrowserAddress.fromCanonicalBytes(canonicalKey(1, publicKey)),
    () => new BrowserAddress(HEADER, { tag: 0, curve: 1, publicKey }),
  ]) assert.throws(call, { code: "ERR_IROHA_NATIVE_BINDING", nativeStatus: "browser_unavailable" });
});

nativeTest("controller snapshots cannot mutate canonical single-key or multisig ownership", () => {
  const single = AccountAddress.fromAccount({ algorithm: "ed25519", publicKey: Buffer.from(VALID_KEY_HEX, "hex") });
  const member = single.controllerInfo();
  const multi = new AccountAddress(
    { version: 0, classId: 1, normVersion: 1, extFlag: false },
    { tag: 1, version: 1, threshold: 1, members: [{ curve: member.curve, publicKey: member.publicKey, weight: 1 }] },
  );
  for (const address of [single, multi]) {
    const original = address.canonicalHex();
    const snapshot = address.controllerInfo();
    if (snapshot.tag === 1) {
      snapshot.members[0].publicKey.fill(0);
      assert.throws(() => { snapshot.members[0].weight = 0; }, TypeError);
      assert.throws(() => { snapshot.threshold = 0; }, TypeError);
      assert.throws(() => { snapshot.members.length = 0; }, TypeError);
    } else {
      snapshot.publicKey.fill(0);
      assert.throws(() => { snapshot.curve = 0; }, TypeError);
    }
    assert.throws(() => { snapshot.tag = 99; }, TypeError);
    assert.equal(address.canonicalHex(), original);
    assert.notEqual(address.controllerInfo().tag, 99);
  }
});
