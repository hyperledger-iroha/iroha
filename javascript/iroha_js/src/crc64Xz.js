// Reflected CRC-64/XZ polynomial 0xc96c5795d7870f42, split at bit 32.
const POLY_HI = 0xc96c_5795;
const POLY_LO = 0xd787_0f42;
const typedArrayLength = Object.getOwnPropertyDescriptor(
  Object.getPrototypeOf(Uint8Array.prototype),
  "length",
).get;

const CRC64_XZ_TABLE = /* @__PURE__ */ (() => {
  // Slice k holds the contribution of one byte followed by k zero bytes.
  const low = new Uint32Array(8 * 256);
  const high = new Uint32Array(8 * 256);
  for (let byte = 0; byte < 256; byte += 1) {
    let lo = byte;
    let hi = 0;
    for (let i = byte; i < low.length; i += 256) {
      for (let bit = 0; bit < 8; bit += 1) {
        const odd = lo & 1;
        lo = (lo >>> 1) | (hi << 31);
        hi >>>= 1;
        if (odd) {
          lo ^= POLY_LO;
          hi ^= POLY_HI;
        }
      }
      low[i] = lo;
      high[i] = hi;
    }
  }
  return { low, high };
})();

/** Compute the canonical reflected CRC-64/XZ checksum used by Norito frames. */
export function crc64Xz(bytes) {
  const { low, high } = CRC64_XZ_TABLE;
  let lo = -1;
  let hi = -1;
  // The built-in iterator uses the actual view length, even if .length is shadowed.
  const length =
    ArrayBuffer.isView(bytes) &&
    bytes instanceof Uint8Array &&
    !Object.hasOwn(bytes, Symbol.iterator) &&
    bytes[Symbol.iterator] === Uint8Array.prototype.values
      ? typedArrayLength.call(bytes)
      : 0;
  if (length > 0) {
    // Slicing by eight consumes the low word first, independent of host endianness.
    let i = 0;
    for (; i + 8 <= length; i += 8) {
      const a = 0x700 | ((lo ^ bytes[i]) & 0xff);
      const b = 0x600 | (((lo >>> 8) ^ bytes[i + 1]) & 0xff);
      const c = 0x500 | (((lo >>> 16) ^ bytes[i + 2]) & 0xff);
      const d = 0x400 | ((lo >>> 24) ^ bytes[i + 3]);
      const e = 0x300 | ((hi ^ bytes[i + 4]) & 0xff);
      const f = 0x200 | (((hi >>> 8) ^ bytes[i + 5]) & 0xff);
      const g = 0x100 | (((hi >>> 16) ^ bytes[i + 6]) & 0xff);
      const h = (hi >>> 24) ^ bytes[i + 7];
      lo = low[a] ^ low[b] ^ low[c] ^ low[d] ^ low[e] ^ low[f] ^ low[g] ^ low[h];
      hi = high[a] ^ high[b] ^ high[c] ^ high[d] ^ high[e] ^ high[f] ^ high[g] ^ high[h];
    }
    for (; i < length; i += 1) {
      const index = (lo ^ bytes[i]) & 0xff;
      lo = low[index] ^ (lo >>> 8) ^ (hi << 24);
      hi = high[index] ^ (hi >>> 8);
    }
  } else {
    // Preserve arbitrary iterators and BigInt's coercion errors for non-integers.
    for (const value of bytes) {
      const byte = Number.isInteger(value) ? value : Number(BigInt(value) & 0xffn);
      const index = (lo ^ byte) & 0xff;
      lo = low[index] ^ (lo >>> 8) ^ (hi << 24);
      hi = high[index] ^ (hi >>> 8);
    }
  }
  return (BigInt(~hi >>> 0) << 32n) | BigInt(~lo >>> 0);
}
