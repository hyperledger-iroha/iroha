// The identifier-receipt payload re-encodes the receipt's account as the Rust
// `AccountId`, whose `PublicKey` starts with the `iroha_crypto::Algorithm` wire
// tag. Account curve identifiers and wire tags are different numberings
// (specs/account_id_commitment.md section 3.2), so every curve needs its row.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { CurveId, getCurveEntryByAlgorithm } from "../src/curveRegistry.js";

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

function jsSwitchTable(path, functionName) {
  const source = read(path);
  const start = source.indexOf(`function ${functionName}(`);
  assert.ok(start >= 0, `${path} no longer defines ${functionName}`);
  const body = source.slice(start, source.indexOf("\n}\n", start));
  const table = new Map();
  for (const [, algorithm, tag] of body.matchAll(/case "([^"]+)":\s*return (\d+);/g)) {
    const entry = getCurveEntryByAlgorithm(algorithm);
    assert.ok(entry, `${functionName} names unknown algorithm ${algorithm}`);
    table.set(entry.id, Number(tag));
  }
  return table;
}

test("identifier receipt curve table maps every Rust account curve to its wire tag", () => {
  const expected = rustCurveWireTags();
  assert.equal(expected.size, Object.keys(CurveId).length);
  const table = jsSwitchTable(
    "javascript/iroha_js/src/toriiClient.js",
    "identifierAlgorithmTagForCurveId",
  );
  const sorted = (map) => new Map([...map].sort(([a], [b]) => a - b));
  assert.deepEqual(sorted(table), sorted(expected));
  assert.equal(table.get(CurveId.MLDSA87), 11);
  assert.equal(table.get(CurveId.AIGIS_SIG2_SM3), 12);
});
