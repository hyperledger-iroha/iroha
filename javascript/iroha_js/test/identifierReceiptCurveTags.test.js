// The identifier-receipt payload re-encodes the receipt's account as the Rust
// `AccountId`: the 50-byte commitment as a byte string, an 8-byte count then the
// ID, for every account class (specs/account_id_commitment.md section 2.3). The
// ID carries no key, so the payload carries no algorithm wire tag.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { encodeIdentifierResolutionReceiptPayload } from "../src/toriiClient.js";

const repo = new URL("../../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, repo), "utf8");
const vectors = JSON.parse(read("fixtures/account/id_commitment_vectors.json")).positive;
const receipt = JSON.parse(read("fixtures/soracloud/identifier_receipt_vectors_v1.json")).receipt;

test("identifier receipt payloads end with the Norito AccountId of every account class", () => {
  const classes = new Set();
  for (const vector of vectors) {
    const id = Buffer.from(vector.id_hex, "hex");
    assert.equal(id.length, 50, vector.case_id);
    const encoded = encodeIdentifierResolutionReceiptPayload({ ...receipt.payload, account_id: vector.i105.sora });
    const count = Buffer.alloc(8);
    count.writeBigUInt64LE(50n);
    // The last field: its compact length (58), then the count and the ID.
    const expected = Buffer.concat([Buffer.of(58), count, id]);
    assert.deepEqual(encoded.subarray(encoded.length - expected.length), expected, vector.case_id);
    classes.add(vector.class);
  }
  assert.deepEqual([...classes].sort(), ["multisig", "protocol", "single"]);
});

test("identifier receipt payloads write the account through the account-ID owner only", () => {
  const source = read("javascript/iroha_js/src/toriiClient.js");
  const start = source.indexOf("function identifierAccountIdPayload(");
  assert.ok(start >= 0, "toriiClient.js no longer defines identifierAccountIdPayload");
  assert.match(source.slice(start, source.indexOf("\n}\n", start)), /encodeAccountIdNorito\(/);
  for (const retired of ["identifierAlgorithmTagForCurveId", "identifierPublicKeyPayload", "identifierMultisigPolicyPayload"]) {
    assert.ok(!source.includes(retired), `${retired} reads a key out of an account ID`);
  }
});
