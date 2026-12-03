// Browser verification of the empty-context Aigis-Sig2-SM3 suite.
// Parameters, encodings and sampler boundaries match crates/iroha_aigis.
import { sm3 } from "sm-crypto-v2";
import { concatBytes, hexToBytes } from "@noble/hashes/utils.js";

const N = 256;
const Q = 3_870_721;
const rows = 5;
const columns = 4;
const gamma1 = 131_072;
const gamma2 = 322_560;
const zBytes = columns * N * 18 / 8;
const hintLimit = 96;
const challengeOffset = zBytes + hintLimit + rows;

function mod(value) {
  const r = value % Q;
  return r < 0 ? r + Q : r;
}

// Products of two reduced coefficients fit exactly in a JavaScript Number.
const twiddles = new Int32Array(N);
for (let i = 0, power = 1; i < N; i++) {
  let reversed = 0;
  for (let bit = 0; bit < 8; bit++) reversed = (reversed << 1) | ((i >>> bit) & 1);
  twiddles[reversed] = power;
  power = mod(power * 19_602);
}

function transform(input, inverse = false) {
  const result = Int32Array.from(input);
  let k = inverse ? N : 1;
  for (let width = inverse ? 1 : N / 2; inverse ? width < N : width >= 1; width = inverse ? width * 2 : width / 2) {
    for (let block = 0; block < N; block += 2 * width) {
      const root = inverse ? -twiddles[--k] : twiddles[k++];
      for (let i = block; i < block + width; i++) {
        const x = result[i];
        const y = result[i + width];
        if (inverse) {
          result[i] = mod(x + y);
          result[i + width] = mod(root * (x - y));
        } else {
          const t = mod(root * y);
          result[i] = mod(x + t);
          result[i + width] = mod(x - t);
        }
      }
    }
  }
  return inverse ? result.map(x => mod(x * 3_855_601)) : result;
}

function expand(input, size) {
  const output = new Uint8Array(size);
  const prefix = new Uint8Array(4);
  const counter = new DataView(prefix.buffer);
  for (let offset = 0; offset < size; offset += 32) {
    counter.setUint32(0, offset / 32);
    const digest = hexToBytes(sm3(concatBytes(prefix, input)));
    output.set(digest.subarray(0, size - offset), offset);
  }
  return output;
}

function matrixPolynomial(seed, row, column) {
  const label = Uint8Array.of(row + 16 * column, 0);
  let bytes = expand(concatBytes(seed, label), 1008);
  let offset = 0;
  const poly = new Int32Array(N);
  for (let index = 0; index < N; index++) {
    if (index === 225 && bytes.length - offset < 258) {
      label[1] = 1;
      bytes = concatBytes(bytes, expand(concatBytes(seed, label), 168));
    }
    let value;
    do {
      if (offset + 3 > bytes.length) return null;
      value = bytes[offset] | (bytes[offset + 1] << 8) | ((bytes[offset + 2] & 63) << 16);
      offset += 3;
    } while (value >= Q);
    poly[index] = value;
  }
  return poly;
}

function parseSignature(signature) {
  const z = [];
  let bit = 0;
  for (let column = 0; column < columns; column++) {
    const poly = new Int32Array(N);
    for (let i = 0; i < N; i++, bit += 18) {
      const byte = bit >>> 3;
      const packed = signature[byte] | (signature[byte + 1] << 8) | (signature[byte + 2] << 16);
      poly[i] = gamma1 - 1 - ((packed >>> (bit % 8)) & 0x3ffff);
      if (Math.abs(poly[i]) >= gamma1 - 120) return null;
    }
    z.push(transform(poly));
  }
  const hints = [];
  let start = 0;
  for (let row = 0; row < rows; row++) {
    const end = signature[zBytes + hintLimit + row];
    if (end < start || end > hintLimit) return null;
    const poly = new Uint8Array(N);
    for (let i = start; i < end; i++) {
      if (i > start && signature[zBytes + i] <= signature[zBytes + i - 1]) return null;
      poly[signature[zBytes + i]] = 1;
    }
    hints.push(poly);
    start = end;
  }
  if (signature.subarray(zBytes + start, zBytes + hintLimit).some(x => x !== 0)) return null;
  const challenge = new Int32Array(N);
  let count = 0;
  for (let i = 0; i < N; i++) {
    if (signature[challengeOffset + (i >>> 3)] & (1 << (i % 8))) {
      const signs = signature[challengeOffset + 32 + (count >>> 3)];
      challenge[i] = (signs & (1 << (count % 8))) ? -1 : 1;
      count++;
    }
  }
  if (count !== 60 || (signature[signature.length - 1] & 0xf0)) return null;
  return { z, hints, challenge };
}

function sampleChallenge(input) {
  const challenge = new Int32Array(N);
  let page = 0;
  let bytes = expand(concatBytes(input, Uint8Array.of(page)), 136);
  const signs = bytes.slice(0, 8);
  let offset = 8;
  for (let i = N - 60; i < N; i++) {
    let position;
    do {
      if (offset === bytes.length) {
        if (++page > 255) return null;
        bytes = expand(concatBytes(input, Uint8Array.of(page)), 136);
        offset = 0;
      }
      position = bytes[offset++];
    } while (position > i);
    challenge[i] = challenge[position];
    const bit = i - (N - 60);
    challenge[position] = (signs[bit >>> 3] & (1 << (bit % 8))) ? -1 : 1;
  }
  return challenge;
}

export function verifyAigisSignature(signature, message, publicKey) {
  if (publicKey.length !== 1312 || signature.length !== 2445) return false;
  const rounded = publicKey.subarray(32);
  if (rounded.some(x => x > 236) || rounded.every(x => x === 0)) return false;
  const parsed = parseSignature(signature);
  if (!parsed) return false;
  const productChallenge = transform(parsed.challenge);
  const transcript = expand(concatBytes(expand(publicKey, 48), Uint8Array.of(0, 0), message), 48);
  const input = new Uint8Array(48 + rows * 96);
  input.set(transcript);
  for (let row = 0; row < rows; row++) {
    const t = transform(Int32Array.from(rounded.subarray(row * N, (row + 1) * N), x => x << 14));
    const product = t.map((x, i) => mod(-x * productChallenge[i]));
    for (let column = 0; column < columns; column++) {
      const a = matrixPolynomial(publicKey.subarray(0, 32), row, column);
      if (!a) return false;
      for (let i = 0; i < N; i++) product[i] = mod(product[i] + a[i] * parsed.z[column][i]);
    }
    const coefficients = transform(product, true);
    for (let i = 0; i < N; i++) {
      const value = coefficients[i];
      let high = Math.floor((value + gamma2 - 1) / (2 * gamma2));
      const low = high === 6 ? value - Q : value - high * 2 * gamma2;
      high %= 6;
      if (parsed.hints[row][i]) high = (high + (low > 0 ? 1 : 5)) % 6;
      const bit = i * 3;
      const index = 48 + row * 96 + (bit >>> 3);
      input[index] |= high << (bit % 8);
      if ((bit % 8) > 5) input[index + 1] |= high >>> (8 - (bit % 8));
    }
  }
  const expected = sampleChallenge(input);
  return expected !== null && expected.every((value, i) => value === parsed.challenge[i]);
}
