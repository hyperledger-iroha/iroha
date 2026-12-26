// Bounded binary recovery using the first 32 Reed-Solomon syndromes of a glyph word.
import { gfExp, gfMul } from "./rs.js";

const PIVOTS = 230;
const MOVES = PIVOTS + 512;
const MATCH_LIMIT = 32;
const TRIPLE_LIMIT = 320;
// The optical window has the most pairs (13,776) across all four rankings.
const QUAD_PAIRS = (96 * 95) / 2 + 96 * (192 - 96);
const QUAD_K = 384;
const GAP_LIMIT = 6144;
const SYNDROME_WORDS = 8;
const ROW_WORDS = SYNDROME_WORDS + Math.ceil(PIVOTS / 32);
const ZERO = new Uint32Array(SYNDROME_WORDS);
const DEPENDENT = Symbol("dependent basis");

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

/** Folding is linear under XOR. A bucket hit must still match all 256 residual bits. */
function bucket(row) {
  let value = 0;
  for (let k = 0; k < SYNDROME_WORDS; k += 1) value ^= row[k];
  return (value ^ (value >>> 15) ^ (value >>> 30)) & 32767;
}

function matches(target, first = ZERO, second = ZERO, third = ZERO, fourth = ZERO) {
  for (let k = 0; k < SYNDROME_WORDS; k += 1) {
    if ((target[k] ^ first[k] ^ second[k] ^ third[k] ^ fourth[k]) !== 0) return false;
  }
  return true;
}

/** Rank a positive gap by how the same XOR move pairs other likely glyphs. */
function spatialGap(scores, base, best, glyph) {
  const score = scores[base + glyph];
  const peak = scores[base + best];
  const delta = best ^ glyph;
  let gain = 0;
  for (let k = 0; k < 16; k += 1) {
    const other = scores[base + k];
    if (other < score || k === best || k === glyph) continue;
    const mate = scores[base + (delta ^ k)];
    if (mate <= score) {
      const support = Math.max(0, 320 - (score - mate)) - Math.max(0, 320 - (peak - other));
      // Use the strongest pair, keeping the first glyph on an absolute tie.
      if (Math.abs(support) > Math.abs(gain)) gain = support;
    }
  }
  return Math.max(1, Math.min(GAP_LIMIT - 1, peak - score - Math.trunc(gain / 4)));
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
    this.selection = new Uint32Array(ROW_WORDS);
    this.heads = new Int16Array(32768);
    this.next = new Int16Array(MOVES);
    this.keys = new Uint16Array(MOVES);
    this.pairs = null;
  }

  /** Sort alternatives by gap, then tile and glyph. Keep independent deltas per tile. */
  rank(scores, ranking, context) {
    const { hard, ranked, span, moves } = this;
    hard.fill(0);
    let count = 0;
    for (let i = 0; i < span.length; i += 1) {
      const base = i * 16;
      let glyph = 0;
      let runner = -Infinity;
      for (let g = 1; g < 16; g += 1) {
        const value = scores[base + g];
        if (value > scores[base + glyph]) {
          runner = scores[base + glyph];
          glyph = g;
        } else if (value > runner) {
          runner = value;
        }
      }
      // In the optical ranking, only weak first choices need a polarity
      // adjustment. Both spill rules change the sort key only.
      const best = scores[base + glyph];
      let scale = 64;
      if (context && ranking === 0 && best > runner && best - runner < 1024) {
        const tile = context(i);
        if (tile) scale = tile.light ? 61 : 67;
      } else if (context && ranking === 3 && best < 6144) {
        const tile = context(i);
        if (tile && best < 4096 && tile.mask === (tile.light ? 15 : 0)) {
          let positive = 0;
          for (let g = 0; g < 16; g += 1) if (scores[base + g] > 0) positive += 1;
          if (positive >= 12) scale = 40;
        }
        const margin = best - runner;
        if (scale === 64 && tile && (tile.mask & 3) === 3 && margin >= 1024 && margin < 1536) {
          // Between two light tiles, a weak peak can hide two nearly tied alternatives.
          let close = 0;
          for (let g = 0; g < 16; g += 1) if (scores[base + g] > runner - 32) close += 1;
          if (close >= 3) scale = 48;
        }
      }
      hard[i >> 1] |= (i & 1) ? glyph : glyph << 4;
      for (let g = 0; g < 16; g += 1) {
        const gap = best - scores[base + g];
        if (g === glyph || gap >= GAP_LIMIT) continue;
        // Preserve exact ties and eligibility. Only the sort key changes.
        const key = ranking === 2 && gap
          ? spatialGap(scores, base, glyph, g)
          : Math.min(GAP_LIMIT - 1, (gap * scale + 32) >> 6);
        ranked[count++] = (key << 13) | (i << 4) | g;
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

  /** Offer the first short match alone, or exact triples then quadruples in rank order. */
  *solve(scores, whitening, ranking, context) {
    const { basis, occupied, columns, moves, rows, hard, target, heads, next, keys } = this;
    const count = this.rank(scores, ranking, context);
    basis.fill(null);
    occupied.fill(0);
    for (let j = 0; j < Math.min(count, PIVOTS); j += 1) {
      const row = rows[j];
      row.fill(0);
      addSyndrome(row, columns, moves[j] >> 8, moves[j] & 255);
      row[SYNDROME_WORDS + (j >> 5)] = 1 << (j & 31);
      if (!this.reduce(row, true)) {
        yield DEPENDENT;
        return;
      }
    }
    target.fill(0);
    for (let p = 0; p < hard.length; p += 1) addSyndrome(target, columns, p, hard[p] ^ whitening[p]);
    this.reduce(target, false);
    if (matches(target)) {
      yield this.solution(count);
      return;
    }

    // Try each single before its pairs with earlier moves. The forward insertion
    // puts the smallest matching index last in each chain.
    const wanted = bucket(target);
    heads.fill(-1);
    for (let j = PIVOTS; j < count; j += 1) {
      const row = rows[j];
      row.fill(0);
      addSyndrome(row, columns, moves[j] >> 8, moves[j] & 255);
      this.reduce(row, false);
      if (matches(target, row)) {
        yield this.solution(count, j);
        return;
      }
      const key = bucket(row);
      let pair = -1;
      for (let i = heads[wanted ^ key]; i >= 0; i = next[i]) {
        if (matches(target, row, rows[i])) pair = i;
      }
      if (pair >= 0) {
        yield this.solution(count, pair, j);
        return;
      }
      keys[j] = key;
      next[j] = heads[key];
      heads[key] = j;
    }

    // Rebuild chains in ascending order so each (j, i) visits all matching k > j in order.
    heads.fill(-1);
    for (let k = count - 1; k >= PIVOTS; k -= 1) {
      next[k] = heads[keys[k]];
      heads[keys[k]] = k;
    }
    for (let j = PIVOTS + 1; j < Math.min(count, PIVOTS + TRIPLE_LIMIT); j += 1) {
      const need = wanted ^ keys[j];
      for (let i = PIVOTS; i < j; i += 1) {
        for (let k = heads[need ^ keys[i]]; k >= 0; k = next[k]) {
          if (k > j && matches(target, rows[i], rows[j], rows[k])) {
            yield this.solution(count, i, j, k);
          }
        }
      }
    }
    yield* this.quad(count, wanted, ranking);
  }

  /** Each pair joins the index as soon as j < k. Newest first gives descending
   * (j, i) for fixed (k, l), even when unrelated pairs share a bucket. */
  *quad(count, wanted, ranking) {
    if (count < PIVOTS + 4) return;
    this.pairs ??= new Int16Array(QUAD_PAIRS);
    // Triple links are no longer needed. Reuse them for the start of each
    // compact row of pairs, indexed by the zero-based extra move j.
    const { rows, target, heads, pairs, keys, next: offsets } = this;
    heads.fill(-1);
    let size = 0;
    for (let k = PIVOTS + 2; k < Math.min(count - 1, PIVOTS + QUAD_K); k += 1) {
      const j = k - PIVOTS - 1;
      let start = 0;
      let end = 0;
      if (ranking === 0) {
        if (j < 192) end = Math.min(j, 96);
      } else if (ranking === 2) {
        if (j < 160) end = Math.min(j, 104);
        else if (j < 192) end = 16;
        else if (j < 256) {
          start = 192;
          end = j;
        }
      } else if (ranking === 3) {
        if (j < 152) end = Math.min(j, 128);
        else if (j < 176) end = 80;
        else if (j < 192) end = 40;
      } else if (j < 192) {
        end = j < 160 ? Math.min(j, 128) : 48;
      }
      offsets[j] = size - start;
      for (let i = start; i < end; i += 1) {
        const key = keys[PIVOTS + i] ^ keys[PIVOTS + j];
        pairs[size++] = heads[key];
        heads[key] = (j << 8) | i;
      }
      const need = wanted ^ keys[k];
      for (let last = k + 1; last < count; last += 1) {
        // High j values set the sign bit. Only -1 is empty because i < j
        // rules out the packed pair (255, 255).
        let link = heads[need ^ keys[last]];
        while (link !== -1) {
          const first = link & 255;
          const second = (link >>> 8) & 255;
          if (matches(target, rows[PIVOTS + first], rows[PIVOTS + second], rows[k], rows[last])) {
            yield this.solution(count, PIVOTS + first, PIVOTS + second, k, last);
          }
          link = pairs[offsets[second] + first];
        }
      }
    }
  }

  solution(count, ...extras) {
    const { moves, hard, target, rows, selection } = this;
    const word = hard.slice();
    // Keep the reduced target intact while later matches reuse the same basis.
    selection.set(target);
    for (const index of extras) {
      xorRow(selection, rows[index]);
      word[moves[index] >> 8] ^= moves[index] & 255;
    }
    for (let i = 0; i < Math.min(count, PIVOTS); i += 1) {
      if (selection[SYNDROME_WORDS + (i >> 5)] & (1 << (i & 31))) {
        word[moves[i] >> 8] ^= moves[i] & 255;
      }
    }
    let corrected = 0;
    for (let i = 0; i < hard.length; i += 1) {
      if (word[i] !== hard[i]) corrected += 1;
    }
    return { word, corrected };
  }
}

let system;

/** Measure each changed nibble against the hard choice in this same ranking. */
function plausible(scores, hard, word) {
  let penalty = 0;
  for (let i = 0; i < word.length; i += 1) {
    if (hard[i] === word[i]) continue;
    const high = i * 32;
    const low = high + 16;
    penalty += scores[high + (hard[i] >> 4)] - scores[high + (word[i] >> 4)];
    penalty += scores[low + (hard[i] & 15)] - scores[low + (word[i] & 15)];
    if (penalty >= 65536) return false;
  }
  return true;
}

/** Bound the matches per ranking before the caller verifies one selected word. */
export function solveGlyphWord(scores, whitening, recalibrate, adjust, neighbours, context) {
  system ??= new GlyphSystem(whitening.length);
  let saved = null;
  for (const [index, retry] of [null, recalibrate, adjust, neighbours].entries()) {
    if (retry === undefined) break;
    const ranked = retry ? retry() : scores;
    let remaining = MATCH_LIMIT;
    for (const candidate of system.solve(ranked, whitening, index, context)) {
      if (candidate === DEPENDENT) return saved;
      if (plausible(ranked, system.hard, candidate.word)) return candidate;
      saved ??= candidate;
      remaining -= 1;
      if (!remaining) break;
    }
  }
  return saved;
}
