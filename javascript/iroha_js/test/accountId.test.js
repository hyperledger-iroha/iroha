// The account-ID owner module: class, curve, key and policy reads and the
// curve-to-wire-tag table (specs/account_id_commitment.md section 6.7). The
// corpus is the one python/iroha_torii_client/tests/account_id_owner_test.py
// pins: all 13 curves, both single-key controller tags and multisig.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  ACCOUNT_CURVE_WIRE_TAGS,
  AccountIdClass,
  AccountIdLayoutError,
  accountCurveForWireTag,
  accountCurveWireTag,
  accountIdBindsSingleKey,
  accountIdClass,
  encodeAccountController,
  isSingleKeyAccountId,
  readAccountController,
  readAccountControllerPrefix,
  singleKeyAccountCurve,
} from "../src/accountId.js";
import { CurveId, getCurveEntryByAlgorithm } from "../src/curveRegistry.js";

const repo = new URL("../../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, repo), "utf8");

const CURVE_KEY_LENGTHS = new Map([
  [0x01, 32], [0x04, 33], [0x03, 48], [0x05, 96], [0x0a, 64], [0x0b, 64], [0x0c, 64],
  [0x0d, 128], [0x0e, 128], [0x0f, 65], [0x02, 1952], [0x10, 2592], [0x11, 1312],
]);

const key = (curve, length, seed = 0) =>
  Uint8Array.from({ length }, (_, index) => (index * 7 + curve * 13 + seed) % 237);
const u16 = (value) => [value >> 8, value & 0xff];

function single(curve, length) {
  const head = length <= 0xff ? [0x02, 0x00, curve, length] : [0x02, 0x02, curve, ...u16(length)];
  return Uint8Array.from([...head, ...key(curve, length)]);
}

function multisig(version, threshold, members) {
  const out = [0x0a, 0x01, version, ...u16(threshold), ...u16(members.length)];
  for (const [curve, weight, length, seed] of members) {
    out.push(curve, ...u16(weight), ...u16(length), ...key(curve, length, seed));
  }
  return Uint8Array.from(out);
}

const CORPUS = new Map([
  ...[...CURVE_KEY_LENGTHS].map(([curve, length]) => [
    `single-${curve.toString(16).padStart(2, "0")}`,
    single(curve, length),
  ]),
  ["single-0f-long", single(0x0f, 300)],
  ["multisig-one", multisig(1, 1, [[0x01, 1, 32, 1]])],
  ["multisig-mixed", multisig(1, 3, [[0x01, 1, 32, 2], [0x02, 2, 1952, 3], [0x0f, 3, 65, 4]])],
]);

function rustCurveWireTags() {
  const algorithms = /pub enum Algorithm \{([\s\S]*?)\n\}/.exec(read("crates/iroha_crypto/src/algorithm.rs"));
  assert.ok(algorithms, "algorithm.rs no longer defines `pub enum Algorithm`");
  const tags = new Map([...algorithms[1].matchAll(/^\s*(\w+) = (\d+),/gm)].map(([, n, t]) => [n, Number(t)]));
  const curveSource = read("crates/iroha_data_model/src/account/curve.rs");
  const ids = new Map(
    [...curveSource.matchAll(/pub const (\w+): Self = Self\((\d+)\);/g)].map(([, n, v]) => [n, Number(v)]),
  );
  const body = /pub const fn from_algorithm\(algorithm: Algorithm\) -> Self \{([\s\S]*?)\n {4}\}/.exec(curveSource);
  assert.ok(body, "curve.rs no longer defines `CurveId::from_algorithm`");
  const expected = new Map();
  for (const [, variant, constant] of body[1].matchAll(/Algorithm::(\w+) => Self::(\w+),/g)) {
    expected.set(ids.get(constant), tags.get(variant));
  }
  assert.equal(expected.size, tags.size);
  return expected;
}

const sorted = (map) => new Map([...map].sort(([a], [b]) => a - b));

test("owner curve table maps every Rust account curve to its wire tag", () => {
  const expected = rustCurveWireTags();
  assert.equal(expected.size, Object.keys(CurveId).length);
  assert.deepEqual(sorted(ACCOUNT_CURVE_WIRE_TAGS), sorted(expected));
  for (const [curve, tag] of expected) {
    assert.equal(accountCurveWireTag(curve), tag);
    assert.equal(accountCurveForWireTag(tag), curve);
  }
  assert.equal(accountCurveWireTag(6), undefined);
  assert.equal(accountCurveForWireTag(13), undefined);
});

test("value codec curve tables are the owner's table", () => {
  const source = read("javascript/iroha_js/src/noritoValueCodecs.js");
  const start = source.indexOf("function algorithmTagForCurveId(");
  const body = source.slice(start, source.indexOf("\n}\n", start));
  assert.match(body, /accountCurveWireTag\(/);
  const reverse = source.indexOf("function curveIdForAlgorithmTag(");
  assert.match(source.slice(reverse, source.indexOf("\n}\n", reverse)), /accountCurveForWireTag\(/);
  assert.ok(getCurveEntryByAlgorithm("aigis-sig2-sm3"));
});

test("class accessor reads the header, not the key width", () => {
  for (const [name, bytes] of CORPUS) {
    const expected = name.startsWith("multisig") ? AccountIdClass.MULTISIG : AccountIdClass.SINGLE_KEY;
    assert.equal(accountIdClass(bytes), expected, name);
    assert.equal(isSingleKeyAccountId(bytes), expected === AccountIdClass.SINGLE_KEY, name);
  }
  // ML-DSA (the default), ML-DSA-87, AIGIS and long SM2 keys use controller tag 2.
  for (const name of ["single-02", "single-10", "single-11", "single-0f-long"]) {
    assert.equal(CORPUS.get(name)[1], 2);
    assert.equal(isSingleKeyAccountId(CORPUS.get(name)), true);
  }
  for (const header of [[], [0x00], [0x04], [0x0c], [0x03]]) {
    assert.throws(() => accountIdClass(Uint8Array.from([...header, ...new Array(40).fill(0)])), AccountIdLayoutError);
  }
});

test("controller reader returns the key or the policy", () => {
  assert.deepEqual(readAccountController(CORPUS.get("single-01")), {
    kind: "single",
    curve: 0x01,
    publicKey: key(0x01, 32),
  });
  assert.deepEqual(readAccountController(CORPUS.get("single-11")).publicKey, key(0x11, 1312));
  assert.deepEqual(readAccountController(CORPUS.get("multisig-mixed")), {
    kind: "multisig",
    version: 1,
    threshold: 3,
    members: [
      { curve: 0x01, weight: 1, publicKey: key(0x01, 32, 2) },
      { curve: 0x02, weight: 2, publicKey: key(0x02, 1952, 3) },
      { curve: 0x0f, weight: 3, publicKey: key(0x0f, 65, 4) },
    ],
  });
});

test("controller reader refuses malformed widths", () => {
  const cases = [
    [[0x02, 0x02, 0x01, 0x00, 0x20, ...new Array(32).fill(0)], /invalid single-key controller: short public keys must use the compact controller tag/],
    [[0x02, 0x02, 0x02, 0x07, 0xa0, ...new Array(1951).fill(0)], /invalid single-key controller/],
    [[0x02, 0x00, 0x01, 0x20, ...new Array(31).fill(0)], /invalid single-key controller/],
    [[0x02, 0x02, 0x02, 0x07], /invalid account address payload/],
    [[0x02, 0x03, 0x01, 0x00], /invalid account address payload/],
    [[0x02, 0x00], /invalid account address payload/],
    [[...CORPUS.get("multisig-one")].slice(0, -1), /invalid multisig account width/],
    [[...CORPUS.get("multisig-one"), 0], /invalid multisig account width/],
  ];
  for (const [bytes, message] of cases) {
    assert.throws(() => readAccountController(Uint8Array.from(bytes)), message);
  }
});

test("controller reader names each layout fault", () => {
  const cases = [
    [[0x02], "truncated"],
    [[0x02, 0x00], "truncated"],
    [[0x02, 0x03], "unknown-tag"],
    [[0x02, 0x00, 0x01, 0x20, ...new Array(31).fill(0)], "truncated"],
    [[0x02, 0x00, 0x01, 0x20, ...new Array(33).fill(0)], "trailing"],
    [[0x02, 0x02, 0x01, 0x00, 0x20, ...new Array(32).fill(0)], "short-extended"],
    [[...CORPUS.get("multisig-one")].slice(0, -1), "truncated"],
    [[...CORPUS.get("multisig-one"), 0], "trailing"],
  ];
  for (const [bytes, reason] of cases) {
    assert.throws(
      () => readAccountController(Uint8Array.from(bytes)),
      (error) => error instanceof AccountIdLayoutError && error.reason === reason,
      `${bytes.slice(0, 6)} -> ${reason}`,
    );
  }
});

test("controller walk checks each curve where Rust does and leaves trailing bytes to the caller", () => {
  class CurveFault extends Error {}
  const checkCurve = (curve) => {
    if (curve === 0x63) throw new CurveFault(String(curve));
  };
  const valid = [...CORPUS.get("single-01")];
  const cases = [
    // A curve fault comes before any missing byte after the curve.
    [[0x02, 0x00, 0x63], CurveFault],
    [[0x02, 0x00, 0x63, 0x20, 1, 2, 3], CurveFault],
    [[0x02, 0x02, 0x63, 0x00, 0x20, ...new Array(32).fill(0)], CurveFault],
    // Member 0's curve fault comes before member 1's missing bytes.
    [[0x0a, 0x01, 0x01, 0, 1, 0, 2, 0x63, 0, 1, 0, 1, 7, 0x01, 0x00], CurveFault],
    // Member 0's missing bytes come before member 1's curve.
    [[0x0a, 0x01, 0x01, 0, 1, 0, 2, 0x01, 0, 1, 0, 9, 7], AccountIdLayoutError],
  ];
  for (const [bytes, fault] of cases) {
    assert.throws(() => readAccountControllerPrefix(Uint8Array.from(bytes), { checkCurve }), fault, `${bytes}`);
  }
  // Without a curve check the same bytes are layout faults.
  assert.throws(() => readAccountController(Uint8Array.from([0x02, 0x00, 0x63])), AccountIdLayoutError);
  const trailing = readAccountControllerPrefix(Uint8Array.from([...valid, 0, 0]), { checkCurve });
  assert.equal(trailing.end, valid.length);
  assert.deepEqual(trailing.controller, readAccountController(Uint8Array.from(valid)));
  const multisig = [...CORPUS.get("multisig-mixed")];
  assert.equal(readAccountControllerPrefix(Uint8Array.from([...multisig, 9])).end, multisig.length);
});

test("controller writer is the reader's inverse on every corpus ID", () => {
  for (const [name, bytes] of CORPUS) {
    const controller = readAccountController(bytes);
    assert.deepEqual(
      Uint8Array.from([bytes[0], ...encodeAccountController(controller)]),
      bytes,
      name,
    );
  }
  assert.throws(
    () => encodeAccountController({ kind: "single", curve: 1, publicKey: new Uint8Array(0x10000) }),
    (error) => error instanceof AccountIdLayoutError && error.reason === "key-too-long",
  );
});

test("single-key curve accessor reads the curve and refuses other accounts", () => {
  for (const [name, bytes] of CORPUS) {
    if (name.startsWith("multisig")) {
      assert.throws(() => singleKeyAccountCurve(bytes), AccountIdLayoutError, name);
    } else {
      assert.equal(singleKeyAccountCurve(bytes), readAccountController(bytes).curve, name);
    }
  }
  assert.throws(() => singleKeyAccountCurve(Uint8Array.of(0x04, 0x01)), AccountIdLayoutError);
});

test("key binding is AccountId::new(key) == account for exactly the account's key", () => {
  for (const [curve, length] of CURVE_KEY_LENGTHS) {
    const account = single(curve, length);
    const own = key(curve, length);
    assert.equal(accountIdBindsSingleKey(account, curve, own), true, `curve ${curve}`);
    const other = Uint8Array.from(own);
    other[other.length - 1] ^= 1;
    assert.equal(accountIdBindsSingleKey(account, curve, other), false, `other key ${curve}`);
    assert.equal(accountIdBindsSingleKey(account, curve, own.subarray(1)), false, `short key ${curve}`);
    assert.equal(accountIdBindsSingleKey(account, curve === 0x01 ? 0x04 : 0x01, own), false, `curve ${curve}`);
  }
  const member = key(0x01, 32, 1);
  assert.equal(accountIdBindsSingleKey(CORPUS.get("multisig-one"), 0x01, member), false);
  // Malformed or foreign bytes never bind; only layout faults are absorbed.
  for (const bytes of [[], [0x02, 0x00], [0x02, 0x00, 0x01, 0x20, 1], [0x04, 0x01, ...new Array(48).fill(0)]]) {
    assert.equal(accountIdBindsSingleKey(Uint8Array.from(bytes), 0x01, member), false, `${bytes.slice(0, 4)}`);
  }
});
