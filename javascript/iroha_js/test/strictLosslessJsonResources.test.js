import test from "node:test";
import assert from "node:assert/strict";
import {
  parseStrictIntegerJsonWithBoundedString,
  parseStrictLosslessIntegerJson,
  parseStrictLosslessJson,
} from "../src/strictLosslessJson.js";

test("long JSON string spans preserve escape, scalar and depth checks", () => {
  const span = "x".repeat(16_384);
  const decoded = span + '"\\/\b\f\n\r\t日本語😀😀' + span;
  const encoded = span + '\\"\\\\\\/\\b\\f\\n\\r\\t日本語😀\\ud83d\\ude00' + span;
  const source = '{"text":"' + encoded + '"}';
  const bounded = (text, limit) => parseStrictIntegerJsonWithBoundedString(text, "reply", "text", limit);
  assert.equal(bounded(source, decoded.length).text, decoded);
  assert.equal(parseStrictLosslessIntegerJson(source, "reply").text, decoded);
  assert.throws(() => bounded(source, decoded.length - 1), RangeError);
  for (const bad of ["\n", "\ud800", "\udfff", "\\ud800", "\\udfff", "\\q", "\\u123x"]) {
    const malformed = '{"text":"' + span + bad + span + '"}';
    assert.throws(() => bounded(malformed, decoded.length), TypeError);
    assert.throws(() => parseStrictLosslessIntegerJson(malformed, "reply"), TypeError);
  }
  const nested = '{"text":"a","other":' + "[".repeat(128) + "1" + "]".repeat(128) + "}";
  assert.throws(() => bounded(nested, 1), /128-level nesting limit/u);
});

test("strict integer parsing avoids per-node traversal-path copies", () => {
  const source = `[${"1,".repeat(20_000)}1]`;
  const original = Array.prototype[Symbol.iterator];
  let iteratorCalls = 0;
  let result;
  try {
    Array.prototype[Symbol.iterator] = function () { iteratorCalls++; return original.call(this); };
    result = parseStrictLosslessIntegerJson(source, "large integer page");
  } finally { Array.prototype[Symbol.iterator] = original; }
  assert.equal(result.length, 20_001);
  assert.equal(iteratorCalls, 0, "integer-only decoding must not copy a path per JSON node");
});

test("metadata path stack restores exact siblings and array positions without widening numeric admission", () => {
  const options = { floatingPointPaths: [["manifest", "metadata"]] };
  const parsed = parseStrictLosslessJson('{"manifest":{"metadata":{"rows":[{"n":1.5},2e0]},"height":2},"other":[1,2]}', "metadata", options);
  assert.equal(parsed.manifest.metadata.rows[0].n, 1.5);
  assert.equal(parsed.manifest.metadata.rows[1], 2);
  for (const source of ['{"manifest":{"metadata":{"n":1.5},"height":2.0}}', '{"manifest":{"metadata":{"n":1.5}},"metadata":{"n":2e0}}', '{"manifest":{"metadata":{"n":1.5}},"other":[2.0]}']) {
    assert.throws(() => parseStrictLosslessJson(source, "metadata", options), /canonical integers/);
  }
});
