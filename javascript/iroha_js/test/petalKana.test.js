// Petal Stream format 6: the katakana bands of the card.
//
// Ports of the reference `glyphs`, `kana` and card `layout` unit tests and of the renderer's tile
// test, the band reader on clean cards, and the reader's intermediates on the golden captures.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { inflateSync } from "node:zlib";

import {
  PETAL_GLYPHS,
  PETAL_KANA,
  PETAL_LAYOUT,
  PETAL_PALETTE,
  PetalError,
  PetalFrameCells,
  PetalLuma,
  PetalReedSolomon,
  PetalStreamEncoder,
  PetalXorshift32,
  crc32c,
  decodeKanaLaneCounted,
  decodePetalFrame,
  encodeKanaLane,
  glyphStrokes,
  isGlyphInked,
  kanaCheck,
  kanaData,
  kanaDataTiles,
  kanaFirstId,
  kanaInked,
  kanaInside,
  kanaPacket,
  kanaPilotTiles,
  kanaTemplateProbe,
  kanaTileAt,
  kanaTiles,
  kanaWhitening,
  observeBand,
  petalDrawList,
  readKana,
  renderPetalFrame,
  trackPetalFrame,
  turnFirstId,
} from "../src/petal.js";
import {
  blurredGlyph,
  blurredTemplate,
  neighbourBias,
  neighbourMasks,
  recoverBinaryGlyphs,
  recoverPolarity,
} from "../src/petal/kana.js";
import { renderPetalSquare } from "../src/petal/render.js";

const hex = (bytes) => Buffer.from(bytes).toString("hex");
const LANES = PETAL_KANA.lanes;
const GRID = PETAL_KANA.grid;

function payload(len, seed) {
  const rng = new PetalXorshift32(seed);
  return Uint8Array.from({ length: len }, () => rng.nextByte());
}

function lumaOf(image) {
  return PetalLuma.fromRgba(image.width, image.height, image.data);
}

function ones(bytes) {
  let count = 0;
  for (const byte of bytes) for (let bit = 0; bit < 8; bit += 1) count += (byte >> bit) & 1;
  return count;
}

/** Cells whose dots and petals come from a fixed stream frame: the render tests' frame. */
function renderCells() {
  return new PetalStreamEncoder(payload(700, 2), 2).cells(4);
}

// ---------------------------------------------------------------- glyphs

/** Inked share of every cell of an 8 x 8 grid over the design square. */
function coverage(glyph) {
  const cell = PETAL_GLYPHS.grid / 8;
  return Array.from({ length: 64 }, (_, index) => {
    const u = index % 8;
    const v = Math.floor(index / 8);
    let inked = 0;
    for (let sy = 0; sy < 8; sy += 1) {
      for (let sx = 0; sx < 8; sx += 1) {
        if (isGlyphInked(glyph, (u + (sx + 0.5) / 8) * cell, (v + (sy + 0.5) / 8) * cell)) inked += 1;
      }
    }
    return inked / 64;
  });
}

test("every glyph has ink inside the design grid", () => {
  assert.equal(PETAL_GLYPHS.chars, "イロハニヘトワカレムノケアヒスン");
  assert.deepEqual([PETAL_GLYPHS.count, PETAL_GLYPHS.grid, PETAL_GLYPHS.strokeWidth], [16, 32, 6.5]);
  for (let glyph = 0; glyph < PETAL_GLYPHS.count; glyph += 1) {
    assert.ok(coverage(glyph).reduce((sum, value) => sum + value, 0) > 6, `glyph ${glyph}`);
    const strokes = glyphStrokes(glyph);
    assert.deepEqual(strokes, PETAL_GLYPHS.strokes[glyph]);
    for (const stroke of strokes) {
      assert.ok(stroke.length >= 2);
      for (const [x, y] of stroke) assert.ok(x >= 2 && x <= 30 && y >= 2 && y <= 30);
    }
  }
  // a point is inked within half a stroke width of a segment: イ's first stroke runs (22, 4)-(8, 18)
  assert.ok(isGlyphInked(0, 15, 11) && isGlyphInked(0, 22 + 3.25, 4) && !isGlyphInked(0, 22 + 3.26, 4));
  assert.ok(!isGlyphInked(1, 16, 16), "ロ is hollow");
  assert.throws(() => isGlyphInked(16, 0, 0), RangeError);
  assert.throws(() => glyphStrokes(-1), TypeError);
  assert.throws(() => isGlyphInked(0, "1", 0), TypeError);
});

test("glyphs are pairwise distinct under blur", () => {
  // zero-mean cosine distance of the coarse coverage must stay well apart
  const feature = (glyph) => {
    const values = coverage(glyph);
    const mean = values.reduce((sum, value) => sum + value, 0) / values.length;
    const centred = values.map((value) => value - mean);
    const norm = Math.sqrt(centred.reduce((sum, value) => sum + value * value, 0));
    return centred.map((value) => value / norm);
  };
  const features = Array.from({ length: 16 }, (_, glyph) => feature(glyph));
  for (let a = 0; a < 16; a += 1) {
    for (let b = a + 1; b < 16; b += 1) {
      const dot = features[a].reduce((sum, value, index) => sum + value * features[b][index], 0);
      assert.ok(1 - dot > 0.2, `glyphs ${a} and ${b}: ${1 - dot}`);
    }
  }
});

// ---------------------------------------------------------------- the card

test("the card holds 306 tiles per band and eight pilots each", () => {
  assert.deepEqual([PETAL_LAYOUT.kanaBandHeight, PETAL_LAYOUT.cardHeight, PETAL_LAYOUT.squareTop], [322, 1668, 322]);
  const tiles = kanaTiles();
  assert.equal(tiles.length, PETAL_LAYOUT.kanaTileCount);
  for (let band = 0; band < 2; band += 1) {
    const inBand = tiles.filter((tile) => tile.band === band);
    assert.equal(inBand.length, 306, `band ${band}`);
    assert.equal(inBand.filter((tile) => tile.pilot !== null).length, PETAL_LAYOUT.kanaPilots);
    assert.equal(kanaDataTiles(band).length, 306 - PETAL_LAYOUT.kanaPilots);
    kanaPilotTiles(band).forEach((tile, pilot) => {
      assert.equal(tiles[tile].pilot, pilot);
      assert.deepEqual([tiles[tile].row, tiles[tile].column], PETAL_LAYOUT.kanaPilotCells[band][pilot]);
    });
    // the data tiles are the band's other tiles, in reading order
    const data = kanaDataTiles(band);
    assert.deepEqual(data, tiles.flatMap((tile, index) => (tile.band === band && tile.pilot === null ? [index] : [])));
  }
  // the bands mirror each other about the square's middle
  for (const tile of tiles.filter((candidate) => candidate.band === 0)) {
    const mirror = tiles.find((t) => t.band === 1 && t.column === tile.column && t.row === 9 - tile.row);
    assert.ok(mirror !== undefined, "mirrored tile");
    assert.ok(Math.abs(mirror.y + 25 - 1024 + tile.y) < 1e-9);
    assert.equal(mirror.pilot, tile.pilot);
  }
  // no tile centre comes within the clearance of a finder centre
  for (const tile of tiles) {
    for (const [fx, fy] of PETAL_LAYOUT.finderCenters) {
      assert.ok(Math.hypot(tile.x + 12.5 - fx, tile.y + 12.5 - fy) >= PETAL_LAYOUT.kanaFinderClearance);
    }
  }
  // every tile centre maps back to its tile, and the square and the gutters hold none
  tiles.forEach((tile, index) => {
    assert.deepEqual(kanaTileAt(tile.x + 12.5, tile.y + 12.5), [index, 12.5, 12.5]);
  });
  assert.equal(kanaTileAt(512, 512), null);
  assert.equal(kanaTileAt(tiles[0].x - 1, tiles[0].y), null);
  assert.equal(kanaTileAt(Number.NaN, -100), null);
  assert.equal(kanaTileAt(512, -320), null, "above the lattice");
  // row 9 of band 0 has no tiles in columns 0 to 7, the cells too close to the top-left finder
  assert.equal(kanaTileAt(6.5 + 29 * 3 + 12.5, -312 + 29 * 9 + 12.5), null, "a cell too close to a finder");
  assert.deepEqual(
    tiles.filter((tile) => tile.band === 0 && tile.row === 9).map((tile) => tile.column).slice(0, 2),
    [8, 9],
  );
  assert.deepEqual([tiles[0].x, tiles[0].y, tiles[tiles.length - 1].y], [6.5, -312, 1050 + 29 * 9]);
  assert.throws(() => kanaDataTiles(2), RangeError);
  assert.throws(() => kanaTileAt("1", 0), TypeError);
});

test("a tile is a rounded square and a glyph inks inside its box", () => {
  assert.ok(kanaInside(0, 12.5) && kanaInside(12.5, 25) && kanaInside(3, 0));
  assert.ok(!kanaInside(0, 0) && !kanaInside(25, 25) && !kanaInside(-0.1, 12) && !kanaInside(12, Number.NaN));
  // the corner arc: within 3 of (3, 3)
  assert.ok(kanaInside(3 - 3 * Math.SQRT1_2 + 1e-9, 3 - 3 * Math.SQRT1_2 + 1e-9) && !kanaInside(0.5, 0.5));
  // the glyph box is the tile inset by 1: design point ((u - 1) * 32 / 23, (v - 1) * 32 / 23)
  for (let glyph = 0; glyph < 16; glyph += 1) {
    for (const [u, v] of [
      [4, 4],
      [12.5, 12.5],
      [20, 9],
    ]) {
      assert.equal(kanaInked(glyph, u, v), isGlyphInked(glyph, ((u - 1) * 32) / 23, ((v - 1) * 32) / 23));
    }
  }
  assert.throws(() => kanaInked(16, 1, 1), RangeError);
});

test("every glyph stroke lies inside its rounded tile", () => {
  // what lets a canvas stroke the glyphs without clipping them to the tile
  for (let glyph = 0; glyph < 16; glyph += 1) {
    for (let u = -1; u <= 26; u += 0.25) {
      for (let v = -1; v <= 26; v += 0.25) {
        if (isGlyphInked(glyph, ((u - 1) * 32) / 23, ((v - 1) * 32) / 23)) {
          assert.ok(kanaInside(u, v), `glyph ${glyph} inked outside its tile at (${u}, ${v})`);
        }
      }
    }
  }
  const list = petalDrawList(new PetalFrameCells());
  assert.equal(list.tile.strokeWidth, (PETAL_GLYPHS.strokeWidth * 23) / 32);
  assert.equal(list.tile.glyphs[0][0][0][0], 1 + (22 * 23) / 32);
});

// ---------------------------------------------------------------- kana lanes

test("kana lane sizes and ids are consistent", () => {
  assert.deepEqual([PETAL_KANA.glyph.wordLen, PETAL_KANA.polarity.wordLen], [149, 37]);
  assert.equal(kanaTiles().length, 612);
  assert.equal(kanaDataTiles(0).length, PETAL_KANA.dataTiles);
  const ids = new Set();
  for (const frame of [0, 1, 65535]) {
    LANES.forEach((lane, index) => {
      const atoms = index % 2 === 0 ? PETAL_KANA.polarity.atoms : PETAL_KANA.glyph.atoms;
      for (let k = 0; k < atoms; k += 1) {
        const id = kanaFirstId(frame, lane) + k;
        assert.ok(!ids.has(id), `${lane} frame ${frame} atom ${k}`);
        ids.add(id);
      }
    });
  }
  // above every turn atom id and below the u32 limit
  assert.ok(kanaFirstId(0, "K0") >= turnFirstId(65535, 3) + 4);
  assert.ok(kanaFirstId(65535, "P1") < 2 ** 32 - 1 - 16);
  assert.deepEqual(
    LANES.map((lane) => kanaFirstId(1, lane)),
    [2 ** 31 + 2 ** 20 + 16 + 7, 2 ** 31 + 2 ** 20 + 16, 2 ** 31 + 2 ** 20 + 16 + 8 + 7, 2 ** 31 + 2 ** 20 + 16 + 8],
  );
  // the frame counter wraps
  assert.equal(kanaFirstId(65536 + 7, "K1"), kanaFirstId(7, "K1"));
  // the check covers the tag, the frame (big-endian), the lane's code (0x10 | band << 1 | kind) and the atoms
  const atoms = Uint8Array.from({ length: 16 }, (_, i) => i * 3);
  LANES.forEach((lane, index) => {
    const code = 0x10 | ((index >> 1) << 1) | (index & 1);
    assert.equal(kanaCheck({ tag: 0x5a, frame: 0x0102 }, lane, atoms), crc32c([0x5a, 0x01, 0x02, code, ...atoms]), lane);
  });
  assert.throws(() => kanaFirstId(0, "P2"), TypeError);
  assert.throws(() => kanaFirstId(0.5, "P0"), TypeError);
  assert.throws(() => kanaCheck({ tag: 256, frame: 0 }, "P0", atoms), TypeError);
});

test("binary recovery fills missing nibbles and requires all parity roots and the exact frame", () => {
  const header = { tag: 42, frame: 900 };
  const data = kanaData(header, "K1", new Uint8Array(112).fill(0xa3));
  const word = encodeKanaLane("K1", data);
  function hardScores() {
    const scores = new Int32Array(word.length * 32).fill(-6144);
    word.forEach((byte, i) => {
      scores[i * 32 + (byte >> 4)] = 0;
      scores[i * 32 + 16 + (byte & 15)] = 0;
    });
    return scores;
  }
  const scores = hardScores();
  for (let i = 0; i < 25; i += 1) scores.fill(0, i * 32, i * 32 + 16);
  const corrected = word.slice(0, 25).filter((byte) => byte >= 16).length;
  assert.deepEqual(recoverBinaryGlyphs(1, header, scores), { data, corrected, erasures: 0, header });
  assert.equal(recoverBinaryGlyphs(1, { ...header, frame: 901 }, scores, assert.fail), null);
  assert.equal(recoverBinaryGlyphs(1, { ...header, tag: 43 }, scores), null);
  assert.equal(recoverBinaryGlyphs(0, header, scores), null);
  // The right first glyph is outside the gap limit. With one retry supplied,
  // the search starts over once and counts changes from the new hard word.
  const wrong = hardScores();
  const first = word[0] >> 4;
  wrong[first] = -6144;
  wrong[first ^ 1] = 0;
  assert.deepEqual(recoverBinaryGlyphs(1, header, wrong, hardScores), {
    data, corrected: 0, erasures: 0, header,
  });
  let retries = 0;
  assert.equal(recoverBinaryGlyphs(1, header, wrong, () => {
    retries += 1;
    return wrong;
  }), null);
  assert.equal(retries, 1);

  // A 65535 penalty ends the search. At 65536, keep the first match in
  // reserve while later rankings can offer a less costly match.
  function costly(count, discount = 0) {
    const values = hardScores();
    for (let i = 0; i < count; i += 1) {
      const glyph = word[i] >> 4;
      values[i * 32 + glyph] = -4096;
      values[i * 32 + (glyph ^ 1)] = 0;
    }
    values[first] += discount;
    return values;
  }
  const reserved = costly(16);
  const fallback = { data, corrected: 16, erasures: 0, header };
  assert.deepEqual(recoverBinaryGlyphs(1, header, costly(16, 1), assert.fail), fallback);
  assert.deepEqual(recoverBinaryGlyphs(1, header, reserved, () => costly(17), () => wrong), fallback);
  assert.deepEqual(recoverBinaryGlyphs(1, header, reserved, () => wrong, hardScores), {
    data, corrected: 0, erasures: 0, header,
  });

  // The 32-root codeword makes these competing nibble changes dependent.
  // Neither that ambiguity nor a failure at root 33 may retry the search.
  const dependent = hardScores();
  new PetalReedSolomon(32).encode([1]).forEach((delta, i) => {
    const p = data.length + i;
    word[p] ^= delta;
    if (delta >> 4) dependent[32 * p + (word[p] >> 4)] = -1;
    if (delta & 15) dependent[32 * p + 16 + (word[p] & 15)] = -1;
  });
  assert.equal(recoverBinaryGlyphs(1, header, dependent, assert.fail), null);
  assert.equal(recoverBinaryGlyphs(1, header, hardScores(), assert.fail), null);
  assert.deepEqual(recoverBinaryGlyphs(1, header, reserved, () => dependent, assert.fail), fallback);
  // Once the preferred word fails verification, the reserved word cannot be tried.
  assert.equal(recoverBinaryGlyphs(1, header, reserved, hardScores, assert.fail), null);
});

test("each ranking stops after 742 moves", () => {
  const header = { tag: 4, frame: 0 };
  const data = kanaData(header, "K0", new Uint8Array(112));
  const word = encodeKanaLane("K0", data);
  // One wrong bit, with eligible moves ordered by tile then bit.
  function ranked(error, allowMoves = true) {
    const scores = new Int32Array(word.length * 32).fill(-6144);
    for (let i = 0; i < word.length * 2; i += 1) {
      let best = (word[i >> 1] >> (i & 1 ? 0 : 4)) & 15;
      if (i === (error >> 2)) best ^= 1 << (error & 3);
      scores[16 * i + best] = 0;
      if (!allowMoves) continue;
      for (let bit = 0; bit < 4; bit += 1) {
        scores[16 * i + (best ^ (1 << bit))] = -(4 * i + bit + 1);
      }
    }
    return scores;
  }
  const miss = () => ranked(0, false);
  const expected = { data, header, corrected: 1, erasures: 0 };
  assert.deepEqual(recoverBinaryGlyphs(0, header, ranked(741), assert.fail), expected);
  assert.deepEqual(recoverBinaryGlyphs(0, header, miss(), miss, miss, () => ranked(741)), expected);
  assert.equal(recoverBinaryGlyphs(0, header, ranked(742)), null);
  assert.equal(recoverBinaryGlyphs(0, header, miss(), miss, miss, () => ranked(742)), null);

  // Fill the list ahead of the true glyph at gap 500. Two XOR pairs give
  // equal and opposite support (+319 and -319). The lower glyph wins the tie,
  // so only the spatial pass can move the true glyph to gap 421.
  const target = 186;
  const scores = ranked(target * 4, false);
  for (let bit = 0; bit < 741; bit += 1) {
    const tile = bit >> 2;
    const best = (word[tile >> 1] >> (tile & 1 ? 0 : 4)) & 15;
    scores[16 * tile + (best ^ (1 << (bit & 3)))] = -422;
  }
  const row = scores.subarray(16 * target, 16 * (target + 1));
  const best = row.indexOf(0);
  const [lower, higher] = [best ^ 2, best ^ 4].sort((a, b) => a - b);
  row[best ^ 1] = -500;
  row[lower] = -400;
  row[lower ^ 1] = -501;
  row[higher] = -1;
  const original = scores.slice();
  assert.equal(recoverBinaryGlyphs(0, header, scores, () => scores, miss, () => scores), null);
  assert.deepEqual(recoverBinaryGlyphs(0, header, miss(), miss, () => scores, assert.fail), expected);
  assert.deepEqual(scores, original);
});

test("confidence weights use only the intended ranking", () => {
  const header = { tag: 4, frame: 0 };
  const data = kanaData(header, "K0", new Uint8Array(112));
  const word = encodeKanaLane("K0", data);
  const glyphs = Array.from(word).flatMap((v) => [v >> 4, v & 15]);
  const target = glyphs.length - 1;
  glyphs[target] ^= 1;
  const missing = new Int32Array(glyphs.length * 16).fill(-6144);
  glyphs.forEach((best, i) => { missing[16 * i + best] = 0; });
  function read(light, mask, gap, peak = 0, { positive = 0, spread = null, cutoff = 1000 } = {}) {
    // Fill the move list at the cutoff ahead of one wrong final tile.
    const scores = missing.slice();
    glyphs.forEach((best, i) => {
      for (let bit = 0; bit < 4; bit += 1) scores[16 * i + (best ^ (1 << bit))] = -cutoff;
    });
    const row = scores.subarray(16 * target).fill(-6144);
    const best = glyphs[target];
    row[best] = peak;
    row[best ^ 1] = peak - gap;
    for (let delta = 2; delta < positive; delta += 1) row[best ^ delta] = 1;
    if (spread !== null) row[best ^ 2] = peak - gap - spread;
    const context = (i) => i === target ? { light, mask } : null;
    if (peak) {
      return recoverBinaryGlyphs(0, header, missing, () => missing, () => missing, () => scores, context);
    }
    return recoverBinaryGlyphs(0, header, scores, undefined, undefined, undefined, context);
  }

  const expected = { data, header, corrected: 1, erasures: 0 };
  assert.deepEqual(read(true, 15, 1023), expected);
  assert.equal(read(true, 15, 1024), null);
  assert.equal(read(false, 0, 999), null);
  for (const [light, mask] of [[true, 15], [false, 0]]) {
    assert.deepEqual(read(light, mask, 1200, 4095, { positive: 12 }), expected);
    assert.equal(read(light, mask ^ 1, 1200, 4095, { positive: 12 }), null);
    assert.equal(read(light, mask, 1200, 4096, { positive: 12 }), null);
    assert.equal(read(light, mask, 1200, 4095, { positive: 11 }), null);
  }
  // Two light horizontal neighbours can promote nearly tied alternatives.
  // A gap of 1332 scales to 999, while 1333 ties the earlier moves at 1000.
  assert.deepEqual(read(false, 3, 1024, 6143, { spread: 31 }), expected);
  assert.equal(read(false, 3, 1024, 6143, { spread: 32 }), null);
  assert.equal(read(false, 3, 1023, 6143, { spread: 31 }), null);
  assert.equal(read(false, 3, 1024, 6144, { spread: 31 }), null);
  for (const mask of [1, 2]) assert.equal(read(false, mask, 1024, 6143, { spread: 31 }), null);
  assert.deepEqual(read(true, 7, 1332, 5000, { spread: 0 }), expected);
  assert.equal(read(true, 7, 1333, 5000, { spread: 0 }), null);
  assert.deepEqual(read(false, 3, 1535, 5000, { spread: 0, cutoff: 1200 }), expected);
  assert.equal(read(false, 3, 1536, 5000, { spread: 0, cutoff: 1200 }), null);
  // Both rules apply here. Only the stronger flat-tile adjustment fits.
  assert.deepEqual(read(true, 15, 1400, 4095, { positive: 12, spread: 31 }), expected);
});

test("binary ties follow rank order until one word is plausible", () => {
  const header = { tag: 4, frame: 0 };
  const data = kanaData(header, "K0", new Uint8Array(112));
  const word = encodeKanaLane("K0", data);
  // Permute the bit positions so each single-bit change has a distinct rank.
  function recover(ranks, stride, scale, unrankedGap = 743, repeat = false) {
    const bit = (rank) => (rank * stride) % (word.length * 8);
    const glyphs = Array.from(word).flatMap((v) => [v >> 4, v & 15]);
    for (const rank of ranks) {
      const b = bit(rank);
      glyphs[b >> 2] ^= 1 << (b & 3);
    }
    const scores = new Int32Array(glyphs.length * 16).fill(8192 - unrankedGap * scale);
    glyphs.forEach((glyph, i) => { scores[i * 16 + glyph] = 8192; });
    for (let rank = 0; rank < 230 + 512; rank += 1) {
      const b = bit(rank);
      const i = b >> 2;
      scores[16 * i + (glyphs[i] ^ (1 << (b & 3)))] = 8192 - (rank + 1) * scale;
    }
    return recoverBinaryGlyphs(0, header, scores, repeat ? () => scores : undefined);
  }
  // These pairs have the same residual. After the preferred word fails its
  // independent checks, trying the other pair would incorrectly yield a pass.
  assert.deepEqual(recover([261, 402, 403, 735], 429, 1, 8192), { data, corrected: 4, erasures: 0, header });
  assert.equal(recover([288, 383, 403, 735], 429, 1, 8192), null);

  // Tied triples, tied pairs within a quadruple and a triple before a quadruple.
  // Scaling all score gaps disqualifies the first solution
  // when the second one is the true word, without changing the move order.
  for (const [stride, first, second] of [
    [37, [3, 9, 418], [1, 10, 290]],
    [3, [27, 100, 102, 511], [30, 34, 102, 511]],
    [37, [0, 319, 511], [1, 72, 78, 376]],
  ]) {
    const a = first.map((i) => 230 + i);
    const b = second.map((i) => 230 + i);
    assert.deepEqual(recover(a, stride, 1), { data, corrected: a.length, erasures: 0, header });
    assert.equal(recover(b, stride, 1), null);
    assert.deepEqual(recover(b, stride, 8), { data, corrected: b.length, erasures: 0, header });
  }

  // The true word is the 32nd exact match in the first case and the 33rd in the second.
  const last = [40, 116, 251, 435].map((i) => 230 + i);
  const outside = [64, 114, 263, 490].map((i) => 230 + i);
  assert.deepEqual(recover(last, 3, 8), { data, corrected: 4, erasures: 0, header });
  assert.equal(recover(outside, 3, 8), null);
  // With the same scores the second ranking reaches that word at match 32.
  // Its own 33rd match remains outside the per-ranking budget.
  assert.deepEqual(recover(outside, 3, 8, 743, true), { data, corrected: 4, erasures: 0, header });
  const beyond = [126, 127, 268, 333].map((i) => 230 + i);
  assert.equal(recover(beyond, 3, 8, 743, true), null);
});

test("each ranking joins only the intended quadruple pairs", () => {
  const header = { tag: 4, frame: 0 };
  const data = kanaData(header, "K0", new Uint8Array(112));
  const word = encodeKanaLane("K0", data);
  // Hold the last two extras at their limits. All gaps stay at least 320
  // apart from the best and excluded glyphs so spatial scoring keeps the order.
  function read(ranking, i, j) {
    const bit = (rank) => (rank * 37) % (8 * word.length);
    const glyphs = Array.from(word).flatMap((v) => [v >> 4, v & 15]);
    for (const extra of [i, j, 383, 511]) {
      const b = bit(230 + extra);
      glyphs[b >> 2] ^= 1 << (b & 3);
    }
    const missing = new Int32Array(glyphs.length * 16).fill(-6144);
    glyphs.forEach((g, tile) => { missing[16 * tile + g] = 0; });
    const scores = missing.slice();
    for (let rank = 0; rank < 742; rank += 1) {
      const b = bit(rank);
      const tile = b >> 2;
      scores[16 * tile + (glyphs[tile] ^ (1 << (b & 3)))] = -320 - 7 * rank;
    }
    const passes = [...Array(ranking).fill(() => missing), () => scores];
    return recoverBinaryGlyphs(0, header, passes[0](), ...passes.slice(1));
  }
  const expected = { data, header, corrected: 4, erasures: 0 };
  assert.deepEqual(read(0, 95, 191), expected);
  assert.equal(read(0, 96, 191), null);
  assert.deepEqual(read(1, 127, 159), expected);
  assert.equal(read(1, 128, 159), null);
  assert.deepEqual(read(1, 47, 191), expected);
  assert.equal(read(1, 48, 160), null);
  assert.equal(read(1, 47, 192), null);
  assert.deepEqual(read(2, 103, 159), expected);
  assert.equal(read(2, 104, 159), null);
  assert.deepEqual(read(2, 15, 191), expected);
  assert.equal(read(2, 16, 160), null);
  assert.equal(read(2, 15, 192), null);
  assert.equal(read(2, 191, 193), null);
  assert.deepEqual(read(2, 192, 193), expected);
  assert.deepEqual(read(2, 254, 255), expected);
  assert.equal(read(2, 192, 256), null);
  assert.deepEqual(read(3, 127, 151), expected);
  assert.equal(read(3, 128, 151), null);
  assert.deepEqual(read(3, 79, 175), expected);
  assert.equal(read(3, 80, 152), null);
  assert.deepEqual(read(3, 39, 191), expected);
  assert.equal(read(3, 40, 176), null);
  assert.equal(read(3, 39, 192), null);
});

test("kana whitening is balanced and distinct per lane", () => {
  const all = LANES.map((lane) => kanaWhitening(lane));
  all.forEach((whitening, index) => {
    assert.equal(whitening.length, index % 2 === 0 ? 37 : 149);
    const bits = whitening.length * 8;
    const count = ones(whitening);
    assert.ok(count > Math.floor((bits * 35) / 100) && count < Math.floor((bits * 65) / 100), `${LANES[index]} ones ${count}/${bits}`);
  });
  assert.notDeepEqual(all[1].subarray(0, 37), all[0]);
  assert.notDeepEqual(all[1], all[3]);
  // seeds "POL0", "KAN1"
  const rng = new PetalXorshift32(0x504f4c30);
  assert.deepEqual(all[0], Uint8Array.from({ length: 37 }, () => rng.nextByte()));
  const glyphs = new PetalXorshift32(0x4b414e31);
  assert.deepEqual(all[3], Uint8Array.from({ length: 149 }, () => glyphs.nextByte()));
  assert.throws(() => kanaWhitening("K2"), TypeError);
});

test("kana symbols roundtrip through codewords", () => {
  const header = { tag: 0x5a, frame: 77 };
  const words = [];
  const atoms = [];
  LANES.forEach((lane, index) => {
    const band = index >> 1;
    const laneAtoms =
      index % 2 === 0
        ? Uint8Array.from({ length: 16 }, (_, i) => i ^ band)
        : Uint8Array.from({ length: 112 }, (_, i) => ((i * 7) & 0xff) ^ band);
    atoms.push(laneAtoms);
    words.push(encodeKanaLane(lane, kanaData(header, lane, laneAtoms)));
  });
  const cells = new PetalFrameCells();
  cells.setKana(words);
  for (let band = 0; band < 2; band += 1) {
    const [polarity, glyph] = [LANES[2 * band], LANES[2 * band + 1]];
    assert.deepEqual(cells.kanaPolarityWord(band), words[2 * band]);
    assert.deepEqual(cells.kanaGlyphWord(band), words[2 * band + 1]);
    const { data, corrected } = decodeKanaLaneCounted(glyph, words[2 * band + 1]);
    assert.equal(corrected, 0);
    const packet = kanaPacket(header, glyph, data);
    assert.ok(packet !== null, "check matches");
    assert.equal(packet.firstId, kanaFirstId(77, glyph));
    assert.deepEqual(Buffer.concat(packet.atoms), Buffer.from(atoms[2 * band + 1]));
    // the check refuses another frame, band or kind
    assert.equal(kanaPacket({ tag: 0x5a, frame: 78 }, glyph, data), null);
    assert.equal(kanaPacket({ tag: 0x5b, frame: 77 }, glyph, data), null);
    assert.equal(kanaPacket(header, LANES[2 * (1 - band) + 1], data), null);
    const polarityData = decodeKanaLaneCounted(polarity, words[2 * band]).data;
    assert.deepEqual(kanaPacket(header, polarity, polarityData).atoms[0], atoms[2 * band]);
    assert.equal(kanaPacket(header, glyph, polarityData), null, "a polarity lane's data has the wrong length for a glyph lane");
  }
  // pilots keep their symbols; the data tiles beyond the polarity codeword are light
  kanaTiles().forEach((tile, index) => {
    if (tile.pilot === null) return;
    const [glyph, light] = PETAL_LAYOUT.kanaPilotSymbols[tile.pilot];
    assert.deepEqual([cells.kanaGlyphs[index], cells.kanaLight[index]], [glyph, light ? 1 : 0], `tile ${index}`);
  });
  for (let band = 0; band < 2; band += 1) {
    const data = kanaDataTiles(band);
    assert.ok(cells.kanaLight[data[296]] === 1 && cells.kanaLight[data[297]] === 1);
  }
  assert.ok(cells.equals(new PetalFrameCells(cells.dots, cells.petals, cells.turns, cells.kanaGlyphs, cells.kanaLight)));
  assert.ok(!cells.equals(new PetalFrameCells(cells.dots, cells.petals, cells.turns)));
  // damaged words decode within the parity, the check catches the rest
  const damaged = words[1].slice();
  for (let position = 0; position < 16; position += 1) damaged[position * 9] ^= 0xa5;
  assert.deepEqual(decodeKanaLaneCounted("K0", damaged).data, decodeKanaLaneCounted("K0", words[1]).data);
  assert.throws(() => decodeKanaLaneCounted("K0", new Uint8Array(149).fill(0x55)), (error) => error instanceof PetalError && error.code === "rs_uncorrectable");
  assert.throws(() => decodeKanaLaneCounted("P0", new Uint8Array(36)), (error) => error instanceof PetalError && error.code === "rs_invalid_shape");
  assert.throws(() => kanaData(header, "P0", new Uint8Array(17)), RangeError);
  assert.throws(() => encodeKanaLane("K1", new Uint8Array(115)), RangeError);
  assert.throws(() => cells.setKana(words.slice(0, 3)), TypeError);
  assert.throws(() => cells.setKana([words[1], words[0], words[2], words[3]]), RangeError);
  assert.throws(() => cells.kanaPolarityWord(2), RangeError);
  assert.throws(() => new PetalFrameCells(undefined, undefined, undefined, new Uint8Array(612).fill(16)), RangeError);
  assert.throws(() => new PetalFrameCells(undefined, undefined, undefined, undefined, new Uint8Array(611)), RangeError);
});

test("kana templates are unit vectors that tell the glyphs apart", () => {
  for (let blur = 0; blur < PETAL_KANA.blurs.length; blur += 1) {
    for (let glyph = 0; glyph < 16; glyph += 1) {
      for (const light of [true, false]) {
        let norm = 0;
        for (let p = 0; p < GRID * GRID; p += 1) norm += kanaTemplateProbe(blur, glyph, light, p % GRID, Math.floor(p / GRID)) ** 2;
        assert.ok(Math.abs(norm - 1) < 1e-9, `blur ${blur} glyph ${glyph} light ${light}`);
      }
    }
  }
  // at the sharpest blur no two light templates correlate above 0.8
  for (let a = 0; a < 16; a += 1) {
    for (let b = a + 1; b < 16; b += 1) {
      let dot = 0;
      for (let p = 0; p < GRID * GRID; p += 1) {
        dot += kanaTemplateProbe(0, a, true, p % GRID, Math.floor(p / GRID)) * kanaTemplateProbe(0, b, true, p % GRID, Math.floor(p / GRID));
      }
      assert.ok(dot < 0.8, `glyphs ${a} and ${b}: ${dot}`);
    }
  }
  assert.throws(() => kanaTemplateProbe(5, 0, true, 0, 0), RangeError);
  assert.throws(() => kanaTemplateProbe(0, 0, true, 12, 0), RangeError);
});

test("the strongest blur's 6 × 6 weights recover each pooled glyph", () => {
  const choice = {};
  for (const light of [false, true]) {
    const full = Array.from({ length: 16 }, (_, glyph) =>
      Float64Array.from({ length: GRID * GRID }, (_, p) =>
        kanaTemplateProbe(4, glyph, light, p % GRID, Math.floor(p / GRID))));
    const templates = full.map((t) => blurredTemplate(t));
    // Rust broad_templates at glyph 12, row 2, column 1, after weighted normalization.
    const expected = light ? 0.1932135022770359 : -0.08506717349999725;
    assert.ok(Math.abs(templates[12][13] - expected) < 1e-12);
    const corrected = full.map((t) => blurredTemplate(t, true));
    const bias = neighbourBias(corrected, light);
    assert.deepEqual(bias[0], new Float64Array(16));
    assert.ok(Math.abs(corrected[12][13] - (light ? 0.22731284890939912 : -0.023755836280411488)) < 1e-12);
    assert.ok(Math.abs(bias[5][12] - (light ? 1.5240045699804678 : -13.173213059812515)) < 1e-12);
    for (const [glyph, weights] of templates.entries()) {
      assert.equal(weights.length, 36);
      assert.ok(Math.abs(weights.reduce((sum, v) => sum + v, 0)) < 1e-12);
      const samples = new Float64Array(36);
      for (const [p, value] of full[glyph].entries()) {
        samples[Math.floor(p / 24) * 6 + Math.floor((p % GRID) / 2)] += value / 4;
      }
      const energy = samples.reduce((sum, v) => sum + v * v, 0);
      blurredGlyph(samples, energy, templates, choice);
      assert.equal(choice.glyph, glyph);
      assert.ok(choice.confidence > 0);
    }
  }
});

test("strong blur scores use the top gap and give ties and flat tiles zero confidence", () => {
  const choice = {};
  const templates = Array.from({ length: 16 }, () => new Float64Array(36));
  const samples = new Float64Array(36);
  samples.set([1, -1]);
  templates[3] = samples;
  blurredGlyph(samples, 2, templates, choice);
  assert.deepEqual(choice, { glyph: 3, confidence: 4 / (4 + 2 / 4096) });
  const bias = new Float64Array(16);
  bias[3] = 1;
  blurredGlyph(samples, 2, templates, choice, bias);
  assert.deepEqual(choice, { glyph: 3, confidence: 1 / (1 + 2 / 16384) });
  templates[7] = samples;
  blurredGlyph(samples, 2, templates, choice);
  assert.deepEqual(choice, { glyph: 3, confidence: 0 });
  blurredGlyph(new Float64Array(36), 0, templates, choice);
  assert.deepEqual(choice, { glyph: 0, confidence: 0 });
});

test("neighbour masks include pilots and the two fixed light tiles without wrapping", () => {
  const masks = new Uint8Array(PETAL_KANA.dataTiles);
  for (const band of [0, 1]) {
    const signs = new Uint8Array(PETAL_KANA.polarity.wordLen);
    neighbourMasks(band, signs, masks);
    assert.equal(masks[0], 1);
    assert.deepEqual([...masks.slice(-3)], [2, 2, 3]);
    neighbourMasks(band, signs.fill(255), masks);
    assert.deepEqual([masks[0], masks.at(-1)], [11, 7]);
  }
});

// ---------------------------------------------------------------- rendering

test("katakana tiles show their polarity and glyph", () => {
  const base = renderCells();
  const glyphs = Uint8Array.from({ length: 612 }, (_, tile) => tile % 16);
  const light = Uint8Array.from({ length: 612 }, (_, tile) => (tile % 3 !== 0 ? 1 : 0));
  const frame = new PetalFrameCells(base.dots, base.petals, base.turns, glyphs, light);
  const image = renderPetalFrame(frame, { size: 1024, supersample: 1 });
  assert.deepEqual([image.width, image.height], [1024, 1668]);
  const palette = PETAL_PALETTE;
  const top = PETAL_LAYOUT.squareTop;
  kanaTiles().forEach((tile, index) => {
    // the pixel centres of the tile's square, against the definition
    const i = tile.band === 0 ? 9 - tile.row : tile.row;
    const rowInk = palette.pink.map((pink, c) => Math.floor((pink * (9 - i) + palette.ice[c] * i + 4) / 9));
    const x0 = Math.ceil(tile.x);
    const y0 = Math.ceil(tile.y + top);
    for (const [dx, dy] of [
      [3, 3],
      [12, 12],
      [8, 17],
      [20, 6],
    ]) {
      const px = x0 + dx;
      const py = y0 + dy;
      const inked = kanaInked(glyphs[index], px + 0.5 - tile.x, py + 0.5 - top - tile.y);
      let expected;
      if (light[index] === 1) expected = inked ? palette.ink : palette.light;
      else expected = inked ? rowInk : palette.background;
      const at = (py * 1024 + px) * 4;
      assert.deepEqual(Array.from(image.data.subarray(at, at + 3)), expected, `tile ${index} at (${dx}, ${dy})`);
    }
  });
  // the gutters and the margins are background
  for (const [x, y] of [
    [4, 10],
    [33.5 + 0.2, 40],
    [512, top - 10],
    [512, top + 1024 + 10],
  ]) {
    const at = (Math.floor(y) * 1024 + Math.floor(x)) * 4;
    assert.deepEqual(Array.from(image.data.subarray(at, at + 3)), palette.background, `(${x}, ${y})`);
  }
  // the palette's ink is used for the glyphs on light tiles only
  const inked = renderPetalFrame(frame, { size: 256, supersample: 1, palette: { ink: [1, 2, 3] } });
  assert.ok(inked.data.some((_, index) => index % 4 === 0 && inked.data[index] === 1 && inked.data[index + 1] === 2));
  assert.throws(() => renderPetalFrame(frame, { palette: { ink: [1, 2] } }), TypeError);
  assert.throws(() => renderPetalFrame(frame, { palette: { ice: [1, 2, 256] } }), TypeError);
});

// ---------------------------------------------------------------- the band reader

/** The kana reader tests' stream: 3,000 bytes from xorshift32 seed 3, kind 2. */
function kanaStream() {
  return new PetalStreamEncoder(payload(3000, 3), 2);
}

test("a polarity retry clusters only visible polarity tiles and verifies the frame", () => {
  const encoder = kanaStream();
  const header = { tag: encoder.meta.tag, frame: 5 };
  const data = encoder.laneData(5).kana[0];
  const word = encodeKanaLane("P0", data);
  const read = new Uint8Array(298).fill(1);
  const means = Float64Array.from(read, (_, i) => ((word[i >> 3] >> (7 - (i & 7))) & 1) ? 128 : 42);
  means.fill(1e8, 296);
  const result = recoverPolarity(0, { ...header, frame: 4 }, read, means);
  assert.deepEqual(result, { data, header, corrected: 0, erasures: 0 });
  assert.equal(recoverPolarity(0, { ...header, frame: 7 }, read, means), null);
  assert.equal(recoverPolarity(0, { ...header, tag: header.tag ^ 1 }, read, means), null);
  read.fill(0, 0, 88);
  means.fill(1e8, 0, 88);
  const partial = recoverPolarity(0, header, read, means);
  assert.deepEqual(partial?.data, data);
  assert.equal(partial.erasures, 7);
  read.fill(0, 0, 296);
  assert.equal(recoverPolarity(0, header, read, means), null);
});

test("a clean card reads all four kana lanes and skips what it is told", () => {
  const encoder = kanaStream();
  const cells = encoder.cells(5);
  const image = lumaOf(renderPetalFrame(cells, { size: 768, supersample: 2 }));
  const decoded = decodePetalFrame(image);
  assert.equal(decoded.letters(), "D0123");
  const header = { tag: encoder.meta.tag, frame: 5 };
  const truth = encoder.laneData(5).kana;
  const results = readKana(image, decoded, header);
  results.forEach((result, index) => {
    assert.ok(result !== null, LANES[index]);
    assert.deepEqual([hex(result.data), result.corrected, result.erasures, result.header], [hex(truth[index]), 0, 0, header]);
  });
  assert.deepEqual(
    readKana(image, decoded, header, [true, false]).map((result) => result !== null),
    [false, false, true, true],
  );
  assert.deepEqual(readKana(image, decoded, header, [true, true]), [null, null, null, null]);
  // the reader sees every data tile as drawn, under every pilot
  for (let band = 0; band < 2; band += 1) {
    const reading = observeBand(image, decoded, band);
    assert.ok(reading !== null);
    assert.equal(reading.pilots, 8);
    assert.ok(PETAL_KANA.blurs.includes(reading.blur));
    assert.equal(reading.tiles.length, PETAL_KANA.dataTiles);
    reading.tiles.forEach((tile, i) => {
      assert.ok(tile !== null, `band ${band} tile ${i}`);
      assert.equal(tile.tile, kanaDataTiles(band)[i]);
      assert.deepEqual([tile.glyph, tile.light ? 1 : 0], [cells.kanaGlyphs[tile.tile], cells.kanaLight[tile.tile]]);
      // a light tile with much ink (ロ) is darker than one with little, so margins stay below 1
      assert.ok(tile.lightMargin > 0.2 && tile.glyphLead > 0.2, `band ${band} tile ${i}`);
    });
  }
  // the session's header comes from the square: a header naming another stream reads nothing
  assert.deepEqual(readKana(image, decoded, { tag: (header.tag + 1) & 0xff, frame: 5 }), [null, null, null, null]);
});

test("a cropped glyph word uses verified polarity and rejects a neighbouring word", () => {
  const encoder = kanaStream();
  const header = { tag: encoder.meta.tag, frame: 4 };
  for (const shown of [4, 5]) {
    const cells = encoder.cells(4);
    const words = encoder.words(4).kana.slice();
    words[1] = encoder.words(shown).kana[1];
    cells.setKana(words);
    const image = lumaOf(renderPetalFrame(cells, { size: 1024, supersample: 1 }));
    const decoded = decodePetalFrame(image);
    // Hide 54 tiles but leave the pilots intact. The 27 uncertain K bytes
    // exceed the hard reader's 16 erasures, while P loses only seven bytes.
    const tiles = kanaTiles();
    for (const index of kanaDataTiles(0).slice(0, 54)) {
      const tile = tiles[index];
      const x = Math.floor(tile.x) - 1;
      const y = Math.floor(tile.y + PETAL_LAYOUT.squareTop) - 1;
      for (let row = y; row < y + 28; row += 1) {
        const start = row * image.width + x;
        image.data.fill(0, start, start + 28);
      }
    }
    const [p, k] = readKana(image, decoded, header, [false, true]);
    assert.deepEqual(p.data, encoder.laneData(4).kana[0]);
    if (shown === 4) {
      assert.deepEqual(k.data, encoder.laneData(4).kana[1]);
      assert.equal(k.erasures, 23); // 23 erasures + 4 wrong bytes cost 31 parity symbols.
    } else {
      assert.equal(k, null, "the soft pass must match the verified polarity frame exactly");
    }
  }
});

test("a band of the frame before or after the square is read under its own frame", () => {
  const encoder = kanaStream();
  const header = { tag: encoder.meta.tag, frame: 8 };
  for (const [shown, read] of [
    [9, true],
    [7, true],
    [10, false],
  ]) {
    // the square shows frame 8, the bands frame `shown` (a rolling shutter caught the change)
    const cells = encoder.cells(8);
    cells.setKana(encoder.words(shown).kana);
    const image = lumaOf(renderPetalFrame(cells, { size: 768, supersample: 2 }));
    const decoded = decodePetalFrame(image);
    assert.equal(decoded.atomPackets()[0].header.frame, 8);
    const results = readKana(image, decoded, header);
    const truth = encoder.laneData(shown).kana;
    results.forEach((result, index) => {
      if (!read) {
        assert.equal(result, null, `frame ${shown} ${LANES[index]}`);
        return;
      }
      assert.deepEqual([hex(result.data), result.header.frame], [hex(truth[index]), shown], `frame ${shown} ${LANES[index]}`);
      // its atoms carry the ids of the frame the check matched
      assert.equal(kanaPacket(result.header, LANES[index], result.data).firstId, kanaFirstId(shown, LANES[index]));
    });
  }
  // the frame counter wraps: frame 0's neighbours are 65535 and 1
  const wrap = encoder.cells(0);
  wrap.setKana(encoder.words(65535).kana);
  const image = lumaOf(renderPetalFrame(wrap, { size: 768, supersample: 2 }));
  const results = readKana(image, decodePetalFrame(image), { tag: encoder.meta.tag, frame: 0 });
  assert.ok(results.every((result) => result !== null && result.header.frame === 65535));
});

test("a bare square has no bands to read, and the reader refuses what it cannot sample", () => {
  const encoder = kanaStream();
  const image = lumaOf(renderPetalSquare(encoder.cells(5), { size: 768, supersample: 2 }));
  const decoded = decodePetalFrame(image);
  const header = { tag: encoder.meta.tag, frame: 5 };
  assert.deepEqual(readKana(image, decoded, header), [null, null, null, null]);
  assert.equal(observeBand(image, decoded, 0), null);
  // an empty or inconsistent plane is read as nothing
  assert.deepEqual(readKana(new PetalLuma(0, 0), decoded, header), [null, null, null, null]);
  assert.deepEqual(readKana({ width: 10, height: 10, data: new Uint8Array(5) }, decoded, header), [null, null, null, null]);
  assert.equal(observeBand(new PetalLuma(0, 0), decoded, 1), null);
  // malformed arguments
  assert.throws(() => readKana(image, { pose: null }, header), TypeError);
  assert.throws(() => readKana({ width: 10, height: 10, data: [] }, decoded, header), TypeError);
  assert.throws(() => readKana(image, decoded, { tag: 1, frame: 65536 }), TypeError);
  assert.throws(() => readKana(image, decoded, header, [false]), TypeError);
  assert.throws(() => observeBand(image, decoded, 2), RangeError);
});

test("a tracked capture reads the bands under the tracked pose", () => {
  const encoder = kanaStream();
  const card = (frame) => lumaOf(renderPetalFrame(encoder.cells(frame), { size: 768, supersample: 2 }));
  const first = decodePetalFrame(card(5));
  const next = card(6);
  const followed = trackPetalFrame(next, first);
  assert.ok(followed !== null);
  const results = readKana(next, followed, { tag: encoder.meta.tag, frame: 6 });
  assert.deepEqual(results.map((result) => hex(result.data)), encoder.laneData(6).kana.map(hex));
});

// ---------------------------------------------------------------- golden captures

const captureFixture = JSON.parse(readFileSync(new URL("../../../fixtures/petal/petal_captures_v6.json", import.meta.url), "utf8"));

function captureLuma(entry, key = "luma_zlib_base64") {
  return new PetalLuma(entry.width, entry.height, new Uint8Array(inflateSync(Buffer.from(entry[key], "base64"))));
}

/** The header a decoded capture's lanes name: its first atom packet's, or its beacon's. */
function headerOf(frame) {
  return frame.atomPackets()[0]?.header ?? frame.beacon().header;
}

test("a blurred 320 px card at 60% fill in 480p verifies both bands under their own frame", () => {
  const source = Uint8Array.from({ length: 900 }, (_, i) => Math.imul(i, 2654435761) >>> 11);
  const encoder = new PetalStreamEncoder(source, 2);
  const plane = readFileSync(new URL("../../../fixtures/petal/narrow_320_480p.y", import.meta.url));
  const image = new PetalLuma(640, 480, plane);
  const frame = decodePetalFrame(image);
  const header = headerOf(frame);
  assert.deepEqual(header, { tag: encoder.meta.tag, frame: 41881 });
  const lanes = readKana(image, frame, { ...header, frame: header.frame + 1 });
  assert.deepEqual(lanes.map((lane) => lane?.data), encoder.laneData(header.frame).kana);
  for (const lane of lanes) assert.deepEqual(lane.header, header);
  assert.deepEqual(readKana(image, frame, { ...header, tag: header.tag ^ 1 }), [null, null, null, null]);
});

test("320 px senders recover both blurred bands", () => {
  const source = Uint8Array.from({ length: 900 }, (_, i) => Math.imul(i, 2654435761) >>> 11);
  const encoder = new PetalStreamEncoder(source, 2);
  for (const [name, index, corrected, erasures] of [
    ["narrow_320_android.y", 15447, [0, 20, 2, 41], [0, 0, 0, 0]],
    ["narrow_320_spatial.y", 44150, [0, 34, 0, 16], [0, 0, 0, 7]],
  ]) {
    const plane = readFileSync(new URL(`../../../fixtures/petal/${name}`, import.meta.url));
    const image = new PetalLuma(640, 480, plane);
    const frame = decodePetalFrame(image);
    const header = headerOf(frame);
    assert.deepEqual(header, { tag: encoder.meta.tag, frame: index });
    const lanes = readKana(image, frame, { ...header, frame: header.frame - 1 });
    assert.deepEqual(lanes.map((lane) => lane?.data), encoder.laneData(header.frame).kana);
    for (const lane of lanes) assert.deepEqual(lane.header, header);
    assert.deepEqual(lanes.map((lane) => lane.corrected), corrected);
    assert.deepEqual(lanes.map((lane) => lane.erasures), erasures);
    assert.deepEqual(readKana(image, frame, { ...header, tag: header.tag ^ 1 }), [null, null, null, null]);
  }
});

test("legacy 480p recovery verifies refined, optical and binary reads under the band frame", () => {
  const encoder = new PetalStreamEncoder(payload(15411, 20261215), 2);
  const plane = readFileSync(new URL("../../../fixtures/petal/narrow_320_legacy.y", import.meta.url));
  // At 90% brightness K0 needs optical correction. At 80% both words need binary
  // recovery, using two extra moves and none. Quantization at step 16 needs
  // moves beyond the first 160 extras. Step 18 needs a pair in the lower band.
  const quantize = (step, percent = 100) =>
    Uint8Array.from(plane, (v) => Math.floor((Math.floor(v / step) * step * percent) / 100));
  // Rounding at both steps exercises the upper margin limit on the first band.
  const rounded = Uint8Array.from(plane, (v) => Math.floor((Math.floor((v + 12) / 25) * 25 * 82 + 50) / 100));
  for (const [samples, counts] of [
    [plane, [[0, 0], [19, 7], [0, 0], [18, 7]]],
    [Uint8Array.from(plane, (v) => Math.floor((9 * v) / 10)), [[0, 0], [24, 15], [0, 0], [19, 7]]],
    [Uint8Array.from(plane, (v) => Math.floor((4 * v) / 5)), [[0, 0], [23, 0], [0, 0], [19, 0]]],
    [quantize(14), [[0, 0], [19, 0], [0, 0], [23, 0]]],
    [quantize(16), [[0, 0], [20, 0], [0, 0], [25, 0]]],
    [quantize(18), [[0, 0], [19, 0], [0, 0], [27, 0]]],
    [quantize(18, 95), [[0, 0], [22, 0], [0, 0], [30, 0]]],
    // Step 9 needs recalibration in the lower band. Step 10 needs four extras in both.
    [quantize(9, 81), [[0, 0], [23, 0], [0, 0], [30, 0]]],
    [quantize(10, 79), [[0, 0], [26, 0], [0, 0], [27, 0]]],
    // Residual score bias varies across these two blurred bands.
    [quantize(19), [[0, 0], [43, 0], [0, 0], [34, 0]]],
    [quantize(15, 79), [[0, 0], [38, 0], [0, 0], [39, 0]]],
    [quantize(19, 95), [[0, 0], [41, 0], [0, 0], [32, 0]]],
    [quantize(18, 90), [[0, 0], [23, 0], [0, 0], [26, 0]]],
    // The lower band needs the 14th, 5th and 2nd exact matches on the spatial ranking.
    [quantize(19, 98), [[0, 0], [44, 0], [0, 0], [32, 0]]],
    [quantize(19, 91), [[0, 0], [44, 0], [0, 0], [30, 0]]],
    [quantize(17, 78), [[0, 0], [30, 0], [0, 0], [33, 0]]],
    // The first and final rankings respectively recover these lower bands.
    [quantize(15, 77), [[0, 0], [28, 0], [0, 0], [39, 0]]],
    [quantize(19, 86), [[0, 0], null, [0, 0], [38, 0]]],
    [rounded, [[0, 0], [35, 0], [0, 0], null]],
  ]) {
    const image = new PetalLuma(640, 480, samples);
    const frame = decodePetalFrame(image);
    const header = headerOf(frame);
    assert.deepEqual(header, { tag: encoder.meta.tag, frame: 36937 });
    const lanes = readKana(image, frame, { ...header, frame: header.frame - 1 });
    const expected = encoder.laneData(header.frame).kana;
    assert.equal(lanes.length, counts.length);
    for (const [i, lane] of lanes.entries()) {
      if (counts[i] === null) {
        assert.equal(lane, null);
        continue;
      }
      assert.deepEqual(lane.data, expected[i]);
      assert.deepEqual(lane.header, header);
      assert.deepEqual([lane.corrected, lane.erasures], counts[i]);
    }
    assert.deepEqual(readKana(image, frame, { ...header, tag: header.tag ^ 1 }), [null, null, null, null]);
  }
});

test("small 480p glyphs use the verified band frame even when the square is a frame ahead", () => {
  const entry = captureFixture.captures.find(({ name }) => name === "small-480p");
  const image = captureLuma(entry);
  const frame = decodePetalFrame(image);
  const header = headerOf(frame);
  const next = { tag: header.tag, frame: header.frame + 1 };
  const [p, k, p1, k1] = readKana(image, frame, next, [false, true]);
  assert.deepEqual([p.header, k.header], [header, header]);
  assert.equal(hex(k.data), entry.kana_data[1]);
  assert.deepEqual([p1, k1], [null, null]);
  assert.deepEqual(readKana(image, frame, { ...next, tag: next.tag ^ 1 }), [null, null, null, null]);
});

test("neighbour correction recovers a 480p band after extra blur", () => {
  const entry = captureFixture.captures.find(({ name }) => name === "small-480p");
  const image = captureLuma(entry);
  const { width, data } = image;
  for (let pass = 0; pass < 3; pass += 1) {
    for (const step of [1, width]) {
      const source = data.slice();
      for (let p = step; p < data.length - step; p += 1) {
        if (step === 1 && (p % width === 0 || p % width === width - 1)) continue;
        data[p] = (source[p - step] + 2 * source[p] + source[p + step] + 2) >> 2;
      }
    }
  }
  const frame = decodePetalFrame(image);
  const header = headerOf(frame);
  const [, glyph] = readKana(image, frame, header, [false, true]);
  assert.deepEqual(glyph.header, header);
  assert.equal(hex(glyph.data), entry.kana_data[1]);
  assert.deepEqual([glyph.corrected, glyph.erasures], [14, 7]);
});

/**
 * What the reference band reader (`read_kana` with no band passed over, under the header the
 * capture's lanes name) reads from the golden captures: corrected/erasures per kana lane, and per
 * band what `observe_band` saw: the blur it chose (an index into `PETAL_KANA.blurs`), the pilots it
 * found and the data tiles it read.
 */
const REFERENCE_KANA = Object.freeze({
  "clean-512": ["P0:0/0 K0:0/0 P1:0/0 K1:0/0", "0:0/8/298 1:0/8/298"],
  "modern-720p-rotated": ["P0:13/13 K0:- P1:3/0 K1:7/0", "0:1/6/234 1:2/7/286"],
  "legacy-540p-tilted": ["P0:- K0:- P1:8/0 K1:-", "0:3/5/188 1:3/6/255"],
  "soft-480p-blur1.9": ["P0:12/8 K0:- P1:15/13 K1:-", "0:4/5/285 1:4/4/242"],
  "small-480p": ["P0:2/0 K0:7/7 P1:0/0 K1:9/7", "0:4/6/294 1:4/6/294"],
  "selfie-mirrored-540p": ["P0:- K0:- P1:- K1:-", "0:2/5/145 1:2/4/110"],
  "overexposed-540p": ["P0:- K0:- P1:12/8 K1:28/23", "0:2/5/207 1:2/6/250"],
  "veiled-720p": ["P0:6/0 K0:16/0 P1:0/0 K1:10/0", "0:2/6/283 1:2/8/298"],
  "shadow-band-540p": ["P0:- K0:- P1:- K1:-", "0:1/3/44 1:1/3/44"],
  "hidden-corner-540p": ["P0:- K0:- P1:- K1:-", "0:2/5/146 1:2/5/184"],
  "cut-corner-720p": ["P0:1/0 K0:1/0 P1:- K1:-", "0:1/7/296 1:1/4/179"],
  "barrel-480p": ["P0:- K0:- P1:15/13 K1:-", "0:3/4/191 1:3/5/224"],
  "upright-720p": ["P0:0/0 K0:0/0 P1:0/0 K1:0/0", "0:1/8/298 1:1/8/298"],
  "upright-legacy-720p": ["P0:0/0 K0:15/0 P1:0/0 K1:10/0", "0:2/8/298 1:2/8/298"],
  "upright-soft-720p": ["P0:0/0 K0:0/0 P1:2/0 K1:6/0", "0:3/8/298 1:3/6/290"],
  "upright-480p": ["P0:12/8 K0:- P1:0/0 K1:0/0", "0:3/5/205 1:3/8/298"],
  "steady-hand-540p": ["P0:14/13 K0:- P1:13/13 K1:31/29", "0:2/6/219 1:2/6/243"],
  "thumb-arrives-540p": ["P0:- K0:- P1:13/13 K1:-", "0:2/5/214 1:2/6/225"],
});

function assertReading(name, image, frame, entry) {
  const results = readKana(image, frame, headerOf(frame));
  const counts = results.map((result, index) => `${LANES[index]}:${result === null ? "-" : `${result.corrected}/${result.erasures}`}`).join(" ");
  const bands = [0, 1]
    .map((band) => {
      const reading = observeBand(image, frame, band);
      if (reading === null) return `${band}:-`;
      return `${band}:${PETAL_KANA.blurs.indexOf(reading.blur)}/${reading.pilots}/${reading.tiles.filter((tile) => tile !== null).length}`;
    })
    .join(" ");
  assert.deepEqual([counts, bands], REFERENCE_KANA[name], `${name}: kana lanes and bands`);
  results.forEach((result, index) => {
    if (result !== null) assert.equal(hex(result.data), entry.kana_data[index], `${name}: ${LANES[index]} data`);
  });
}

test("the band reader matches the reference's intermediates on the golden captures", () => {
  assert.equal(captureFixture.captures.length, 16);
  for (const capture of captureFixture.captures) {
    const image = captureLuma(capture);
    assertReading(capture.name, image, decodePetalFrame(image), capture);
  }
  for (const pair of captureFixture.tracks) {
    const previous = decodePetalFrame(captureLuma(pair, "from_luma_zlib_base64"));
    const image = captureLuma(pair, "to_luma_zlib_base64");
    assertReading(pair.name, image, trackPetalFrame(image, previous), pair);
  }
});
