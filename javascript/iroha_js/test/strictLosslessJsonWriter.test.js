import test from "node:test";
import assert from "node:assert/strict";
import {
  parseStrictLosslessIntegerJson,
  parseStrictLosslessJson,
  stringifyStrictLosslessIntegerJson,
  stringifyStrictLosslessJson,
} from "../src/strictLosslessJson.js";

test("strict JSON writer rejects array accessors without invoking them", () => {
  for (const enumerable of [true, false]) {
    let getterCalls = 0;
    const value = [1];
    Object.defineProperty(value, "0", {
      enumerable,
      get() {
        getterCalls += 1;
        value.push(2);
        return 1;
      },
    });
    assert.throws(
      () => stringifyStrictLosslessIntegerJson({ values: value }, "request"),
      /root\.values\[0\]: accessor properties are forbidden/u,
    );
    assert.equal(getterCalls, 0);
    assert.equal(value.length, 1);
  }
});

test("strict JSON writer rejects malformed Unicode in values and keys", () => {
  for (const invalid of ["\ud800", "\udfff", "a\ud800b", "\ud800\ud800", "\udfff\ud800"]) {
    for (const value of [invalid, [invalid], { value: invalid }, { [invalid]: 1 }]) {
      assert.throws(
        () => stringifyStrictLosslessIntegerJson(value, "request"),
        /Unicode scalar/u,
      );
    }
  }
});

test("strict JSON writer roundtrips Unicode scalars, exact integers, and dense arrays", () => {
  const key = "\u{10000}\u{10ffff}";
  const value = Object.assign(Object.create(null), {
    [key]: ["日本語\u0000\ud7ff\ue000\u{1f600}", 9007199254740993n, -7, true, null],
  });
  assert.deepEqual(
    parseStrictLosslessIntegerJson(stringifyStrictLosslessIntegerJson(value, "request"), "response"),
    value,
  );
  assert.throws(() => stringifyStrictLosslessIntegerJson(new Array(1), "request"), /sparse arrays/u);
});

test("strict JSON writer admits floats only inside named metadata paths", () => {
  const options = { floatingPointPaths: [["entry", "metadata"]] };
  const value = {
    entry: { height: 18446744073709551615n, metadata: { rows: [1.5, 9007199254740993n, -0, 2] } },
  };
  const text = stringifyStrictLosslessJson(value, "request", options);
  assert.equal(text, '{"entry":{"height":18446744073709551615,"metadata":{"rows":[1.5,9007199254740993,0,2]}}}');
  const parsed = parseStrictLosslessJson(text, "response", options);
  assert.equal(parsed.entry.height, 18446744073709551615n);
  assert.deepEqual(parsed.entry.metadata.rows, [1.5, 9007199254740993n, 0, 2]);

  for (const invalid of [
    { entry: { height: 1.5, metadata: {} } },
    { entry: { height: 9007199254740992, metadata: {} } },
    { entry: { metadata: { n: 9007199254740992 } } },
    { entry: { metadata: { n: Infinity } } },
    { entry: { metadata: { n: NaN } } },
    { entry: { metadata: {} }, metadata: { n: 1.5 } },
  ]) {
    assert.throws(() => stringifyStrictLosslessJson(invalid, "request", options), /number values must be/);
  }
  assert.throws(() => stringifyStrictLosslessIntegerJson({ n: 1.5 }, "request"), /safe integers/);
  assert.throws(() => stringifyStrictLosslessJson(1, "request", { floatingPointPaths: [[]] }), /non-empty string paths/);
});
