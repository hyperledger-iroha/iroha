import assert from "node:assert/strict";
import test from "node:test";
import { isCanonicalKotodamaStateTypeName } from "../src/kotodamaIdentifiers.js";

test("durable empty products preserve their nominal spelling at root and nested positions", () => {
  for (const type of [
    "Fixture::Empty{}",
    "Fixture::Other{}", "Fixture::Transfer{}",
    "List<Fixture::Empty{}, 2>",
    "List<List<Fixture::Empty{}, 2>, 2>",
    "Fixture::Envelope{empty: Fixture::Empty{}}",
    "StateMap<int, Fixture::Empty{}>",
    "std/math@1.0.0::Math::Empty{}",
  ]) assert.equal(isCanonicalKotodamaStateTypeName(type), true, type);
});

test("empty products do not relax canonical syntax or reserved type shapes", () => {
  for (const type of [
    "Empty{}", "Envelope{empty: Empty{}}",
    "{}", "Fixture::Empty{", "Fixture::Empty{ }", "Fixture::Empty{,}", "Fixture::Empty{: int}",
    "Fixture::Empty{field: int, }", "Fixture::Empty{}trailing", "List<Fixture::Empty{},2>",
    "List<Fixture::Empty{}, 0>", "Fixture::Envelope{empty: Fixture::Empty{}, empty: Fixture::Empty{}}",
    "StatePage{}", "Option{}", "int{}",
  ]) assert.equal(isCanonicalKotodamaStateTypeName(type), false, type);
});

test("nested types distinguish type arguments, capacities and tuple separators", () => {
  const errors = new Set(["Fixture::Missing"]);
  for (const type of [
    "Result<Option<()>, Fixture::Missing>",
    "List<(int, Option<bool>, Result<string, Fixture::Missing>), 64>",
    "StateMap<(int, bool), List<StateCursor<(int, bool)>, 1>>",
  ]) assert.equal(isCanonicalKotodamaStateTypeName(type, errors), true, type);
  for (const type of [
    "Option<int, bool>", "Result<int>", "Result<int,bool>", "Result<int, Fixture::Unknown>",
    "Result<int, 2>", "List<int, bool>", "List<int, 01>", "List<int, 65>",
    "(int)", "(int, )", "(int, bool, )", "Option<StateMap<int, int>>",
  ]) assert.equal(isCanonicalKotodamaStateTypeName(type, errors), false, type);
});

test("a StateMap gives its key and value separate 256-node budgets", () => {
  const tuple = (n) => `(${Array(n).fill("int").join(", ")})`;
  const full = tuple(255); // The tuple itself counts as one node.
  const extra = tuple(256);
  assert.equal(isCanonicalKotodamaStateTypeName(`StateMap<${full}, ${full}>`), true);
  assert.equal(isCanonicalKotodamaStateTypeName(`StateMap<${extra}, int>`), false);
  assert.equal(isCanonicalKotodamaStateTypeName(`StateMap<int, ${extra}>`), false);
  assert.equal(isCanonicalKotodamaStateTypeName(`Option<${full}>`), false);
  const deep = "Option<".repeat(255) + "int" + ">".repeat(255);
  assert.equal(isCanonicalKotodamaStateTypeName(deep), true);
  assert.equal(isCanonicalKotodamaStateTypeName(`StateMap<int, ${deep}>`), false);
});

test("a StatePage cursor repeats the item's exact key type", () => {
  const page = (key) =>
    `kotodama::StatePage{items: List<((int, bool), string), 8>, next: Option<StateCursor<${key}>>}`;
  assert.equal(isCanonicalKotodamaStateTypeName(page("(int, bool)")), true);
  assert.equal(isCanonicalKotodamaStateTypeName(page("(bool, int)")), false);
});
