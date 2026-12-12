// The account-ID owner module: class and curve reads, key binding by
// recomputation, the Norito `AccountId` frame and the curve-to-wire-tag table
// (specs/account_id_commitment.md sections 2.3 and 6.7). The corpus is the one
// python/iroha_torii_client/tests/account_id_owner_test.py pins: all 13
// curves, a long SM2 key, multisig and protocol IDs.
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
  accountIdBytes,
  accountIdClass,
  decodeAccountIdNorito,
  encodeAccountIdNorito,
  isSingleKeyAccountId,
  singleKeyAccountCurve,
} from "../src/accountId.js";
import {
  AccountIdBytes,
  algorithmOfAccountCurveId,
  canonicalMultisigMembers,
} from "../src/accountIdCommitment.js";
import { CurveId, getCurveEntryByAlgorithm } from "../src/curveRegistry.js";

const repo = new URL("../../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, repo), "utf8");

const CURVE_KEY_LENGTHS = new Map([
  [0x01, 32], [0x04, 33], [0x03, 48], [0x05, 96], [0x0a, 64], [0x0b, 64], [0x0c, 64],
  [0x0d, 128], [0x0e, 128], [0x0f, 65], [0x02, 1952], [0x10, 2592], [0x11, 1312],
]);

// Section 10 vector V1 (Ed25519, RFC 8032 test 1 key) and its default-layout
// Norito payload: the u64 count 50, then the ID.
const hex = (text) => Uint8Array.from(Buffer.from(text, "hex"));
const V1_KEY = hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
const V1_ID = hex(
  "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10",
);
const V1_NORITO = Uint8Array.from([...hex("3200000000000000"), ...V1_ID]);

const key = (curve, length, seed = 0) =>
  Uint8Array.from({ length }, (_, index) => (index * 7 + curve * 13 + seed) % 237);

const single = (curve, length) =>
  AccountIdBytes.singleKey(algorithmOfAccountCurveId(curve), key(curve, length)).bytes;

function multisig(version, threshold, members) {
  return AccountIdBytes.multisig({
    version,
    threshold,
    members: canonicalMultisigMembers(
      members.map(([curve, weight, length, seed]) => ({
        algorithm: algorithmOfAccountCurveId(curve),
        publicKey: key(curve, length, seed),
        weight,
      })),
    ),
  }).bytes;
}

const CORPUS = new Map([
  ...[...CURVE_KEY_LENGTHS].map(([curve, length]) => [
    `single-${curve.toString(16).padStart(2, "0")}`,
    single(curve, length),
  ]),
  ["single-0f-long", single(0x0f, 300)],
  ["multisig-one", multisig(1, 1, [[0x01, 1, 32, 1]])],
  ["multisig-mixed", multisig(1, 3, [[0x01, 1, 32, 2], [0x02, 2, 1952, 3], [0x0f, 3, 65, 4]])],
  ["multisig-all", multisig(1, 7, [...CURVE_KEY_LENGTHS].map(([curve, length], index) => [curve, index + 1, length, index]))],
  ["protocol", AccountIdBytes.protocol(new TextEncoder().encode("iroha:test:protocol"), [new TextEncoder().encode("field")]).bytes],
]);

const counted = (count, bytes) => {
  const out = new Uint8Array(8 + bytes.length);
  new DataView(out.buffer).setBigUint64(0, BigInt(count), true);
  out.set(bytes, 8);
  return out;
};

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

test("corpus covers every curve and every class", () => {
  assert.ok([...CORPUS.values()].every((bytes) => bytes.length === 50));
  assert.deepEqual(new Set([...CORPUS.values()].map((bytes) => bytes[0])), new Set([0x04, 0x0c, 0x14]));
  const curves = [...CORPUS].filter(([name]) => name.startsWith("single")).map(([, bytes]) => bytes[1]);
  assert.deepEqual(new Set(curves), new Set(ACCOUNT_CURVE_WIRE_TAGS.keys()));
  assert.equal(new Set([...CORPUS.values()].map((bytes) => Buffer.from(bytes).toString("hex"))).size, CORPUS.size);
});

test("V1 Norito payload is the counted ID", () => {
  assert.deepEqual(AccountIdBytes.singleKey("ed25519", V1_KEY).bytes, V1_ID);
  assert.deepEqual(encodeAccountIdNorito(V1_ID), V1_NORITO);
  assert.deepEqual(decodeAccountIdNorito(V1_NORITO), V1_ID);
});

test("owner Norito codec writes and reads the counted ID for every class", () => {
  for (const [name, bytes] of CORPUS) {
    assert.deepEqual(encodeAccountIdNorito(bytes), counted(50, bytes), name);
    assert.deepEqual(decodeAccountIdNorito(encodeAccountIdNorito(bytes)), bytes, name);
  }
  const vectors = JSON.parse(read("fixtures/account/id_commitment_vectors.json")).positive;
  assert.ok(vectors.length > 0);
  for (const vector of vectors) {
    const bytes = hex(vector.id_hex);
    assert.deepEqual(decodeAccountIdNorito(encodeAccountIdNorito(bytes)), bytes, vector.case_id);
  }
});

test("class accessor reads the header", () => {
  const classes = { single: AccountIdClass.SINGLE_KEY, multisig: AccountIdClass.MULTISIG, protocol: AccountIdClass.PROTOCOL };
  for (const [name, bytes] of CORPUS) {
    const expected = classes[name.split("-")[0]];
    assert.equal(accountIdClass(bytes), expected, name);
    assert.equal(isSingleKeyAccountId(bytes), expected === AccountIdClass.SINGLE_KEY, name);
    assert.deepEqual(accountIdBytes(bytes), bytes, name);
  }
  // The retired embedded-controller headers and malformed IDs are refused.
  const v1 = [...V1_ID];
  for (const bytes of [
    [],
    [0x02, 0x00, 0x01, 0x20, ...new Array(32).fill(0)],
    [0x0a, ...new Array(49).fill(0)],
    [0x04, 0x00, ...new Array(48).fill(0)],
    v1.slice(0, -1),
    [...v1, 0],
  ]) {
    assert.throws(() => accountIdClass(Uint8Array.from(bytes)), AccountIdLayoutError, `${bytes.slice(0, 4)}`);
  }
  assert.throws(() => accountIdClass("0401"), TypeError);
});

test("layout errors carry the section 2.3 code of the first fault", () => {
  const cases = [
    [[], "ERR_INVALID_LENGTH"],
    [[...V1_ID].slice(0, -1), "ERR_INVALID_LENGTH"],
    [[0x05, ...[...V1_ID].slice(1)], "ERR_UNEXPECTED_EXTENSION_FLAG"],
    [[0x1c, ...[...V1_ID].slice(1)], "ERR_UNKNOWN_ADDRESS_CLASS"],
    [[0x24, ...[...V1_ID].slice(1)], "ERR_INVALID_HEADER_VERSION"],
    [[0x06, ...[...V1_ID].slice(1)], "ERR_INVALID_NORM_VERSION"],
    [[0x04, 0x00, ...[...V1_ID].slice(2)], "ERR_INVALID_CURVE_BYTE"],
    [[0x0c, 0x01, ...[...V1_ID].slice(2)], "ERR_INVALID_CURVE_BYTE"],
  ];
  for (const [bytes, code] of cases) {
    assert.throws(
      () => accountIdClass(Uint8Array.from(bytes)),
      (error) => error instanceof AccountIdLayoutError && error.code === code,
      code,
    );
  }
});

test("Norito decoder reads exactly one counted ID", () => {
  const id = CORPUS.get("single-01");
  const encoded = encodeAccountIdNorito(id);
  for (const bad of [
    [...encoded, 0],
    [...encoded].slice(0, -1),
    [...encoded].slice(0, 7),
    [...counted(49, id.subarray(0, 49))],
    [...counted(51, Uint8Array.from([...id, 0]))],
    [...counted(50, Uint8Array.from([0x02, ...id.subarray(1)]))],
  ]) {
    assert.throws(() => decodeAccountIdNorito(Uint8Array.from(bad)), AccountIdLayoutError, `${bad.length}`);
  }
  assert.throws(() => encodeAccountIdNorito(id.subarray(0, 49)), AccountIdLayoutError);
});

test("binding and curve accessor recompute the ID", () => {
  // AccountId::new(key) == account: the curve and every key byte, never a prefix.
  for (const [curve, length] of CURVE_KEY_LENGTHS) {
    const account = CORPUS.get(`single-${curve.toString(16).padStart(2, "0")}`);
    const own = key(curve, length);
    assert.equal(singleKeyAccountCurve(account), curve);
    assert.equal(accountIdBindsSingleKey(account, curve, own), true, `curve ${curve}`);
    assert.equal(accountIdBindsSingleKey(account, curve, own.subarray(0, -1)), false, `short key ${curve}`);
    assert.equal(accountIdBindsSingleKey(account, curve, Uint8Array.from([...own, 0])), false, `long key ${curve}`);
    assert.equal(accountIdBindsSingleKey(account, curve, key(curve, length, 1)), false, `other key ${curve}`);
    assert.equal(accountIdBindsSingleKey(account, curve === 0x01 ? 0x04 : 0x01, own), false, `curve ${curve}`);
  }
  assert.equal(accountIdBindsSingleKey(CORPUS.get("single-0f-long"), 0x0f, key(0x0f, 300)), true);
  assert.equal(accountIdBindsSingleKey(V1_ID, 0x01, V1_KEY), true);
  // Multisig and protocol accounts, malformed bytes and unknown curves bind no key.
  assert.equal(accountIdBindsSingleKey(CORPUS.get("multisig-one"), 0x01, key(0x01, 32, 1)), false);
  assert.equal(accountIdBindsSingleKey(CORPUS.get("protocol"), 0x01, V1_KEY), false);
  assert.equal(accountIdBindsSingleKey(V1_ID.subarray(0, 49), 0x01, V1_KEY), false);
  assert.equal(accountIdBindsSingleKey(V1_ID, 0x06, V1_KEY), false);
  assert.equal(accountIdBindsSingleKey(V1_ID, true, V1_KEY), false);
  assert.equal(accountIdBindsSingleKey(V1_ID, 0x01, new Uint8Array(0x10000)), false);
  for (const name of ["multisig-one", "protocol"]) {
    assert.throws(
      () => singleKeyAccountCurve(CORPUS.get(name)),
      (error) => error instanceof AccountIdLayoutError && /not single-key/u.test(error.message),
      name,
    );
  }
});
