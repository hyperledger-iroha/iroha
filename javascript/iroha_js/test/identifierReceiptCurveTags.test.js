// The identifier-receipt payload re-encodes the receipt's account as the Rust
// `AccountId`, whose `PublicKey` starts with the `iroha_crypto::Algorithm` wire
// tag. Account curve identifiers and wire tags are different numberings
// (specs/account_id_commitment.md section 3.2), so every curve needs its row.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { ACCOUNT_CURVE_WIRE_TAGS } from "../src/accountId.js";
import { CurveId } from "../src/curveRegistry.js";

const repo = new URL("../../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, repo), "utf8");

function rustCurveWireTags() {
  const algorithms = /pub enum Algorithm \{([\s\S]*?)\n\}/.exec(
    read("crates/iroha_crypto/src/algorithm.rs"),
  );
  assert.ok(algorithms, "algorithm.rs no longer defines `pub enum Algorithm`");
  const tags = new Map(
    [...algorithms[1].matchAll(/^\s*(\w+) = (\d+),/gm)].map(([, name, tag]) => [name, Number(tag)]),
  );
  const curveSource = read("crates/iroha_data_model/src/account/curve.rs");
  const curveIds = new Map(
    [...curveSource.matchAll(/pub const (\w+): Self = Self\((\d+)\);/g)].map(([, name, id]) => [
      name,
      Number(id),
    ]),
  );
  const body = /pub const fn from_algorithm\(algorithm: Algorithm\) -> Self \{([\s\S]*?)\n {4}\}/.exec(
    curveSource,
  );
  assert.ok(body, "curve.rs no longer defines `CurveId::from_algorithm`");
  const expected = new Map();
  for (const [, variant, constant] of body[1].matchAll(/Algorithm::(\w+) => Self::(\w+),/g)) {
    expected.set(curveIds.get(constant), tags.get(variant));
  }
  assert.equal(expected.size, tags.size);
  return expected;
}

test("identifier receipt payloads take wire tags from the owner table, which covers every Rust curve", () => {
  const expected = rustCurveWireTags();
  assert.equal(expected.size, Object.keys(CurveId).length);
  const sorted = (map) => new Map([...map].sort(([a], [b]) => a - b));
  assert.deepEqual(sorted(ACCOUNT_CURVE_WIRE_TAGS), sorted(expected));
  assert.equal(ACCOUNT_CURVE_WIRE_TAGS.get(CurveId.MLDSA87), 11);
  assert.equal(ACCOUNT_CURVE_WIRE_TAGS.get(CurveId.AIGIS_SIG2_SM3), 12);
  const source = read("javascript/iroha_js/src/toriiClient.js");
  const start = source.indexOf("function identifierAlgorithmTagForCurveId(");
  assert.ok(start >= 0, "toriiClient.js no longer defines identifierAlgorithmTagForCurveId");
  assert.match(source.slice(start, source.indexOf("\n}\n", start)), /accountCurveWireTag\(curve\)/);
});
