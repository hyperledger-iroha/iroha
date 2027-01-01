import assert from "node:assert/strict";
import test from "node:test";

import { crc64Xz } from "../src/crc64Xz.js";

// Bit-by-bit reference, independent of the lookup tables and word splitting.
function referenceCrc64Xz(bytes) {
  let crc = 0xffff_ffff_ffff_ffffn;
  for (const byte of bytes) {
    crc ^= BigInt(byte) & 0xffn;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >> 1n) ^ ((crc & 1n) ? 0xc96c_5795_d787_0f42n : 0n);
    }
  }
  return crc ^ 0xffff_ffff_ffff_ffffn;
}

test("crc64Xz matches the canonical CRC-64/XZ check value", () => {
  assert.equal(crc64Xz(new Uint8Array()), 0n);
  assert.equal(
    crc64Xz(new TextEncoder().encode("123456789")),
    0x995d_c9bb_df19_39fan,
  );
});

test("crc64Xz matches binary vectors from xz --check=crc64", () => {
  assert.equal(crc64Xz(Uint8Array.of(0)), 0x1fad_a173_6467_3f59n);
  assert.equal(crc64Xz(Uint8Array.of(0xff)), 0xff00_0000_0000_0000n);
  const allBytes = Uint8Array.from({ length: 256 }, (_, i) => i);
  assert.equal(crc64Xz(allBytes), 0x7241_4b2f_65db_3ab0n);
});

test("crc64Xz agrees with the bitwise reference for unaligned views and every tail length", () => {
  let seed = 0x1234_5678;
  const data = Buffer.alloc(65_536 + 10);
  for (let i = 0; i < data.length; i += 1) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    data[i] = seed >>> 24;
  }
  for (const length of [...Array(33).keys(), 255, 256, 257, 4095, 4096, 65_537]) {
    const view = data.subarray(3, 3 + length);
    const expected = referenceCrc64Xz(view);
    assert.equal(crc64Xz(view), expected, `Buffer of length ${length}`);
    assert.equal(crc64Xz(new Uint8Array(view.buffer, view.byteOffset, length)), expected);
  }
});

test("crc64Xz preserves iterable byte conversion and errors", () => {
  const values = [0, -1, 256, 0x1234, 0x1234_5678_90ab_cdefn, "0x42", true];
  const expected = referenceCrc64Xz(values);
  assert.equal(crc64Xz(values), expected);
  assert.equal(crc64Xz(values.values()), expected);
  assert.throws(() => crc64Xz(new ArrayBuffer(8)), TypeError);
  assert.throws(() => crc64Xz([1.5]), RangeError);
  assert.throws(() => crc64Xz(["invalid"]), SyntaxError);
});

test("crc64Xz respects the typed array iterator even with shadowed properties", () => {
  const view = new TextEncoder().encode("123456789");
  Object.defineProperty(view, "length", { value: 8 });
  assert.equal(crc64Xz(view), 0x995d_c9bb_df19_39fan);
  let reads = 0;
  Object.defineProperty(view, Symbol.iterator, {
    get() {
      reads += 1;
      return () => [0xff].values();
    },
  });
  assert.equal(crc64Xz(view), 0xff00_0000_0000_0000n);
  assert.equal(reads, 1);
});
