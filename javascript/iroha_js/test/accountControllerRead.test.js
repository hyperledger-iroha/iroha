import assert from "node:assert/strict";
import test from "node:test";

import {
  accountControllerReadKind,
  normalizeAccountControllerRead,
  requireAccountRowController,
} from "../src/accountControllerRead.js";

const SINGLE = { status: "recorded", record: { kind: "Single", payload: `ed0120${"AB".repeat(32)}` } };
const MULTISIG = {
  status: "recorded",
  record: {
    kind: "Multisig",
    payload: { version: 1, threshold: 1, members: [{ public_key: `ed0120${"CD".repeat(32)}`, weight: 1 }] },
  },
};

test("account controller reads accept exactly the three statuses", () => {
  for (const value of [SINGLE, MULTISIG, { status: "absent" }, { status: "too_large" }]) {
    assert.equal(normalizeAccountControllerRead(value), value);
  }
  assert.equal(accountControllerReadKind(SINGLE), "single_key");
  assert.equal(accountControllerReadKind(MULTISIG), "multisig");
  assert.equal(accountControllerReadKind({ status: "absent" }), undefined);
  assert.equal(accountControllerReadKind({ status: "too_large" }), undefined);
});

test("account controller reads refuse null, unknown statuses and extra fields", () => {
  for (const value of [
    null, undefined, "absent", [], {}, { status: "null" }, { status: "Recorded", record: SINGLE.record },
    { status: "recorded" }, { status: "absent", record: SINGLE.record }, { status: "too_large", extra: 1 },
    { ...SINGLE, extra: 1 }, { status: "recorded", record: null },
    { status: "recorded", record: { kind: "Single" } },
    { status: "recorded", record: { kind: "Single", payload: "" } },
    { status: "recorded", record: { kind: "Single", payload: {} } },
    { status: "recorded", record: { kind: "Multisig", payload: [] } },
    { status: "recorded", record: { kind: "Protocol", payload: "x" } },
    { status: "recorded", record: { ...SINGLE.record, extra: 1 } },
  ]) {
    assert.throws(() => normalizeAccountControllerRead(value, "row.controller"), TypeError, JSON.stringify(value));
  }
  assert.throws(() => normalizeAccountControllerRead({ status: "nope" }, "row.controller"), /row\.controller\.status/u);
});

test("complete account rows must carry a valid controller and pass through unchanged", () => {
  const row = { id: "account", label: null, controller: { status: "absent" } };
  assert.equal(requireAccountRowController(row, "account row"), row);
  assert.deepEqual(row, { id: "account", label: null, controller: { status: "absent" } });
  assert.throws(() => requireAccountRowController({ id: "account" }, "account row"), /account row must carry a controller/u);
  assert.throws(() => requireAccountRowController({ id: "account", controller: null }, "account row"), /account row\.controller/u);
  assert.throws(() => requireAccountRowController(null, "account row"), TypeError);
});
