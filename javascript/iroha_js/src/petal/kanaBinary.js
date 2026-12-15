// Bounded binary recovery using the first 32 Reed-Solomon syndromes of a glyph word.
import { gfExp, gfMul } from "./rs.js";

const PIVOTS = 224;
const MOVES = 384;
const GAP_LIMIT = 3072;
const SYNDROME_WORDS = 8;
const ROW_WORDS = SYNDROME_WORDS + Math.ceil(PIVOTS / 32);

/** Each column is the 256-bit syndrome of one bit in the unwhitened word. */
function syndromeColumns(length) {
  const columns = new Uint32Array(length * 8 * SYNDROME_WORDS);
  for (let pos = 0; pos < length; pos += 1) {
    for (let j = 0; j < 32; j += 1) {
      const root = gfExp((length - 1 - pos) * j);
      for (let bit = 0; bit < 8; bit += 1) {
        const offset = (8 * pos + bit) * SYNDROME_WORDS;
        columns[offset + (j >> 2)] |= gfMul(1 << bit, root) << (8 * (j & 3));
      }
    }
  }
  return columns;
}

function addSyndrome(row, columns, position, delta) {
  let rest = delta;
  while (rest) {
    const bit = 31 - Math.clz32(rest);
    const offset = (8 * position + bit) * SYNDROME_WORDS;
    for (let k = 0; k < SYNDROME_WORDS; k += 1) row[k] ^= columns[offset + k];
    rest ^= 1 << bit;
  }
}

function xorRow(row, other) {
  for (let k = 0; k < ROW_WORDS; k += 1) row[k] ^= other[k];
}

function matches(target, first, second) {
  for (let k = 0; k < SYNDROME_WORDS; k += 1) {
    if ((target[k] ^ first[k] ^ second[k]) !== 0) return false;
  }
  return true;
}

/** Reuse the table and elimination scratch only when optical recovery has failed. */
class GlyphSystem {
  constructor(length) {
    this.columns = syndromeColumns(length);
    this.hard = new Uint8Array(length);
    this.ranked = new Uint32Array(length * 2 * 15);
    this.span = new Uint16Array(length * 2);
    this.moves = new Uint16Array(MOVES);
    this.rows = Array.from({ length: MOVES }, () => new Uint32Array(ROW_WORDS));
    this.basis = new Array(256);
    this.occupied = new Uint32Array(SYNDROME_WORDS);
    this.target = new Uint32Array(ROW_WORDS);
    this.zero = new Uint32Array(ROW_WORDS);
  }

  /** Sort alternatives by gap, then tile and glyph. Keep independent deltas per tile. */
  rank(scores) {
    const { hard, ranked, span, moves } = this;
    hard.fill(0);
    let count = 0;
    for (let i = 0; i < span.length; i += 1) {
      const base = i * 16;
      let glyph = 0;
      for (let g = 1; g < 16; g += 1) {
        if (scores[base + g] > scores[base + glyph]) glyph = g;
      }
      hard[i >> 1] |= (i & 1) ? glyph : glyph << 4;
      for (let g = 0; g < 16; g += 1) {
        const gap = scores[base + glyph] - scores[base + g];
        if (g !== glyph && gap < GAP_LIMIT) ranked[count++] = (gap << 13) | (i << 4) | g;
      }
    }
    ranked.subarray(0, count).sort();
    span.fill(1); // Bit d means the previous moves already span XOR delta d.
    let used = 0;
    for (let k = 0; k < count && used < MOVES; k += 1) {
      const i = (ranked[k] & 8191) >> 4;
      const shift = (i & 1) ? 0 : 4;
      const delta = ((hard[i >> 1] >> shift) ^ ranked[k]) & 15;
      let previous = span[i];
      if (previous & (1 << delta)) continue;
      while (previous) {
        const bit = 31 - Math.clz32(previous);
        span[i] |= 1 << (bit ^ delta);
        previous ^= 1 << bit;
      }
      moves[used++] = ((i >> 1) << 8) | (delta << shift);
    }
    return used;
  }

  /** Syndrome and selection bits share each row so elimination also records the solution. */
  reduce(row, insert) {
    for (let k = SYNDROME_WORDS - 1; k >= 0; k -= 1) {
      const mask = insert ? -1 : this.occupied[k];
      while (row[k] & mask) {
        const bit = 31 - Math.clz32(row[k] & mask);
        const pivot = k * 32 + bit;
        const prior = this.basis[pivot];
        if (!prior) {
          this.occupied[k] |= 1 << bit;
          this.basis[pivot] = row;
          return true;
        }
        xorRow(row, prior);
      }
    }
    return false;
  }

  solve(scores, whitening) {
    const { basis, occupied, columns, moves, rows, hard, target, zero } = this;
    const count = this.rank(scores);
    basis.fill(null);
    occupied.fill(0);
    for (let j = 0; j < Math.min(count, PIVOTS); j += 1) {
      const row = rows[j];
      row.fill(0);
      addSyndrome(row, columns, moves[j] >> 8, moves[j] & 255);
      row[SYNDROME_WORDS + (j >> 5)] = 1 << (j & 31);
      if (!this.reduce(row, true)) return null; // Dependent columns.
    }
    target.fill(0);
    for (let p = 0; p < hard.length; p += 1) addSyndrome(target, columns, p, hard[p] ^ whitening[p]);
    this.reduce(target, false);
    if (matches(target, zero, zero)) return this.solution(count);

    // Try each single extra move before its pairs with earlier moves. Stop at the first match.
    for (let j = PIVOTS; j < count; j += 1) {
      const row = rows[j];
      row.fill(0);
      addSyndrome(row, columns, moves[j] >> 8, moves[j] & 255);
      this.reduce(row, false);
      for (let i = PIVOTS - 1; i < j; i += 1) {
        const other = i < PIVOTS ? zero : rows[i];
        if (matches(target, row, other)) {
          xorRow(target, row);
          xorRow(target, other);
          return this.solution(count, j, i);
        }
      }
    }
    return null;
  }

  solution(count, first = -1, second = -1) {
    const { moves, hard, target } = this;
    const word = hard.slice();
    for (let i = 0; i < count; i += 1) {
      const take = i < PIVOTS
        ? target[SYNDROME_WORDS + (i >> 5)] & (1 << (i & 31))
        : i === first || i === second;
      if (take) word[moves[i] >> 8] ^= moves[i] & 255;
    }
    let corrected = 0;
    for (let i = 0; i < hard.length; i += 1) {
      if (word[i] !== hard[i]) corrected += 1;
    }
    return { word, corrected };
  }
}

let system;

/** Propose a word. The caller must verify all parity bytes and the exact frame check. */
export function solveGlyphWord(scores, whitening) {
  system ??= new GlyphSystem(whitening.length);
  return system.solve(scores, whitening);
}
