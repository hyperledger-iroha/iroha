// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import test from "node:test";
import {
  extractToriiErrorFields,
  ToriiHttpError,
  toriiHttpErrorFromResponseText,
} from "../src/toriiErrors.js";

test("nested messages honor key priority, first spelling and array order", () => {
  const bodyJson = {
    description: "last",
    errors: [null, { details: ["", { Reason: "  first  " }] }, "second"],
    Message: "  ",
    message: "ignored duplicate",
    unrelated: { message: "ignored branch" },
  };
  assert.equal(extractToriiErrorFields({ bodyJson }).errorMessage, "first");
  assert.equal(extractToriiErrorFields({ bodyJson: [" ", bodyJson, "later"] }).errorMessage, "first");
  bodyJson.Message = "primary";
  assert.equal(extractToriiErrorFields({ bodyJson }).errorMessage, "primary");
});

test("reject codes use the first nonblank source and only display text is truncated", () => {
  const long = "x".repeat(513);
  for (const [rejectCodeHeader, direct, expected] of [
    [" header ", "direct", "header"],
    [" ", " direct ", "direct"],
    [null, 42, long],
  ]) {
    const details = { reject_code: direct, axt: { code: ` ${long} ` } };
    const bodyText = JSON.stringify({ message: long, details });
    const error = toriiHttpErrorFromResponseText({ status: 422, bodyText, rejectCodeHeader });
    assert.equal(error.bodyText, bodyText);
    assert.equal(error.code, expected);
    assert.equal(error.rejectCode, expected);
    assert.equal(error.errorMessage, `${long.slice(0, 512)}...`);
  }
});

test("HTTP messages suppress repeated details without changing the caller's expected order", () => {
  const expected = [204, 200];
  const base = "Torii responded with HTTP 422 Invalid (expected 200, 204)";
  for (const [fields, suffix] of [
    [{ code: "bad", rejectCode: "bad", errorMessage: "bad" }, ": bad"],
    [{ code: "bad", rejectCode: "field", errorMessage: "missing" }, ": reject=field — bad — missing"],
    [{ errorMessage: "missing" }, ": missing"],
    [{ bodyText: "  diagnostic  " }, ": diagnostic"],
    [{}, ""],
  ]) {
    const error = new ToriiHttpError({ status: 422, statusText: "Invalid", expected, ...fields });
    assert.equal(error.message, base + suffix);
    assert.deepEqual(error.expected, [204, 200]);
    assert.notEqual(error.expected, expected);
  }
  assert.deepEqual(expected, [204, 200]);
});
