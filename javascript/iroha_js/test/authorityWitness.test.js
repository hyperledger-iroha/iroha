// The transaction authority witness codec and step W3
// (specs/account_id_commitment.md sections 5.2 and 5.3). The current-layout
// vectors are the ones crates/iroha_data_model/src/account/witness/codec_tests.rs
// pins byte for byte (V1, V2, V5); the dense ones follow norito.md
// "Dense layout". Rust-produced transaction frames are added at regeneration.
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  MAX_ACCOUNT_PUBLIC_KEY_BYTES,
  MAX_SINGLE_AUTHORITY_WITNESS_FIELD_BYTES as ENVELOPE_WITNESS_BOUND,
} from "../src/connectApproval.js";
import {
  AuthorityWitnessError,
  MAX_SINGLE_AUTHORITY_WITNESS_FIELD_BYTES,
  MAX_WITNESS_PUBLIC_KEY_BYTES,
  checkAuthorityWitnessStructure,
  decodeAuthorityWitness,
  encodeAuthorityWitness,
  isStructurallyValidPublicKey,
  multisigAuthorityWitness,
  singleAuthorityWitness,
} from "../src/authorityWitness.js";

// RFC 8032 section 7.1 TEST 1 to TEST 3 public keys and vector V2's secp256k1 key.
const TEST1 = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
const TEST2 = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
const TEST3 = "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025";
const SECP = "0312273e8810581e58948d3fb8f9e8ad53aaa21492ebb8703915bbb565a21b7fcc";

const hex = (bytes) => Buffer.from(bytes).toString("hex");
const key = (text) => Buffer.from(text, "hex");
const ed = (text) => ({ algorithm: "ed25519", publicKey: key(text), weight: 1 });
const v5 = () => multisigAuthorityWitness({ version: 1, threshold: 2, members: [ed(TEST2), ed(TEST1), ed(TEST3)] });
const refused = (code) => (error) => error instanceof AuthorityWitnessError && error.code === code;

test("single-key witnesses are the pinned V1 and V2 payloads", () => {
  const v1 = singleAuthorityWitness("ed25519", key(TEST1));
  const v1Bytes = encodeAuthorityWitness(v1);
  assert.equal(hex(v1Bytes), `00000000040000000028${"2000000000000000"}${TEST1}`);
  assert.equal(v1Bytes.length, 50);
  assert.deepEqual(decodeAuthorityWitness(v1Bytes), v1);
  const v2 = singleAuthorityWitness("secp256k1", key(SECP));
  const v2Bytes = encodeAuthorityWitness(v2);
  assert.equal(hex(v2Bytes), `00000000040100000029${"2100000000000000"}${SECP}`);
  assert.equal(v2Bytes.length, 51);
  assert.deepEqual(decodeAuthorityWitness(v2Bytes), v2);
});

test("the V5 multisig witness is the pinned 171-byte payload", () => {
  const member = (text) => `31040000000028${"2000000000000000"}${text}020100`;
  const sequence = `0300000000000000${[TEST2, TEST1, TEST3].map(member).join("")}`;
  const expected = `01000000a5010101020200${"9e01"}${sequence}`;
  const bytes = encodeAuthorityWitness(v5());
  assert.equal(hex(bytes), expected);
  assert.equal(bytes.length, 171);
  assert.deepEqual(decodeAuthorityWitness(bytes), v5());
});

test("dense witnesses use varint tags and counts and raw key bytes", () => {
  const v1 = singleAuthorityWitness("ed25519", key(TEST1));
  const dense = encodeAuthorityWitness(v1, { layout: "dense" });
  assert.equal(hex(dense), `00010021${"20"}${TEST1}`);
  assert.deepEqual(decodeAuthorityWitness(dense, { layout: "dense" }), v1);
  const multisig = encodeAuthorityWitness(v5(), { layout: "dense" });
  assert.deepEqual(decodeAuthorityWitness(multisig, { layout: "dense" }), v5());
  // A frame of one layout never decodes as the other.
  assert.throws(() => decodeAuthorityWitness(dense), AuthorityWitnessError);
  assert.throws(() => decodeAuthorityWitness(encodeAuthorityWitness(v1), { layout: "dense" }), AuthorityWitnessError);
});

test("every algorithm round-trips in both layouts", () => {
  const keys = new Map([
    ["ed25519", key(TEST1)],
    ["secp256k1", key(SECP)],
    ["bls_normal", Buffer.alloc(48, 1)],
    ["bls_small", Buffer.alloc(96, 2)],
    ["ml-dsa", Buffer.alloc(1952, 3)],
    ["ml-dsa-87", Buffer.alloc(2592, 4)],
    ["gost3410-2012-256-paramset-a", Buffer.alloc(64, 5)],
    ["gost3410-2012-256-paramset-b", Buffer.alloc(64, 6)],
    ["gost3410-2012-256-paramset-c", Buffer.alloc(64, 7)],
    ["gost3410-2012-512-paramset-a", Buffer.alloc(128, 8)],
    ["gost3410-2012-512-paramset-b", Buffer.alloc(128, 9)],
    ["sm2", Buffer.concat([Buffer.of(0, 3), Buffer.from("abc"), Buffer.of(4), Buffer.alloc(64, 1)])],
    ["aigis-sig2-sm3", Buffer.concat([Buffer.alloc(32), Buffer.alloc(1280, 236)])],
  ]);
  for (const [algorithm, publicKey] of keys) {
    const witness = singleAuthorityWitness(algorithm, publicKey);
    for (const layout of ["current", "dense"]) {
      assert.deepEqual(decodeAuthorityWitness(encodeAuthorityWitness(witness, { layout }), { layout }), witness, `${algorithm} ${layout}`);
    }
  }
});

test("decoding checks framing and the algorithm tag, not keys", () => {
  // Thirty-one bytes are no Ed25519 key, and decoding does not care (step W3 does).
  const short = Buffer.from(`00000000040000000027${"1f00000000000000"}${"11".repeat(31)}`, "hex");
  const decoded = decodeAuthorityWitness(short);
  assert.equal(decoded.publicKey.length, 31);
  assert.throws(() => checkAuthorityWitnessStructure(decoded), refused("malformed_key"));
  const valid = encodeAuthorityWitness(singleAuthorityWitness("ed25519", key(TEST1)));
  for (const wireTag of [13, 0x7f, 0xff, 0x100, 0xffff_ffff]) {
    const bytes = Buffer.from(valid);
    bytes.writeUInt32LE(wireTag, 5);
    assert.throws(() => decodeAuthorityWitness(bytes), refused("malformed_witness"), `tag ${wireTag}`);
  }
  const variant = Buffer.from(valid);
  variant[0] = 2;
  assert.throws(() => decodeAuthorityWitness(variant), refused("malformed_witness"));
  const count = Buffer.from(valid);
  count[10] = 32 + 1;
  assert.throws(() => decodeAuthorityWitness(count), refused("malformed_witness"));
  assert.throws(() => decodeAuthorityWitness(valid.subarray(0, valid.length - 1)), refused("malformed_witness"));
  assert.throws(() => decodeAuthorityWitness(Buffer.concat([valid, Buffer.of(0)])), refused("malformed_witness"));
  // A field length written with a non-shortest varint.
  const padded = Buffer.concat([valid.subarray(0, 4), Buffer.of(0x84, 0x00), valid.subarray(5)]);
  assert.throws(() => decodeAuthorityWitness(padded), refused("malformed_witness"));
  // A member count that the bytes cannot hold is refused before any member is read.
  const members = Buffer.from(encodeAuthorityWitness(v5()));
  members.writeBigUInt64LE(1n << 40n, 13);
  assert.throws(() => decodeAuthorityWitness(members), refused("malformed_witness"));
});

test("step W3 checks every algorithm's structural envelope", () => {
  assert.equal(isStructurallyValidPublicKey("ed25519", key(TEST1)), true);
  assert.equal(isStructurallyValidPublicKey("ed25519", Buffer.alloc(32)), false);
  assert.equal(isStructurallyValidPublicKey("ed25519", key(TEST1).subarray(1)), false);
  const secp = key(SECP);
  assert.equal(isStructurallyValidPublicKey("secp256k1", secp), true);
  assert.equal(isStructurallyValidPublicKey("secp256k1", Buffer.concat([Buffer.of(4), secp.subarray(1)])), false);
  const sm2 = (distid, tag = 4) =>
    Buffer.concat([Buffer.of(distid.length >> 8, distid.length & 0xff), distid, Buffer.of(tag), Buffer.alloc(64, 1)]);
  assert.equal(isStructurallyValidPublicKey("sm2", sm2(Buffer.from("1234567812345678"))), true);
  assert.equal(isStructurallyValidPublicKey("sm2", sm2(Buffer.alloc(0))), true);
  assert.equal(isStructurallyValidPublicKey("sm2", sm2(Buffer.of(0xff))), false);
  assert.equal(isStructurallyValidPublicKey("sm2", sm2(Buffer.from("id"), 2)), false);
  assert.equal(isStructurallyValidPublicKey("sm2", Buffer.of(0x20, 0x00)), false);
  const aigis = (fill) => Buffer.concat([Buffer.alloc(32, 9), Buffer.alloc(1280, fill)]);
  assert.equal(isStructurallyValidPublicKey("aigis-sig2-sm3", aigis(236)), true);
  assert.equal(isStructurallyValidPublicKey("aigis-sig2-sm3", aigis(237)), false);
  assert.equal(isStructurallyValidPublicKey("aigis-sig2-sm3", aigis(0)), false);
  assert.equal(isStructurallyValidPublicKey("ml-dsa", Buffer.alloc(1952)), false);
  assert.equal(isStructurallyValidPublicKey("unknown", key(TEST1)), false);
  assert.equal(MAX_WITNESS_PUBLIC_KEY_BYTES, 8258);
  assert.equal(MAX_ACCOUNT_PUBLIC_KEY_BYTES, MAX_WITNESS_PUBLIC_KEY_BYTES);
  // The signed-envelope bound counts the largest witness field.
  assert.equal(ENVELOPE_WITNESS_BOUND, MAX_SINGLE_AUTHORITY_WITNESS_FIELD_BYTES);
  const largest = singleAuthorityWitness("sm2", sm2(Buffer.alloc(8191, 0x61)));
  assert.equal(largest.publicKey.length, MAX_WITNESS_PUBLIC_KEY_BYTES);
  const encoded = encodeAuthorityWitness(largest);
  assert.ok(encoded.length + 3 <= MAX_SINGLE_AUTHORITY_WITNESS_FIELD_BYTES);
});

test("step W3 applies the commitment's multisig shape rules, then each key", () => {
  checkAuthorityWitnessStructure(v5());
  const policy = (fields) => multisigAuthorityWitness({ version: 1, threshold: 2, members: [ed(TEST2), ed(TEST1), ed(TEST3)], ...fields });
  for (const witness of [
    policy({ version: 2 }),
    policy({ threshold: 0 }),
    policy({ threshold: 4 }),
    policy({ members: [] }),
    policy({ members: [ed(TEST1), ed(TEST2)] }),
    policy({ members: [ed(TEST2), ed(TEST2)] }),
    policy({ members: [ed(TEST2), { ...ed(TEST1), weight: 0 }] }),
  ]) {
    assert.throws(() => checkAuthorityWitnessStructure(witness), refused("policy"));
    assert.throws(() => encodeAuthorityWitness(witness), refused("policy"));
  }
  const badKey = policy({ members: [{ ...ed(TEST1), publicKey: Buffer.alloc(32) }, ed(TEST2)] });
  assert.throws(() => checkAuthorityWitnessStructure(badKey), refused("malformed_key"));
  assert.throws(
    () => encodeAuthorityWitness(singleAuthorityWitness("ed25519", key(TEST1).subarray(1))),
    refused("malformed_key"),
  );
});
