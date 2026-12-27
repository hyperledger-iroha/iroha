// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import test from "node:test";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { canonicalStockSessionV1, createStockSessionEncoderV1 } from "../src/stockSession.js";

test("Stock session passes exact response text and deployment prefix to the native codec", () => {
  const text = '  {"revision":18446744073709551615,"account":"ﾃﾘﾈ"}\n';
  const record = Buffer.of(7, 8);
  const encode = createStockSessionEncoderV1(createNativeRuntime({
    canonicalStockSessionV1(value, prefix) {
      assert.equal(value, text);
      assert.equal(prefix, 753);
      return record;
    },
  }));
  const bytes = encode(text, 753);
  record.fill(0);
  assert.deepEqual(bytes, Uint8Array.of(7, 8));
});

test("Stock session rejects malformed or oversized text before asking the native host", () => {
  for (const raw of ["", {}, Buffer.of(1), "\ud800", "💮".repeat(2 * 1024 * 1024 + 1)]) {
    assert.throws(() => canonicalStockSessionV1(raw, 753), /UTF-8/);
  }
  for (const prefix of [-1, 65536, 1.5, "753", undefined]) {
    assert.throws(() => canonicalStockSessionV1("{}", prefix), /networkPrefix/);
  }
});

test("Stock session requires a bounded native result and propagates native refusals", () => {
  const encoder = method => createStockSessionEncoderV1(createNativeRuntime({ canonicalStockSessionV1: method }));
  for (const invalid of [new Uint8Array(), new Uint8Array(4 * 1024 * 1024 + 1), "not bytes", undefined]) {
    assert.throws(() => encoder(() => invalid)("{}", 753), /session bytes/);
  }
  assert.throws(() => encoder(undefined)("{}", 753), /unavailable/);
  assert.throws(() => encoder(() => { throw new Error("invalid native record"); })("{}", 753), /invalid native record/);
});
