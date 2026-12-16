// The kana layer: data in the katakana tiles of the bands above and below the square.
//
// The card (`CARD_HEIGHT`) is the square code with a band of katakana tiles
// above and below it, in the part of an upright phone's camera frame that the
// square leaves unused. Each band holds 306 tiles (`kanaTiles`); eight are
// pilots with fixed symbols (`KANA_PILOT_SYMBOLS`) and the other 298 carry two
// lanes:
//
// | lane              | cells                                    | codeword | data  | parity |
// |-------------------|------------------------------------------|----------|-------|--------|
// | P0, P1 polarity   | 296 data tiles x 1 bit (light or dark)   | 37 B     | 20 B  | 17 B   |
// | K0, K1 glyph      | 298 data tiles x 4 bits (one of sixteen) | 149 B    | 116 B | 33 B   |
//
// A light tile is filled light with its glyph in ink. A dark tile is black with
// its glyph in the row colour. Data tile `i` of a band (its tiles that are not pilots, in
// reading order) shows bit `i` of the band's polarity codeword (most
// significant bit first; the last two data tiles, beyond the codeword, are
// light) and nibble `i` of its glyph codeword (the high nibble of byte `i / 2`
// for even `i`).
//
// Every kana lane is one Reed-Solomon codeword, XOR-whitened: fountain atoms
// from their own repair range (`KANA_ID_BASE`, see `kanaFirstId`) and a CRC-32C
// check that binds them to the stream tag, the frame and the lane
// (`kanaCheck`). The lanes have no header: a reader takes the frame from the
// square's lanes and also tries the neighbouring frames, because a rolling
// shutter or a stale frame can show a band from the frame before or after the
// square.
//
// `readKana` reads the bands of a decoded capture. For narrow projected glyphs
// it first tries to verify both words directly from a 6 × 6 grid per tile.
// On the full read the square's pose places every tile. Pilots are found by a small
// search around their places, and an affine correction fitted to their offsets
// moves every tile of the band. The pilots also pick the blur of the glyph
// templates and the levels that tell light tiles from dark ones. Each data tile
// then takes the polarity its mean level shows and the glyph whose template
// correlates best with its samples. The reader can retry polarity by clustering
// tile levels and score glyphs again under verified polarities.
//
// Every floating-point expression follows the reference operation by operation
// (sums over a sequence start at -0 like Rust's `Iterator::sum`).
// The templates are built once, on first use,
// and the reader's buffers are reused, so a read allocates almost nothing.
//
// This module does not import `lanes.js` (which imports it for the tile
// symbols), so the two load in either order.

import { crc32c } from "./crc.js";
import { PetalPose } from "./geometry.js";
import { GLYPH_COUNT } from "./glyphs.js";
import { sampleLuma } from "./image.js";
import { solveGlyphWord } from "./kanaBinary.js";
import {
  KANA_EXPECTED,
  KANA_OPTICAL,
  KANA_PROFILES,
  KANA_RECALIBRATED,
  KANA_REFINED,
  KANA_WEIGHTS,
} from "./kanaWeights.js";
import {
  CANVAS,
  KANA_BANDS,
  KANA_BAND_DATA_TILES,
  KANA_COLUMNS,
  KANA_DATA_TILE_LIST,
  KANA_GLYPH_BOX,
  KANA_PILOTS,
  KANA_PILOT_SYMBOLS,
  KANA_PILOT_TILE_LIST,
  KANA_ROWS,
  KANA_TILE,
  KANA_TILE_COUNT,
  TILE_COLUMN,
  TILE_PILOT,
  TILE_ROW,
  TILE_X,
  TILE_Y,
  kanaInkedAt,
  kanaInside,
} from "./layout.js";
import { PetalXorshift32 } from "./prng.js";
import { PetalReedSolomon, RS_INVALID_SHAPE, RS_UNCORRECTABLE, rsCorrect } from "./rs.js";
import { PetalError, fmax, fmin, requireIndex, toBytes, totalCmp, twoMeans } from "./support.js";

/** Bytes of a fountain atom (`ATOM_LEN` of `lanes.js`). */
const ATOM_LEN = 16;

/** Data tiles of each band. */
export const KANA_DATA_TILES = KANA_BAND_DATA_TILES;
/** Codeword length of a glyph lane in bytes (two data tiles per byte). */
export const KANA_GLYPH_WORD = KANA_DATA_TILES / 2;
/** Parity bytes of a glyph lane. */
export const KANA_GLYPH_PARITY = 33;
/** Atoms carried by each glyph lane. */
export const KANA_GLYPH_ATOMS = 7;
/** Codeword length of a polarity lane in bytes (eight data tiles per byte). */
export const KANA_POLARITY_WORD = Math.floor(KANA_DATA_TILES / 8);
/** Parity bytes of a polarity lane. */
export const KANA_POLARITY_PARITY = 17;
/** Atoms carried by each polarity lane. */
export const KANA_POLARITY_ATOMS = 1;
/** Bytes of the check that closes a kana lane's data. */
export const KANA_CHECK_LEN = 4;
/**
 * Fountain id of the first kana atom of frame 0: `2^31 + 2^20`, just above the turn lanes' range
 * (`TURN_ID_BASE + 16 * 65536`).
 */
export const KANA_ID_BASE = 2 ** 31 + 2 ** 20;
/** Kana atom ids reserved per frame (eight per band). */
const KANA_IDS_PER_FRAME = 16;
/** The four kana lanes: the polarity and glyph lanes of the band above the square, then below it. */
export const KANA_LANES = Object.freeze(["P0", "K0", "P1", "K1"]);

if (
  KANA_GLYPH_WORD - KANA_GLYPH_PARITY !== KANA_GLYPH_ATOMS * ATOM_LEN + KANA_CHECK_LEN ||
  KANA_POLARITY_WORD - KANA_POLARITY_PARITY !== KANA_POLARITY_ATOMS * ATOM_LEN + KANA_CHECK_LEN ||
  KANA_GLYPH_ATOMS + KANA_POLARITY_ATOMS > KANA_IDS_PER_FRAME / KANA_BANDS ||
  KANA_TILE_COUNT !== KANA_BANDS * (KANA_DATA_TILES + KANA_PILOTS)
) {
  throw new Error("petal kana lane sizes are inconsistent");
}

function makeSpec(index) {
  const band = index >> 1;
  const glyph = (index & 1) === 1;
  const wordLen = glyph ? KANA_GLYPH_WORD : KANA_POLARITY_WORD;
  const parityLen = glyph ? KANA_GLYPH_PARITY : KANA_POLARITY_PARITY;
  // "POL0", "POL1" for polarity, "KAN0", "KAN1" for glyphs
  const whiteningSeed = (glyph ? 0x4b414e30 : 0x504f4c30) + band;
  const rng = new PetalXorshift32(whiteningSeed);
  const whitening = new Uint8Array(wordLen);
  for (let byte = 0; byte < wordLen; byte += 1) {
    whitening[byte] = rng.nextByte();
  }
  return Object.freeze({
    name: KANA_LANES[index],
    index,
    band,
    glyph,
    wordLen,
    parityLen,
    dataLen: wordLen - parityLen,
    atoms: glyph ? KANA_GLYPH_ATOMS : KANA_POLARITY_ATOMS,
    // the byte that names the lane in its check: `0x10 | band << 1 | kind` (polarity 0, glyph 1)
    code: 0x10 | (band << 1) | (glyph ? 1 : 0),
    whiteningSeed,
    rs: new PetalReedSolomon(parityLen),
    whitening,
  });
}

/** The four kana lanes' descriptions, in `KANA_LANES` order. */
const KANA_SPECS = Object.freeze([0, 1, 2, 3].map(makeSpec));

/** Resolves a kana lane name (`"P0"`, `"K0"`, `"P1"` or `"K1"`) to its internal description. */
export function kanaLaneSpec(lane) {
  const index = KANA_LANES.indexOf(lane);
  if (index < 0) {
    throw new TypeError('kana lane must be "P0", "K0", "P1" or "K1"');
  }
  return KANA_SPECS[index];
}

/** The kana lane of band `band` (0 above the square, 1 below it): its glyph lane when `glyph`, else its polarity lane. */
export function kanaLane(band, glyph) {
  requireIndex(band, "band");
  if (band >= KANA_BANDS) {
    throw new RangeError("band out of range");
  }
  return KANA_LANES[2 * band + (glyph ? 1 : 0)];
}

function isByte(value) {
  return Number.isInteger(value) && value >= 0 && value <= 255;
}

/** Validates a lane header `{tag, frame}`. */
function requireHeader(header) {
  if (
    header === null ||
    typeof header !== "object" ||
    !isByte(header.tag) ||
    !Number.isInteger(header.frame) ||
    header.frame < 0 ||
    header.frame > 0xffff
  ) {
    throw new TypeError("lane header must be {tag: 0..=255, frame: 0..=65535}");
  }
  return header;
}

function frameNumber(frame) {
  if (!Number.isInteger(frame)) {
    throw new TypeError("frame must be an integer");
  }
  return ((frame % 65536) + 65536) % 65536;
}

/** The whitening sequence of a kana lane: one byte per codeword byte from an xorshift32 seeded "POL0", "POL1", "KAN0" or "KAN1" (a copy). */
export function kanaWhitening(lane) {
  return kanaLaneSpec(lane).whitening.slice();
}

/** {@link kanaFirstId} with the arguments already resolved. */
function firstIdOf(frame, spec) {
  const slot = spec.glyph ? 0 : KANA_GLYPH_ATOMS;
  return KANA_ID_BASE + frame * KANA_IDS_PER_FRAME + spec.band * 8 + slot;
}

/**
 * Fountain id of the first atom `lane` carries in `frame` (a counter reduced modulo 65536):
 * `KANA_ID_BASE + 16 * frame + 8 * band`, plus 7 for the polarity lane (the glyph lane's seven
 * atoms come first).
 */
export function kanaFirstId(frame, lane) {
  return firstIdOf(frameNumber(frame), kanaLaneSpec(lane));
}

/** CRC-32C of `tag, frame:u16, code, atoms` (arguments already validated). */
function checkOf(tag, frame, spec, atoms) {
  const bytes = new Uint8Array(4 + atoms.length);
  bytes[0] = tag;
  bytes[1] = frame >> 8;
  bytes[2] = frame & 0xff;
  bytes[3] = spec.code;
  bytes.set(atoms, 4);
  return crc32c(bytes);
}

function readU32(bytes, offset) {
  return ((bytes[offset] << 24) | (bytes[offset + 1] << 16) | (bytes[offset + 2] << 8) | bytes[offset + 3]) >>> 0;
}

/**
 * The check of a kana lane: CRC-32C over the stream tag, the frame (big-endian), the lane's code
 * (`0x10 | band << 1 | kind`, polarity 0 and glyph 1) and the atoms.
 *
 * @param {{tag: number, frame: number}} header the stream tag and the frame
 * @returns {number} the check as an unsigned 32-bit integer
 */
export function kanaCheck(header, lane, atoms) {
  const { tag, frame } = requireHeader(header);
  return checkOf(tag, frame, kanaLaneSpec(lane), toBytes(atoms, "kana atoms"));
}

/**
 * The data of a kana lane: its atoms (one for a polarity lane, seven for a glyph lane) followed by
 * their {@link kanaCheck} (big-endian).
 *
 * @throws {RangeError} when `atoms` is not the lane's atom count long
 */
export function kanaData(header, lane, atoms) {
  const { tag, frame } = requireHeader(header);
  const spec = kanaLaneSpec(lane);
  const bytes = toBytes(atoms, "kana atoms");
  if (bytes.length !== spec.atoms * ATOM_LEN) {
    throw new RangeError("kana atoms length");
  }
  const data = new Uint8Array(spec.dataLen);
  data.set(bytes);
  const check = checkOf(tag, frame, spec, bytes);
  data[bytes.length] = check >>> 24;
  data[bytes.length + 1] = (check >>> 16) & 0xff;
  data[bytes.length + 2] = (check >>> 8) & 0xff;
  data[bytes.length + 3] = check & 0xff;
  return data;
}

/** Whether kana lane data (of the right length) checks out against `tag` and `frame`. */
function checks(tag, frame, spec, data) {
  const length = spec.atoms * ATOM_LEN;
  return checkOf(tag, frame, spec, data.subarray(0, length)) === readU32(data, length);
}

/**
 * The atoms of kana lane data whose check matches `header` and `lane`; `null` for data of the
 * wrong length or a check that does not match.
 *
 * @returns {{header: {tag: number, frame: number}, firstId: number, atoms: Uint8Array[]} | null}
 */
export function kanaPacket(header, lane, data) {
  const { tag, frame } = requireHeader(header);
  const spec = kanaLaneSpec(lane);
  const bytes = toBytes(data, "kana lane data");
  if (bytes.length !== spec.dataLen || !checks(tag, frame, spec, bytes)) {
    return null;
  }
  const atoms = [];
  for (let index = 0; index < spec.atoms; index += 1) {
    atoms.push(bytes.slice(index * ATOM_LEN, (index + 1) * ATOM_LEN));
  }
  return Object.freeze({
    header: Object.freeze({ tag, frame }),
    firstId: firstIdOf(frame, spec),
    atoms: Object.freeze(atoms),
  });
}

/**
 * Encodes kana lane data into the transmitted (whitened) codeword.
 *
 * @param {"P0" | "K0" | "P1" | "K1"} lane
 * @param {Uint8Array | ArrayBuffer | ArrayBufferView | number[]} data exactly the lane's data length
 * @returns {Uint8Array} the lane's codeword (37 or 149 bytes)
 */
export function encodeKanaLane(lane, data) {
  const spec = kanaLaneSpec(lane);
  const bytes = toBytes(data, "kana lane data");
  if (bytes.length !== spec.dataLen) {
    throw new RangeError("kana data length mismatch");
  }
  const word = spec.rs.encode(bytes);
  for (let index = 0; index < word.length; index += 1) {
    word[index] ^= spec.whitening[index];
  }
  return word;
}

/** Decodes a transmitted kana codeword: `{data, corrected}` or a negative status. */
function decodeStatus(spec, transmitted, erasures) {
  if (transmitted.length !== spec.wordLen) {
    return RS_INVALID_SHAPE;
  }
  const word = new Uint8Array(spec.wordLen);
  for (let index = 0; index < word.length; index += 1) {
    word[index] = transmitted[index] ^ spec.whitening[index];
  }
  const corrected = rsCorrect(spec.parityLen, word, erasures);
  if (corrected < 0) {
    return corrected;
  }
  return { data: word.slice(0, spec.dataLen), corrected };
}

/**
 * Decodes a transmitted kana codeword, returning its data and how many byte positions the
 * Reed-Solomon decoder rewrote. The check is not verified here (see {@link kanaPacket}).
 *
 * @param {readonly number[]} [erasures] byte positions the caller distrusts
 * @returns {{data: Uint8Array, corrected: number}}
 * @throws {PetalError} `rs_invalid_shape` or `rs_uncorrectable`
 */
export function decodeKanaLaneCounted(lane, transmitted, erasures = []) {
  const spec = kanaLaneSpec(lane);
  const bytes = toBytes(transmitted, "transmitted kana lane word");
  if (!Array.isArray(erasures)) {
    throw new TypeError("erasures must be an array of byte positions");
  }
  const result = decodeStatus(spec, bytes, erasures);
  if (result === RS_INVALID_SHAPE) throw new PetalError("rs_invalid_shape");
  if (result === RS_UNCORRECTABLE) throw new PetalError("rs_uncorrectable");
  return Object.freeze({ data: result.data, corrected: result.corrected });
}

// ---- tile symbols -------------------------------------------------------------------------------

/** Every tile light with glyph 0, then the pilots' fixed symbols, into `glyphs` and `light`. */
export function kanaPilotSymbolsInto(glyphs, light) {
  glyphs.fill(0);
  light.fill(1);
  for (let tile = 0; tile < KANA_TILE_COUNT; tile += 1) {
    const pilot = TILE_PILOT[tile];
    if (pilot < 0) continue;
    glyphs[tile] = KANA_PILOT_SYMBOLS[pilot][0];
    light[tile] = KANA_PILOT_SYMBOLS[pilot][1] ? 1 : 0;
  }
}

/**
 * Shows the transmitted codewords of band `band` on its data tiles, in `glyphs` and `light` (one
 * entry per tile): `polarity` (37 bytes; the data tiles beyond it are light) and `glyphWord`
 * (149 bytes). Arguments are validated by the caller.
 */
export function setKanaSymbolsInto(glyphs, light, band, polarity, glyphWord) {
  const tiles = KANA_DATA_TILE_LIST[band];
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    const tile = tiles[i];
    light[tile] = i < KANA_POLARITY_WORD * 8 ? (polarity[i >> 3] >> (7 - (i & 7))) & 1 : 1;
    const byte = glyphWord[i >> 1];
    glyphs[tile] = (i & 1) === 0 ? byte >> 4 : byte & 0x0f;
  }
}

/** Packs the polarity codeword band `band`'s data tiles show under `light` (one flag per tile). */
export function kanaPolarityWordOf(light, band) {
  const tiles = KANA_DATA_TILE_LIST[band];
  const word = new Uint8Array(KANA_POLARITY_WORD);
  for (let i = 0; i < KANA_POLARITY_WORD * 8; i += 1) {
    if (light[tiles[i]]) {
      word[i >> 3] |= 1 << (7 - (i & 7));
    }
  }
  return word;
}

/** Packs the glyph codeword band `band`'s data tiles show under `glyphs` (one symbol per tile). */
export function kanaGlyphWordOf(glyphs, band) {
  const tiles = KANA_DATA_TILE_LIST[band];
  const word = new Uint8Array(KANA_GLYPH_WORD);
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    const nibble = glyphs[tiles[i]] & 0x0f;
    word[i >> 1] |= (i & 1) === 0 ? nibble << 4 : nibble;
  }
  return word;
}

// ---- reading ------------------------------------------------------------------------------------

/** Gaussian blurs (sigma in canvas units) of the glyph templates; the pilots pick one per band. */
export const KANA_BLURS = Object.freeze([1.0, 1.6, 2.4, 3.4, 4.8]);
/**
 * The blur of the template the pilots are first searched with (3.4 units): coarse enough to find a
 * pilot on a 2-unit grid under any blur.
 */
const COARSE_BLUR = 3;
/** Step of the coarse pilot search in canvas units. */
const COARSE_STEP = 2.0;
/** Samples per tile side: points `(i + 1/2) * 25 / 12` units from the tile's top-left corner. */
export const KANA_GRID = 12;
/** Samples per tile side in the coarse pilot search: points `(i + 1/2) * 25 / 6`. */
export const KANA_COARSE_GRID = 6;
/** Template raster step in canvas units. */
const RASTER_STEP = 0.5;
/** The raster starts this far outside the tile square, so blur reaches in from the gutter. */
const RASTER_MARGIN = 4.0;
/** Raster side in steps. */
const RASTER_SIDE = 67;
/** A pilot whose coarse correlation is below this is not followed further. */
const PILOT_COARSE_MIN = 0.35;
/** A pilot whose final correlation is below this is not used. */
const PILOT_MIN = 0.5;

const POINTS = KANA_GRID * KANA_GRID;
const COARSE_POINTS = KANA_COARSE_GRID * KANA_COARSE_GRID;
const HALF_TILE = KANA_TILE / 2;
const REFINE_FINE = Object.freeze([1.0, 0.5, 0.25]);

/** Tile-local coordinate of grid index `i` on either axis of a grid of `side` points. */
function gridPoint(i, side) {
  return ((i + 0.5) * KANA_TILE) / side;
}

/** The fine grid's offsets from the tile centre on either axis. */
const FINE_OFFSETS = Float64Array.from({ length: KANA_GRID }, (_, i) => gridPoint(i, KANA_GRID) - HALF_TILE);
// Exclude the two outer rows and columns on each side, retaining the original sample spacing.
const INNER_OFFSETS = FINE_OFFSETS.subarray(2, -2);
/** The coarse grid's offsets from the tile centre on either axis. */
const COARSE_OFFSETS = Float64Array.from({ length: KANA_COARSE_GRID }, (_, i) => gridPoint(i, KANA_COARSE_GRID) - HALF_TILE);

/**
 * Coverage on the template raster: raster point `a` is at `-4 + a / 2` units; each value is the
 * share of its 4 x 4 sub-points `(m - 1.5) / 8` units around it that `covered` holds.
 */
function raster(covered) {
  const table = new Float64Array(RASTER_SIDE * RASTER_SIDE);
  for (let b = 0; b < RASTER_SIDE; b += 1) {
    for (let a = 0; a < RASTER_SIDE; a += 1) {
      const u0 = -RASTER_MARGIN + a * RASTER_STEP;
      const v0 = -RASTER_MARGIN + b * RASTER_STEP;
      let hits = 0;
      for (let n = 0; n < 4; n += 1) {
        for (let m = 0; m < 4; m += 1) {
          if (covered(u0 + (m - 1.5) / 8, v0 + (n - 1.5) / 8)) {
            hits += 1;
          }
        }
      }
      table[b * RASTER_SIDE + a] = hits / 16;
    }
  }
  return table;
}

// Only raster columns and rows that participate in bilinear interpolation
// need a blurred value. The coarse probe shares one blur with the fine grid.
function sampledIndices(sides) {
  const used = new Uint8Array(RASTER_SIDE);
  for (const side of sides) {
    for (let i = 0; i < side; i += 1) {
      const at = Math.floor((gridPoint(i, side) + RASTER_MARGIN) / RASTER_STEP);
      used[at] = 1;
      used[at + 1] = 1;
    }
  }
  return Array.from(used.keys()).filter((i) => used[i]);
}

const FINE_INDICES = sampledIndices([KANA_GRID]);
const BOTH_INDICES = sampledIndices([KANA_GRID, KANA_COARSE_GRID]);

/** Separable Gaussian blur, rows first, with zero beyond the raster. */
function blurRaster(table, sigma, indices) {
  const reach = Math.ceil((3 * sigma) / RASTER_STEP);
  const weights = new Float64Array(2 * reach + 1);
  let sum = -0;
  for (let k = -reach; k <= reach; k += 1) {
    const d = k * RASTER_STEP;
    weights[k + reach] = Math.exp(-(d * d) / (2 * sigma * sigma));
    sum += weights[k + reach];
  }
  for (let index = 0; index < weights.length; index += 1) {
    weights[index] /= sum;
  }
  const pass = (source, alongRows) => {
    const out = new Float64Array(RASTER_SIDE * RASTER_SIDE);
    // The horizontal pass needs every row at the sampled columns. The
    // vertical pass then needs only the sampled rows at those columns.
    const rows = alongRows ? RASTER_SIDE : indices.length;
    const stride = alongRows ? 1 : RASTER_SIDE;
    for (let row = 0; row < rows; row += 1) {
      const b = alongRows ? row : indices[row];
      for (const a of indices) {
        const center = alongRows ? a : b;
        const first = Math.max(-reach, -center);
        const last = Math.min(reach, RASTER_SIDE - 1 - center);
        const at = b * RASTER_SIDE + a;
        let acc = 0;
        for (let k = first; k <= last; k += 1) {
          acc += weights[k + reach] * source[at + k * stride];
        }
        out[at] = acc;
      }
    }
    return out;
  };
  return pass(pass(table, true), false);
}

/** A blurred raster at the `side x side` grid points (bilinear), mean-centred. */
function sampleRaster(table, side) {
  const out = new Float64Array(side * side);
  for (let j = 0; j < side; j += 1) {
    for (let i = 0; i < side; i += 1) {
      const fa = (gridPoint(i, side) + RASTER_MARGIN) / RASTER_STEP;
      const fb = (gridPoint(j, side) + RASTER_MARGIN) / RASTER_STEP;
      const a0 = Math.floor(fa);
      const b0 = Math.floor(fb);
      const ta = fa - a0;
      const tb = fb - b0;
      const at = (a, b) => table[b * RASTER_SIDE + a];
      const top = at(a0, b0) * (1 - ta) + at(a0 + 1, b0) * ta;
      const bottom = at(a0, b0 + 1) * (1 - ta) + at(a0 + 1, b0 + 1) * ta;
      out[j * side + i] = top * (1 - tb) + bottom * tb;
    }
  }
  let sum = -0;
  for (let p = 0; p < out.length; p += 1) sum += out[p];
  const mean = sum / out.length;
  for (let p = 0; p < out.length; p += 1) out[p] -= mean;
  return out;
}

/** The length of a vector, at least `1e-12`. */
function norm(values) {
  let sum = -0;
  for (let p = 0; p < values.length; p += 1) sum += values[p] * values[p];
  return fmax(Math.sqrt(sum), 1e-12);
}

/** A vector scaled by `1 / length`. */
function scaled(values, length) {
  return values.map((value) => value / length);
}

/** The light-tile template of a glyph: the inside less the ink, point by point. */
function less(inside, ink) {
  return inside.map((value, p) => value - ink[p]);
}

let kanaTables = null;

/**
 * The templates of every blur at the `KANA_GRID` points, each mean-centred: the tile's inside,
 * every glyph's ink (a dark tile's template), and every glyph's light-tile template (inside less
 * ink), with the lengths of the dark and light templates and both as unit vectors; and the coarse
 * templates of every glyph under `COARSE_BLUR` at the `KANA_COARSE_GRID` points, unit length.
 * Built on first use (it takes a moment on a phone core).
 */
function tables() {
  if (kanaTables === null) {
    const inside = raster(kanaInside);
    const inks = Array.from({ length: GLYPH_COUNT }, (_, glyph) => raster((u, v) => kanaInkedAt(glyph, u, v)));
    const coarse = { light: [], dark: [] };
    const blurs = KANA_BLURS.map((sigma, index) => {
      const indices = index === COARSE_BLUR ? BOTH_INDICES : FINE_INDICES;
      const insideBlurred = blurRaster(inside, sigma, indices);
      const insidePoints = sampleRaster(insideBlurred, KANA_GRID);
      const t = {
        inside: insidePoints,
        ink: [],
        lightNorm: new Float64Array(GLYPH_COUNT),
        darkNorm: new Float64Array(GLYPH_COUNT),
        light: [],
        dark: [],
      };
      for (let glyph = 0; glyph < GLYPH_COUNT; glyph += 1) {
        const inkBlurred = blurRaster(inks[glyph], sigma, indices);
        const inkPoints = sampleRaster(inkBlurred, KANA_GRID);
        const light = less(insidePoints, inkPoints);
        t.lightNorm[glyph] = norm(light);
        t.darkNorm[glyph] = norm(inkPoints);
        t.light.push(scaled(light, t.lightNorm[glyph]));
        t.dark.push(scaled(inkPoints, t.darkNorm[glyph]));
        t.ink.push(inkPoints);
        if (index === COARSE_BLUR) {
          const coarseInside = sampleRaster(insideBlurred, KANA_COARSE_GRID);
          const coarseInk = sampleRaster(inkBlurred, KANA_COARSE_GRID);
          const coarseLight = less(coarseInside, coarseInk);
          coarse.light.push(scaled(coarseLight, norm(coarseLight)));
          coarse.dark.push(scaled(coarseInk, norm(coarseInk)));
        }
      }
      return t;
    });
    kanaTables = { blurs, coarse };
  }
  return kanaTables;
}

function requireGlyphIndex(glyph) {
  requireIndex(glyph, "glyph");
  if (glyph >= GLYPH_COUNT) {
    throw new RangeError("glyph out of range");
  }
  return glyph;
}

function requireGridPoint(i, side) {
  requireIndex(i, "grid index");
  if (i >= side) {
    throw new RangeError("grid point out of range");
  }
  return i;
}

/**
 * The template value of `glyph` (a light or dark tile) under blur `blur` (an index into
 * `KANA_BLURS`) at grid point `(i, j)` of the 12 x 12 grid, mean-centred and scaled to unit length:
 * what conformance tests compare an SDK's tables with.
 */
export function kanaTemplateProbe(blur, glyph, light, i, j) {
  requireIndex(blur, "blur index");
  if (blur >= KANA_BLURS.length) {
    throw new RangeError("blur index out of range");
  }
  requireGlyphIndex(glyph);
  requireGridPoint(i, KANA_GRID);
  requireGridPoint(j, KANA_GRID);
  const t = tables().blurs[blur];
  return (light ? t.light : t.dark)[glyph][j * KANA_GRID + i];
}

/**
 * The coarse template value of `glyph` (a light or dark tile) at grid point `(i, j)` of the 6 x 6
 * coarse grid: what conformance tests compare an SDK's tables with.
 */
export function kanaCoarseTemplateProbe(glyph, light, i, j) {
  requireGlyphIndex(glyph);
  requireGridPoint(i, KANA_COARSE_GRID);
  requireGridPoint(j, KANA_COARSE_GRID);
  const coarse = tables().coarse;
  return (light ? coarse.light : coarse.dark)[glyph][j * KANA_COARSE_GRID + i];
}

// Scratch of the reader, reused by every read.
const POINT = new Float64Array(2);
const FINE_SAMPLES = new Float64Array(POINTS);
const COARSE_SAMPLES = new Float64Array(COARSE_POINTS);
/** The mean and energy of the last `sampleTile`. */
let tileMean = 0;
let tileEnergy = 0;
/** The best shift of the last pilot search and its correlation. */
let bestX = 0;
let bestY = 0;
let bestScore = 0;
// pilots kept after the coarse search, then found
const COARSE_TILE = new Uint16Array(KANA_PILOTS);
const COARSE_X = new Float64Array(KANA_PILOTS);
const COARSE_Y = new Float64Array(KANA_PILOTS);
const FOUND_CENTRE_X = new Float64Array(KANA_PILOTS);
const FOUND_CENTRE_Y = new Float64Array(KANA_PILOTS);
const FOUND_SHIFT_X = new Float64Array(KANA_PILOTS);
const FOUND_SHIFT_Y = new Float64Array(KANA_PILOTS);
const FOUND_LEVEL = new Float64Array(KANA_PILOTS);
const FOUND_LIGHT = new Uint8Array(KANA_PILOTS);
// the band's shift field and level lines
const FIELD_X = new Float64Array(3);
const FIELD_Y = new Float64Array(3);
let fieldCentre = 0;
const SHIFT = new Float64Array(2);
const LINE_X = new Float64Array(KANA_PILOTS);
const LINE_Y = new Float64Array(KANA_PILOTS);
const LINE = new Float64Array(2);
// the band's readings, in data order
const TILE_READ = new Uint8Array(KANA_DATA_TILES);
const TILE_MEAN = new Float64Array(KANA_DATA_TILES);
const TILE_LIGHT = new Uint8Array(KANA_DATA_TILES);
const TILE_MARGIN = new Float64Array(KANA_DATA_TILES);
const TILE_GLYPH = new Uint8Array(KANA_DATA_TILES);
const TILE_LEAD = new Float64Array(KANA_DATA_TILES);
const SCORES = new Float64Array(GLYPH_COUNT);
const GLYPH_CHOICE = { glyph: 0, confidence: 0 };
// Retain both sets of correlations for a single band. The first read uses their maxima.
const LIGHT_SCORES = new Float64Array(KANA_DATA_TILES * GLYPH_COUNT);
const DARK_SCORES = new Float64Array(KANA_DATA_TILES * GLYPH_COUNT);
let bandBlur = 0;
let bandPilots = 0;

/** Maps canvas `(x, y)` through `pose` (exactly as `PetalPose.apply`) into `POINT`. */
function applyPose(pose, x, y) {
  const m = pose._m;
  const w = m[6] * x + m[7] * y + m[8];
  let px = (m[0] * x + m[1] * y + m[2]) / w;
  let py = (m[3] * x + m[4] * y + m[5]) / w;
  const k = pose.distortion;
  if (k !== 0) {
    const dx = px - pose._cx;
    const dy = py - pose._cy;
    const factor = 1 + (k * (dx * dx + dy * dy)) / pose.scale2;
    px = pose._cx + dx * factor;
    py = pose._cy + dy * factor;
  }
  POINT[0] = px;
  POINT[1] = py;
}

/**
 * Samples the tile whose top-left corner is `(x, y)` (square coordinates), moved by
 * `(shiftX, shiftY)`, at the grid points `offsets` into `out`: the pose maps the tile's centre `o`
 * and the points one unit to its right and below it (`o + u`, `o + v`), and grid point `(a, b)` from
 * the centre is sampled at `(o + b v) + a u`. Returns the sum of the raw samples.
 */
function sampleGrid(image, pose, x, y, shiftX, shiftY, offsets, out) {
  const cx = x + HALF_TILE + shiftX;
  const cy = y + HALF_TILE + shiftY;
  applyPose(pose, cx, cy);
  const ox = POINT[0];
  const oy = POINT[1];
  applyPose(pose, cx + 1, cy);
  const ux = POINT[0] - ox;
  const uy = POINT[1] - oy;
  applyPose(pose, cx, cy + 1);
  const vx = POINT[0] - ox;
  const vy = POINT[1] - oy;
  const { data, width, height } = image;
  const side = offsets.length;
  let sum = 0;
  let index = 0;
  for (let j = 0; j < side; j += 1) {
    const b = offsets[j];
    const rowX = ox + b * vx;
    const rowY = oy + b * vy;
    for (let i = 0; i < side; i += 1) {
      const a = offsets[i];
      const value = sampleLuma(data, width, height, rowX + a * ux, rowY + a * uy);
      out[index] = value;
      sum += value;
      index += 1;
    }
  }
  return sum;
}

/** Centre the samples and keep the mean and energy for the template reader. */
function sampleTile(image, pose, x, y, shiftX, shiftY, offsets, out) {
  const index = offsets.length * offsets.length;
  const mean = sampleGrid(image, pose, x, y, shiftX, shiftY, offsets, out) / index;
  let energy = 0;
  for (let k = 0; k < index; k += 1) {
    const value = out[k] - mean;
    out[k] = value;
    energy += value * value;
  }
  tileMean = mean;
  tileEnergy = energy;
}

/** The dot product of `samples` with `template` (both `template.length` long). */
function dot(samples, template) {
  let sum = -0;
  for (let k = 0; k < template.length; k += 1) {
    sum += samples[k] * template[k];
  }
  return sum;
}

/** Correlation of mean-centred samples of energy `energy` with a unit, mean-centred template. */
function correlate(samples, energy, template) {
  if (energy <= 1e-9) {
    return 0;
  }
  return dot(samples, template) / Math.sqrt(energy);
}

/** Whether every corner of tile `tile` maps inside the image. */
function tileInImage(image, pose, tile) {
  const x = TILE_X[tile];
  const y = TILE_Y[tile];
  for (let corner = 0; corner < 4; corner += 1) {
    // (0, 0), (25, 0), (0, 25), (25, 25)
    applyPose(pose, x + ((corner & 1) === 1 ? KANA_TILE : 0), y + (corner >= 2 ? KANA_TILE : 0));
    const px = POINT[0];
    const py = POINT[1];
    if (!(px >= 0 && py >= 0 && px < image.width && py < image.height)) {
      return false;
    }
  }
  return true;
}

/**
 * How far (canvas units) the pose can miss a pilot centred `y` units down the square (negative
 * above it): 4 units at the square's edge, growing by 10 over a band's 290-unit height, because a
 * lens's distortion grows away from the square the pose was fitted to.
 */
function pilotReach(y) {
  const beyond = y < 0 ? -y : y - CANVAS;
  return 4 + 10 * fmin(fmax(beyond, 0) / 290, 1.2);
}

// Centre first, then surrounding patches in refinePilot order.
const PILOT_OFFSETS = [[0, 0], [-1, -1], [0, -1], [1, -1], [-1, 0], [1, 0], [-1, 1], [0, 1], [1, 1]];

// Every blur is evaluated at the same nine offsets from each pilot's coarse
// location. Sample each image patch once and compare it with all five
// templates. The score for each blur still accumulates in pilot order.
function bestPilotBlur(image, pose, count) {
  const blurs = tables().blurs;
  const sums = new Float64Array(blurs.length).fill(-0);
  const maxima = new Float64Array(blurs.length);
  for (let c = 0; c < count; c += 1) {
    const tile = COARSE_TILE[c];
    const [glyph, light] = KANA_PILOT_SYMBOLS[TILE_PILOT[tile]];
    for (let position = 0; position < PILOT_OFFSETS.length; position += 1) {
      const [dx, dy] = PILOT_OFFSETS[position];
      const x = COARSE_X[c] + dx;
      const y = COARSE_Y[c] + dy;
      sampleTile(image, pose, TILE_X[tile], TILE_Y[tile], x, y, FINE_OFFSETS, FINE_SAMPLES);
      for (let i = 0; i < blurs.length; i += 1) {
        const template = light ? blurs[i].light[glyph] : blurs[i].dark[glyph];
        const score = correlate(FINE_SAMPLES, tileEnergy, template);
        if (position === 0 || score > maxima[i]) maxima[i] = score;
      }
    }
    for (let i = 0; i < blurs.length; i += 1) sums[i] += maxima[i];
  }
  let blur = 0;
  let best = -Number.MAX_VALUE;
  for (let i = 0; i < blurs.length; i += 1) {
    if (sums[i] > best) {
      blur = i;
      best = sums[i];
    }
  }
  return blur;
}

/** The correlation of pilot tile `tile`'s samples, moved by `(shiftX, shiftY)`, with its template under blur `blur`. */
function pilotScore(image, pose, tile, blur, shiftX, shiftY) {
  const pilot = TILE_PILOT[tile];
  if (pilot < 0) {
    return -Number.MAX_VALUE;
  }
  const symbol = KANA_PILOT_SYMBOLS[pilot];
  sampleTile(image, pose, TILE_X[tile], TILE_Y[tile], shiftX, shiftY, FINE_OFFSETS, FINE_SAMPLES);
  const t = tables().blurs[blur];
  return correlate(FINE_SAMPLES, tileEnergy, symbol[1] ? t.light[symbol[0]] : t.dark[symbol[0]]);
}

/**
 * Coarse search of pilot tile `tile`: shifts on a `COARSE_STEP` grid within its `pilotReach`
 * (`dy` outer, `dx` inner, both ascending), sampled on the coarse grid under the coarse template;
 * leaves the best shift in `bestX`, `bestY` and its correlation in `bestScore`.
 */
function coarsePilot(image, pose, tile) {
  const symbol = KANA_PILOT_SYMBOLS[TILE_PILOT[tile]];
  const coarse = tables().coarse;
  const template = symbol[1] ? coarse.light[symbol[0]] : coarse.dark[symbol[0]];
  const steps = Math.floor(pilotReach(TILE_Y[tile] + HALF_TILE) / COARSE_STEP);
  let bx = 0;
  let by = 0;
  let best = -Number.MAX_VALUE;
  for (let dy = -steps; dy <= steps; dy += 1) {
    for (let dx = -steps; dx <= steps; dx += 1) {
      const sx = COARSE_STEP * dx;
      const sy = COARSE_STEP * dy;
      sampleTile(image, pose, TILE_X[tile], TILE_Y[tile], sx, sy, COARSE_OFFSETS, COARSE_SAMPLES);
      const score = correlate(COARSE_SAMPLES, tileEnergy, template);
      if (score > best) {
        bx = sx;
        by = sy;
        best = score;
      }
    }
  }
  bestX = bx;
  bestY = by;
  bestScore = best;
}

/**
 * Refines a pilot's shift under blur `blur`: the best of the shifts one step around it, for steps of
 * `steps` in turn (ties keep the earlier); leaves the result in `bestX`, `bestY` and `bestScore`.
 */
function refinePilot(image, pose, tile, blur, startX, startY, steps) {
  let bx = startX;
  let by = startY;
  let best = pilotScore(image, pose, tile, blur, startX, startY);
  for (const step of steps) {
    const centreX = bx;
    const centreY = by;
    for (let dy = -1; dy <= 1; dy += 1) {
      for (let dx = -1; dx <= 1; dx += 1) {
        if (dx === 0 && dy === 0) {
          continue;
        }
        const sx = centreX + step * dx;
        const sy = centreY + step * dy;
        const score = pilotScore(image, pose, tile, blur, sx, sy);
        if (score > best) {
          bx = sx;
          by = sy;
          best = score;
        }
      }
    }
  }
  bestX = bx;
  bestY = by;
  bestScore = best;
}

/**
 * Solves the 3 x 3 system `m x = r` by Gauss-Jordan elimination with partial pivoting (of equal
 * pivots the last wins, as Rust's `max_by` picks); `null` when a pivot is below `1e-9`.
 */
function solve3(normal, right) {
  const m = normal.map((row) => row.slice());
  const r = right.slice();
  for (let col = 0; col < 3; col += 1) {
    let pivot = col;
    for (let row = col + 1; row < 3; row += 1) {
      if (totalCmp(Math.abs(m[row][col]), Math.abs(m[pivot][col])) >= 0) {
        pivot = row;
      }
    }
    if (Math.abs(m[pivot][col]) < 1e-9) {
      return null;
    }
    const swapRow = m[col];
    m[col] = m[pivot];
    m[pivot] = swapRow;
    const swapValue = r[col];
    r[col] = r[pivot];
    r[pivot] = swapValue;
    for (let row = 0; row < 3; row += 1) {
      if (row === col) {
        continue;
      }
      const factor = m[row][col] / m[col][col];
      const pivotRow = m[col];
      for (let k = col; k < 3; k += 1) {
        m[row][k] -= factor * pivotRow[k];
      }
      r[row] -= factor * r[col];
    }
  }
  return [r[0] / m[0][0], r[1] / m[1][1], r[2] / m[2][2]];
}

/**
 * Fits the band's shift field to the `count` found pilots: per axis an affine function of the tile
 * centre (`x` scaled by 512 around the square's middle, `y` by 145 around the pilots' mean) by least
 * squares, or their mean shift when fewer than three pilots fit one.
 */
function fitShiftField(count) {
  let sumY = -0;
  for (let p = 0; p < count; p += 1) sumY += FOUND_CENTRE_Y[p];
  fieldCentre = sumY / count;
  let meanX = -0;
  for (let p = 0; p < count; p += 1) meanX += FOUND_SHIFT_X[p];
  let meanY = -0;
  for (let p = 0; p < count; p += 1) meanY += FOUND_SHIFT_Y[p];
  FIELD_X[0] = meanX / count;
  FIELD_X[1] = 0;
  FIELD_X[2] = 0;
  FIELD_Y[0] = meanY / count;
  FIELD_Y[1] = 0;
  FIELD_Y[2] = 0;
  if (count < 3) {
    return;
  }
  const normal = [
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
  ];
  const rightX = [0, 0, 0];
  const rightY = [0, 0, 0];
  const basis = [1, 0, 0];
  for (let p = 0; p < count; p += 1) {
    basis[1] = (FOUND_CENTRE_X[p] - CANVAS / 2) / 512;
    basis[2] = (FOUND_CENTRE_Y[p] - fieldCentre) / 145;
    for (let i = 0; i < 3; i += 1) {
      for (let j = 0; j < 3; j += 1) {
        normal[i][j] += basis[i] * basis[j];
      }
      rightX[i] += basis[i] * FOUND_SHIFT_X[p];
      rightY[i] += basis[i] * FOUND_SHIFT_Y[p];
    }
  }
  const x = solve3(normal, rightX);
  const y = solve3(normal, rightY);
  if (x === null || y === null) {
    return;
  }
  FIELD_X.set(x);
  FIELD_Y.set(y);
}

/** The shift of the band's field at the tile centre `(x, y)`, into `SHIFT`. */
function shiftAt(x, y) {
  const b1 = (x - CANVAS / 2) / 512;
  const b2 = (y - fieldCentre) / 145;
  SHIFT[0] = FIELD_X[0] * 1 + FIELD_X[1] * b1 + FIELD_X[2] * b2;
  SHIFT[1] = FIELD_Y[0] * 1 + FIELD_Y[1] * b1 + FIELD_Y[2] * b2;
}

/**
 * A level that varies linearly across the band, fitted by least squares to the levels of the
 * light (`light`) or dark found pilots against `(x - 512) / 512`; a constant when the pilots do not
 * spread. Leaves `[intercept, slope]` in `LINE`; `false` without such pilots.
 */
function levelLine(count, light) {
  let n = 0;
  for (let p = 0; p < count; p += 1) {
    if ((FOUND_LIGHT[p] === 1) !== light) continue;
    LINE_X[n] = (FOUND_CENTRE_X[p] - CANVAS / 2) / 512;
    LINE_Y[n] = FOUND_LEVEL[p];
    n += 1;
  }
  if (n === 0) {
    return false;
  }
  let sx = -0;
  for (let p = 0; p < n; p += 1) sx += LINE_X[p];
  const mx = sx / n;
  let sy = -0;
  for (let p = 0; p < n; p += 1) sy += LINE_Y[p];
  const my = sy / n;
  let sxx = -0;
  for (let p = 0; p < n; p += 1) sxx += (LINE_X[p] - mx) * (LINE_X[p] - mx);
  if (sxx < 1e-6) {
    LINE[0] = my;
    LINE[1] = 0;
    return true;
  }
  let sxy = -0;
  for (let p = 0; p < n; p += 1) sxy += (LINE_X[p] - mx) * (LINE_Y[p] - my);
  const slope = sxy / sxx;
  LINE[0] = my - slope * mx;
  LINE[1] = slope;
  return true;
}

/** Rust `f64::midpoint`: `(a + b) / 2` without overflow. */
function midpoint(a, b) {
  const low = 2 * 2.2250738585072014e-308;
  const high = Number.MAX_VALUE / 2;
  const absA = Math.abs(a);
  const absB = Math.abs(b);
  if (absA <= high && absB <= high) {
    return (a + b) / 2;
  }
  if (absA < low) {
    return a + b / 2;
  }
  if (absB < low) {
    return a / 2 + b;
  }
  return a / 2 + b / 2;
}

/**
 * Reads band `band`'s data tiles into the reader's tile buffers (`TILE_READ` ... `TILE_LEAD`, the
 * band's blur index in `bandBlur` and its pilots in `bandPilots`); `false` when fewer than two
 * pilots are found or the pilots show no contrast between light and dark tiles.
 */
function observeInto(image, pose, band) {
  // coarse search of every pilot in view
  const pilotTiles = KANA_PILOT_TILE_LIST[band];
  let coarseCount = 0;
  for (let p = 0; p < KANA_PILOTS; p += 1) {
    const tile = pilotTiles[p];
    if (!tileInImage(image, pose, tile)) continue;
    coarsePilot(image, pose, tile);
    if (bestScore >= PILOT_COARSE_MIN) {
      COARSE_TILE[coarseCount] = tile;
      COARSE_X[coarseCount] = bestX;
      COARSE_Y[coarseCount] = bestY;
      coarseCount += 1;
    }
  }
  if (coarseCount < 2) {
    return false;
  }
  // the blur under which the pilots, each at its best shift within a unit, correlate best
  const blur = bestPilotBlur(image, pose, coarseCount);
  let found = 0;
  for (let c = 0; c < coarseCount; c += 1) {
    const tile = COARSE_TILE[c];
    refinePilot(image, pose, tile, blur, COARSE_X[c], COARSE_Y[c], REFINE_FINE);
    if (bestScore < PILOT_MIN) continue;
    const shiftX = bestX;
    const shiftY = bestY;
    sampleTile(image, pose, TILE_X[tile], TILE_Y[tile], shiftX, shiftY, FINE_OFFSETS, FINE_SAMPLES);
    FOUND_CENTRE_X[found] = TILE_X[tile] + HALF_TILE;
    FOUND_CENTRE_Y[found] = TILE_Y[tile] + HALF_TILE;
    FOUND_SHIFT_X[found] = shiftX;
    FOUND_SHIFT_Y[found] = shiftY;
    FOUND_LEVEL[found] = tileMean;
    FOUND_LIGHT[found] = KANA_PILOT_SYMBOLS[TILE_PILOT[tile]][1] ? 1 : 0;
    found += 1;
  }
  if (found < 2) {
    return false;
  }
  fitShiftField(found);
  if (!levelLine(found, true)) {
    return false;
  }
  const lightIntercept = LINE[0];
  const lightSlope = LINE[1];
  if (!levelLine(found, false)) {
    return false;
  }
  const darkIntercept = LINE[0];
  const darkSlope = LINE[1];
  const t = tables().blurs[blur];
  const tiles = KANA_DATA_TILE_LIST[band];
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    const tile = tiles[i];
    TILE_READ[i] = 0;
    if (!tileInImage(image, pose, tile)) continue;
    const centreX = TILE_X[tile] + HALF_TILE;
    const centreY = TILE_Y[tile] + HALF_TILE;
    shiftAt(centreX, centreY);
    sampleTile(image, pose, TILE_X[tile], TILE_Y[tile], SHIFT[0], SHIFT[1], FINE_OFFSETS, FINE_SAMPLES);
    const mean = tileMean;
    const energy = tileEnergy;
    const x = (centreX - CANVAS / 2) / 512;
    const high = lightIntercept + lightSlope * x;
    const low = darkIntercept + darkSlope * x;
    const half = (high - low) / 2;
    if (half <= 1) continue;
    const threshold = midpoint(high, low);
    // a light template is the inside less the ink, so one dot product with the inside and one
    // with each glyph's ink give both polarities' correlations
    const offset = i * GLYPH_COUNT;
    if (energy > 1e-9) {
      const root = Math.sqrt(energy);
      const inside = dot(FINE_SAMPLES, t.inside);
      for (let glyph = 0; glyph < GLYPH_COUNT; glyph += 1) {
        const ink = dot(FINE_SAMPLES, t.ink[glyph]);
        const light = (inside - ink) / t.lightNorm[glyph] / root;
        const dark = ink / t.darkNorm[glyph] / root;
        LIGHT_SCORES[offset + glyph] = light;
        DARK_SCORES[offset + glyph] = dark;
        SCORES[glyph] = fmax(light, dark);
      }
    } else {
      SCORES.fill(0);
      LIGHT_SCORES.fill(0, offset, offset + GLYPH_COUNT);
      DARK_SCORES.fill(0, offset, offset + GLYPH_COUNT);
    }
    let first = 0;
    for (let glyph = 1; glyph < GLYPH_COUNT; glyph += 1) {
      if (SCORES[glyph] > SCORES[first]) first = glyph;
    }
    let second = -Number.MAX_VALUE;
    for (let glyph = 0; glyph < GLYPH_COUNT; glyph += 1) {
      if (glyph !== first) second = fmax(second, SCORES[glyph]);
    }
    TILE_READ[i] = 1;
    TILE_MEAN[i] = mean;
    TILE_LIGHT[i] = mean > threshold ? 1 : 0;
    TILE_MARGIN[i] = Math.abs(mean - threshold) / half;
    TILE_GLYPH[i] = first;
    TILE_LEAD[i] = SCORES[first] - second;
  }
  bandBlur = blur;
  bandPilots = found;
  return true;
}

const POLARITY_ERASURES = [0, 2, 4, 5, 8, 13];
const RECLUSTERED_ERASURES = [0, 7, 13];
const GLYPH_ERASURES = [0, 4, 8, 11, 16];
const SOFT_ERASURES = [7, 15, 23, 29];

/** Try only the specified erasure schedule, sorting on first failure for clean reads. */
function decodeKanaWord(spec, header, word, confidence, retry = false) {
  const frames = retry && spec.glyph
    ? [header.frame]
    : [header.frame, (header.frame + 1) & 0xffff, (header.frame - 1) & 0xffff];
  const counts = spec.glyph
    ? (retry ? SOFT_ERASURES : GLYPH_ERASURES)
    : (retry ? RECLUSTERED_ERASURES : POLARITY_ERASURES);
  let order;
  for (const erasures of counts) {
    if (erasures && !order) {
      order = Array.from(word.keys());
      order.sort((a, b) => totalCmp(confidence[a], confidence[b]));
    }
    const positions = erasures ? order.slice(0, erasures) : [];
    // The words are private reader scratch buffers. Each retry erases a superset.
    for (const position of positions) word[position] = 0;
    const result = decodeStatus(spec, word, positions);
    if (typeof result === "number") continue;
    for (const frame of frames) {
      if (checks(header.tag, frame, spec, result.data)) {
        return Object.freeze({
          data: result.data,
          corrected: result.corrected,
          erasures: positions.length,
          header: Object.freeze({ tag: header.tag, frame }),
        });
      }
    }
  }
  return null;
}

/** Re-centre and normalize each cropped template on the same 8 × 8 points as the retry. */
function innerTemplate(template) {
  const side = INNER_OFFSETS.length;
  const inner = new Float64Array(side * side);
  let sum = 0;
  for (let i = 0; i < inner.length; i += 1) {
    inner[i] = template[(Math.floor(i / side) + 2) * KANA_GRID + (i % side) + 2];
    sum += inner[i];
  }
  const mean = sum / inner.length;
  for (let i = 0; i < inner.length; i += 1) inner[i] -= mean;
  return scaled(inner, norm(inner));
}

// Centred sum and difference of opposing edges decaying as 4^(-distance)
// for the ordinary read and 3^(-distance) when accounting for neighbours.
const EDGE_PROFILES = [[38, -13, -25, -25, -13, 38], [341, 84, 16, -16, -84, -341]];
const NEIGHBOUR_PROFILES = [[23, -7, -16, -16, -7, 23], [121, 39, 9, -9, -39, -121]];

/** Pool the strongest blur's fine template and suppress light from neighbouring tiles. */
export function blurredTemplate(full, corrected = false) {
  const side = KANA_COARSE_GRID;
  const pooled = new Float64Array(COARSE_POINTS);
  for (let p = 0; p < COARSE_POINTS; p += 1) {
    const j = 2 * (Math.floor(p / side) * KANA_GRID + (p % side));
    pooled[p] = (full[j] + full[j + 1] + full[j + KANA_GRID] + full[j + KANA_GRID + 1]) * 0.25;
  }
  if (corrected) {
    // Separable [1,3,1]/5 filter with the nearest sample repeated at each edge.
    for (const step of [1, side]) {
      const source = pooled.slice();
      for (let p = 0; p < COARSE_POINTS; p += 1) {
        const i = Math.floor(p / step) % side;
        const left = i === 0 ? source[p] : source[p - step];
        const right = i + 1 === side ? source[p] : source[p + step];
        pooled[p] = (left + 3 * source[p] + right) / 5;
      }
    }
  }
  let sum = 0;
  for (const value of pooled) sum += value;
  const mean = sum / COARSE_POINTS;
  for (let p = 0; p < COARSE_POINTS; p += 1) pooled[p] -= mean;
  const weights = pooled.slice();
  for (const axis of corrected ? NEIGHBOUR_PROFILES : EDGE_PROFILES) {
    let dx = 0;
    let dy = 0;
    for (let p = 0; p < COARSE_POINTS; p += 1) {
      dx += pooled[p] * axis[p % side];
      dy += pooled[p] * axis[Math.floor(p / side)];
    }
    const scale = (corrected ? 0.75 : 0.9375) / (side * dot(axis, axis));
    for (let p = 0; p < COARSE_POINTS; p += 1) {
      weights[p] -= (dx * axis[p % side] + dy * axis[Math.floor(p / side)]) * scale;
    }
  }
  return scaled(weights, Math.sqrt(dot(weights, pooled)));
}

/** Precompute score offsets for the 16 patterns of light neighbours. */
export function neighbourBias(templates, light) {
  const side = KANA_COARSE_GRID;
  const edge = Float64Array.from({ length: side }, (_, i) => 1 / 3 ** i);
  const profile = new Float64Array(COARSE_POINTS);
  return Array.from({ length: 16 }, (_, mask) => {
    for (let y = 0; y < side; y += 1) {
      for (let x = 0; x < side; x += 1) {
        let value = mask & 1 ? edge[x] : 0;
        if (mask & 2) value += edge[side - 1 - x];
        if (mask & 4) value += edge[y];
        if (mask & 8) value += edge[side - 1 - y];
        profile[y * side + x] = value * (light ? 12 : 18);
      }
    }
    return Float64Array.from(templates, (weights) => dot(profile, weights));
  });
}

/** Measure the raw gap between the two leading glyphs relative to sample energy. */
export function blurredGlyph(samples, energy, templates, choice, bias) {
  choice.glyph = 0;
  if (energy <= 1e-9) {
    choice.confidence = 0;
    return;
  }
  let best = -Infinity;
  let second = -Infinity;
  for (let g = 0; g < GLYPH_COUNT; g += 1) {
    const score = dot(samples, templates[g]) - (bias ? bias[g] : 0);
    if (score > best) {
      choice.glyph = g;
      second = best;
      best = score;
    } else if (score > second) {
      second = score;
    }
  }
  const gap = best - second;
  choice.confidence = (gap * gap) / (gap * gap + energy / (bias ? 16384 : 4096));
}

/** Estimate reliability from the full set of normalized template correlations. */
function softGlyph(scores, base, choice) {
  let first = 0;
  for (let g = 1; g < GLYPH_COUNT; g += 1) {
    if (scores[base + g] > scores[base + first]) first = g;
  }
  const best = scores[base + first];
  let mass = 0;
  for (let g = 0; g < GLYPH_COUNT; g += 1) {
    mass += Math.exp(((scores[base + g] - best) * 8) / (1.01 - best));
  }
  choice.glyph = first;
  choice.confidence = 1 / mass;
}

const LATTICE_STRIDE = KANA_COLUMNS + 2;
const LATTICE = new Int8Array((KANA_ROWS + 2) * LATTICE_STRIDE);
const NEIGHBOUR_MASKS = new Uint8Array(KANA_DATA_TILES);
let savedTiles;

function latticeCell(tile) {
  return (TILE_ROW[tile] + 1) * LATTICE_STRIDE + TILE_COLUMN[tile] + 1;
}

/** Include even the clipped tiles, using the verified polarity word and a dark padded border. */
export function neighbourMasks(band, signs, out) {
  LATTICE.fill(0);
  const pilots = KANA_PILOT_TILE_LIST[band];
  for (let p = 0; p < KANA_PILOTS; p += 1) {
    LATTICE[latticeCell(pilots[p])] = KANA_PILOT_SYMBOLS[p][1] ? 1 : 0;
  }
  const tiles = KANA_DATA_TILE_LIST[band];
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    LATTICE[latticeCell(tiles[i])] = i >= KANA_POLARITY_WORD * 8 ? 1 : (signs[i >> 3] >> (7 - (i & 7))) & 1;
  }
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    const p = latticeCell(tiles[i]);
    out[i] = LATTICE[p - 1] | (LATTICE[p + 1] << 1)
      | (LATTICE[p - LATTICE_STRIDE] << 2) | (LATTICE[p + LATTICE_STRIDE] << 3);
  }
}

/** Select the ordinary resample and the neighbour correction independently. */
function resampleGlyphs(band, header, signs, image, pose) {
  let missing = 0;
  let count = 0;
  let lead = 0;
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    if ((i & 1) && (!TILE_READ[i - 1] || !TILE_READ[i])) missing += 1;
    if (TILE_READ[i]) {
      count += 1;
      lead += TILE_LEAD[i];
    }
  }
  if (missing > KANA_GLYPH_PARITY || !count) return null;
  const blurred = bandBlur === KANA_BLURS.length - 1;
  const mean = lead / count;
  const ordinary = mean >= (blurred ? 3 / 64 : 0.06);
  const corrected = blurred && mean >= 11 / 256 && mean < 1 / 16;
  let saved;
  if (ordinary && corrected) {
    savedTiles ??= {
      samples: Array.from({ length: KANA_DATA_TILES }, () => new Float64Array(COARSE_POINTS)),
      energy: new Float64Array(KANA_DATA_TILES),
    };
    saved = savedTiles;
    saved.energy.fill(-1);
  }
  if (ordinary) {
    const result = recoverGlyphs(band, header, signs, image, pose, saved);
    if (result || !corrected) return result;
  }
  if (!corrected) return null;
  neighbourMasks(band, signs, NEIGHBOUR_MASKS);
  return recoverGlyphs(band, header, signs, image, pose, saved, NEIGHBOUR_MASKS);
}

/** A verified polarity codeword selects the correct templates, including parity tiles. */
function recoverGlyphs(band, header, signs, image, pose, saved, masks) {
  let inner;
  const blurred = image && bandBlur === KANA_BLURS.length - 1;
  const offsets = blurred ? COARSE_OFFSETS : INNER_OFFSETS;
  if (image) {
    const templates = tables().blurs[bandBlur];
    if (masks) {
      if (!templates.corrected) {
        const light = templates.light.map((full) => blurredTemplate(full, true));
        const dark = templates.dark.map((full) => blurredTemplate(full, true));
        templates.corrected = { light, dark, biases: [neighbourBias(dark, false), neighbourBias(light, true)] };
      }
      inner = templates.corrected;
    } else {
      const build = blurred ? (full) => blurredTemplate(full) : innerTemplate;
      templates.inner ??= { light: templates.light.map(build), dark: templates.dark.map(build) };
      inner = templates.inner;
    }
  }
  return softGlyphWord(band, header, signs, (i, light) => {
    const scores = light ? LIGHT_SCORES : DARK_SCORES;
    const base = i * GLYPH_COUNT;
    if (inner) {
      const samples = saved ? saved.samples[i] : FINE_SAMPLES;
      let energy = saved ? saved.energy[i] : -1;
      // The first attempt may have stopped early on high uncertainty.
      if (energy < 0) {
        const tile = KANA_DATA_TILE_LIST[band][i];
        const x = TILE_X[tile];
        const y = TILE_Y[tile];
        shiftAt(x + HALF_TILE, y + HALF_TILE);
        sampleTile(image, pose, x, y, SHIFT[0] / 2, SHIFT[1] / 2, offsets, samples);
        energy = tileEnergy;
        if (saved) saved.energy[i] = energy;
      }
      const templates = light ? inner.light : inner.dark;
      if (blurred) {
        const bias = masks ? inner.biases[light ? 1 : 0][masks[i]] : undefined;
        blurredGlyph(samples, energy, templates, GLYPH_CHOICE, bias);
      } else {
        for (let g = 0; g < GLYPH_COUNT; g += 1) {
          scores[base + g] = correlate(samples, energy, templates[g]);
        }
      }
    }
    if (!blurred) softGlyph(scores, base, GLYPH_CHOICE);
  });
}

function verifiedLight(signs, i) {
  return i >= KANA_POLARITY_WORD * 8 || ((signs[i >> 3] >> (7 - (i & 7))) & 1) !== 0;
}

/** Both readers use the same erasure ranking and exact verified frame check. */
function softGlyphWord(band, header, signs, classify, retry, predictionLimit = 48) {
  GLYPHS.fill(0);
  GLYPH_CONFIDENCE.fill(1);
  let uncertainty = 0;
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    const index = i >> 1;
    if (TILE_READ[i]) {
      classify(i, verifiedLight(signs, i));
      GLYPHS[index] |= (i & 1) === 0 ? GLYPH_CHOICE.glyph << 4 : GLYPH_CHOICE.glyph;
      GLYPH_CONFIDENCE[index] *= GLYPH_CHOICE.confidence;
    } else {
      GLYPH_CONFIDENCE[index] = 0;
    }
    if (i & 1) {
      uncertainty += 1 - GLYPH_CONFIDENCE[index];
      if (uncertainty > predictionLimit) return null;
    }
  }
  // A complete prediction can guide the next fit even when too uncertain to decode.
  const result = uncertainty <= 48
    ? decodeKanaWord(KANA_SPECS[2 * band + 1], header, GLYPHS, GLYPH_CONFIDENCE, true)
    : null;
  return !result && retry ? retry() : result;
}

function isByteArray(value) {
  return value instanceof Uint8Array || value instanceof Uint8ClampedArray;
}

/**
 * Validates a luma plane and a frame with a pose; returns whether the plane can be sampled (a plane
 * whose buffer does not match its size is read as nothing).
 */
function readable(image, frame) {
  if (
    image === null ||
    typeof image !== "object" ||
    !Number.isInteger(image.width) ||
    !Number.isInteger(image.height) ||
    image.width < 0 ||
    image.height < 0 ||
    !isByteArray(image.data)
  ) {
    throw new TypeError("image must be a PetalLuma or {width, height, data: Uint8Array}");
  }
  if (frame === null || typeof frame !== "object" || !(frame.pose instanceof PetalPose)) {
    throw new TypeError("frame must be a decoded frame ({pose: PetalPose})");
  }
  return image.width > 0 && image.height > 0 && image.data.length === image.width * image.height;
}

const NO_SKIP = Object.freeze([false, false]);
const POLARITY = new Uint8Array(KANA_POLARITY_WORD);
const POLARITY_CONFIDENCE = new Float64Array(KANA_POLARITY_WORD);
const POLARITY_LEVELS = new Float64Array(KANA_POLARITY_WORD * 8);
const GLYPHS = new Uint8Array(KANA_GLYPH_WORD);
const GLYPH_CONFIDENCE = new Float64Array(KANA_GLYPH_WORD);

/** Estimate polarity directly from visible data tiles if pilot levels failed. */
export function recoverPolarity(band, header, read, means) {
  let count = 0;
  for (let i = 0; i < POLARITY_LEVELS.length; i += 1) {
    if (read[i]) POLARITY_LEVELS[count++] = means[i];
  }
  if (count === 0) return null;
  const threshold = twoMeans(POLARITY_LEVELS, count);
  POLARITY.fill(0);
  POLARITY_CONFIDENCE.fill(Number.MAX_VALUE);
  for (let i = 0; i < POLARITY_LEVELS.length; i += 1) {
    if (read[i] && means[i] > threshold) POLARITY[i >> 3] |= 1 << (7 - (i & 7));
    const margin = read[i] ? Math.abs(means[i] - threshold) : 0;
    POLARITY_CONFIDENCE[i >> 3] = fmin(POLARITY_CONFIDENCE[i >> 3], margin);
  }
  return decodeKanaWord(KANA_SPECS[2 * band], header, POLARITY, POLARITY_CONFIDENCE, true);
}

/** Measure the projected box along both axes, including lens distortion. */
function compactScale(pose) {
  const centre = CANVAS / 2;
  const half = KANA_GLYPH_BOX / 2;
  const [lx, ly] = pose.apply(centre - half, centre);
  const [rx, ry] = pose.apply(centre + half, centre);
  const [tx, ty] = pose.apply(centre, centre - half);
  const [bx, by] = pose.apply(centre, centre + half);
  const horizontal = (rx - lx) ** 2 + (ry - ly) ** 2;
  const vertical = (bx - tx) ** 2 + (by - ty) ** 2;
  return horizontal + vertical >= 50 && horizontal + vertical <= 112.5;
}

const COMPACT_TAPS = new Uint8Array(KANA_DATA_TILES * COARSE_POINTS);
const PREDICTION_LIMIT = 68;
const OPTICAL_LIMIT = 52;
const COMPACT_DIRECTIONS = [-1, 1, -LATTICE_STRIDE, LATTICE_STRIDE];
const STRIP_WIDTH = 12;
const STRIPS = Math.ceil(KANA_COLUMNS / STRIP_WIDTH);
// The refined table starts with the same 36 taps, four mask rows and intercept.
const SPILL_ROW = COARSE_POINTS + 5;
const RESIDUAL_ROW = SPILL_ROW + 4 * GLYPH_COUNT;
const SYMBOL_ROW = RESIDUAL_ROW + COARSE_POINTS;
const MASK_ROW = SYMBOL_ROW + GLYPH_COUNT;
const COMPACT_GROUPS = Array.from({ length: 2 * STRIPS }, () => ({
  count: 0,
  sums: new Int32Array(COARSE_POINTS),
  correction: new Int32Array(GLYPH_COUNT),
}));

function addCompactRow(scores, weights, row, scale) {
  const offset = row * GLYPH_COUNT;
  for (let g = 0; g < GLYPH_COUNT; g += 1) scores[g] += scale * weights[offset + g];
}

/** Pool the first decisions by polarity and 12-column strip. Project the taps only once per group. */
function refineCompact(band, header, signs, light, dark) {
  const tiles = KANA_DATA_TILE_LIST[band];
  LATTICE.fill(0);
  for (const group of COMPACT_GROUPS) {
    group.count = 0;
    group.sums.fill(0);
    group.correction.fill(0);
  }
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    if (!TILE_READ[i]) continue;
    const tile = tiles[i];
    const side = verifiedLight(signs, i) ? 1 : 0;
    const weights = KANA_REFINED[side];
    const group = COMPACT_GROUPS[side * STRIPS + Math.floor(TILE_COLUMN[tile] / STRIP_WIDTH)];
    group.count += 1;
    const pedestal = side ? light : dark;
    for (let p = 0; p < COARSE_POINTS; p += 1) {
      group.sums[p] += COMPACT_TAPS[i * COARSE_POINTS + p] - pedestal;
    }
    addCompactRow(group.correction, weights, SYMBOL_ROW + TILE_GLYPH[i], 1);
    for (let bit = 0; bit < 4; bit += 1) {
      if (NEIGHBOUR_MASKS[i] & (1 << bit)) addCompactRow(group.correction, weights, MASK_ROW + bit, 1);
    }
    // Signed (glyph + 1) leaves zero for pilots, missing tiles and the padded border.
    LATTICE[latticeCell(tile)] = (side ? 1 : -1) * (TILE_GLYPH[i] + 1);
  }
  for (let index = 0; index < COMPACT_GROUPS.length; index += 1) {
    const { count, sums, correction } = COMPACT_GROUPS[index];
    if (!count) continue;
    const weights = KANA_REFINED[Math.floor(index / STRIPS)];
    for (let p = 0; p < COARSE_POINTS; p += 1) addCompactRow(correction, weights, RESIDUAL_ROW + p, sums[p]);
    for (let g = 0; g < GLYPH_COUNT; g += 1) correction[g] = Math.trunc(correction[g] / count);
  }
  return softGlyphWord(band, header, signs, (i, filled) => {
    const tile = tiles[i];
    const side = filled ? 1 : 0;
    const weights = KANA_REFINED[side];
    const group = COMPACT_GROUPS[side * STRIPS + Math.floor(TILE_COLUMN[tile] / STRIP_WIDTH)];
    compactScores(i, weights, filled ? light : dark);
    for (let g = 0; g < GLYPH_COUNT; g += 1) SCORES[g] += group.correction[g];
    const cell = latticeCell(tile);
    for (let dir = 0; dir < 4; dir += 1) {
      const neighbour = LATTICE[cell + COMPACT_DIRECTIONS[dir]];
      if (!neighbour) continue;
      const row = SPILL_ROW + dir * GLYPH_COUNT + Math.abs(neighbour) - 1;
      addCompactRow(SCORES, weights, row, Math.sign(neighbour));
    }
    chooseCompactGlyph();
    // The lattice still holds the first guesses. Freeze the new ones for a possible retry.
    TILE_GLYPH[i] = GLYPH_CHOICE.glyph;
    TILE_LEAD[i] = GLYPH_CHOICE.confidence;
  }, () => opticalCompact(band, header, signs, light, dark), PREDICTION_LIMIT);
}

// Pool each 6 × 6 tile into nine 2 × 2 sums. A signed lattice entry marks a visible
// neighbour, so cells with no current data never need to have their sums cleared.
const POOL_OFFSETS = [0, 2, 4, 12, 14, 16, 24, 26, 28];
const OPTICAL_POOL = new Int16Array(LATTICE.length * 9);
const OPTICAL_RESIDUAL = new Int32Array(9);
const OPTICAL_FEATURES = new Int32Array(6);
const OPTICAL_PLANES = Array.from({ length: 2 }, () => ({
  n: 0, x: 0, xx: 0, y: 0, yy: 0,
  total: new Int32Array(9),
  tx: new Int32Array(9),
  ty: new Int32Array(9),
}));

/** Estimate the residual lighting across the band separately for light and dark ink. */
function fitOpticalPlanes(tiles, signs, light, dark) {
  LATTICE.fill(0);
  for (const fit of OPTICAL_PLANES) {
    fit.n = 0;
    fit.x = 0;
    fit.xx = 0;
    fit.y = 0;
    fit.yy = 0;
    fit.total.fill(0);
    fit.tx.fill(0);
    fit.ty.fill(0);
  }
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    if (!TILE_READ[i]) continue;
    const tile = tiles[i];
    const cell = latticeCell(tile);
    const side = verifiedLight(signs, i) ? 1 : 0;
    const profiles = KANA_PROFILES[side];
    const pedestal = side ? light : dark;
    const glyph = TILE_GLYPH[i];
    LATTICE[cell] = (side ? 1 : -1) * (glyph + 1);
    const fit = OPTICAL_PLANES[side];
    const x = TILE_COLUMN[tile] - 17;
    const y = 2 * TILE_ROW[tile] - 9;
    fit.n += 1;
    fit.x += x;
    fit.xx += x * x;
    fit.y += y;
    fit.yy += y * y;
    for (let k = 0; k < 9; k += 1) {
      const p = i * COARSE_POINTS + POOL_OFFSETS[k];
      const sum = COMPACT_TAPS[p] + COMPACT_TAPS[p + 1]
        + COMPACT_TAPS[p + 6] + COMPACT_TAPS[p + 7] - 4 * pedestal;
      OPTICAL_POOL[cell * 9 + k] = sum;
      let residual = 8 * sum - profiles[glyph * 9 + k];
      for (let j = 0; j < 4; j += 1) {
        if (NEIGHBOUR_MASKS[i] & (1 << j)) residual -= profiles[(GLYPH_COUNT + j) * 9 + k];
      }
      fit.total[k] += residual;
      fit.tx[k] += x * residual;
      fit.ty[k] += y * residual;
    }
  }
  // Both polarities were required for the first read. Reuse the sums for the coefficients.
  for (const { n, x, xx, y, yy, total, tx, ty } of OPTICAL_PLANES) {
    const dx = n * xx - x * x;
    const dy = n * yy - y * y;
    for (let k = 0; k < 9; k += 1) {
      tx[k] = dx ? Math.trunc((16 * (n * tx[k] - x * total[k])) / dx) : 0;
      ty[k] = dy ? Math.trunc((16 * (n * ty[k] - y * total[k])) / dy) : 0;
      total[k] = Math.trunc((16 * total[k] - x * tx[k] - y * ty[k]) / n);
    }
  }
}

function opticalFeature(value, divisor) {
  return Math.min(32, Math.max(-32, Math.floor((value + divisor / 2) / divisor)));
}

/** Estimate residual bias per glyph and a confidence gradient per polarity.
 * Cross-products can exceed 32 bits. Keep them as exact Number integers. */
function adjustScores(tiles, signs, scores) {
  const pos = new Int32Array(5);
  function position(tile) {
    const x = TILE_COLUMN[tile] - 17;
    const y = 2 * TILE_ROW[tile] - 9;
    pos[0] = x;
    pos[1] = y;
    pos[2] = x * y;
    pos[3] = x * x;
    pos[4] = y * y;
  }
  const residual = new Float64Array(GLYPH_COUNT + 1);
  for (let side = 0; side < 2; side += 1) {
    const expected = KANA_EXPECTED[side];
    const sums = new Float64Array(pos.length);
    const squares = new Float64Array(pos.length);
    const total = new Float64Array(residual.length);
    const cross = Array.from(pos, () => new Float64Array(residual.length));
    let n = 0;
    for (let i = 0; i < KANA_DATA_TILES; i += 1) {
      if (!TILE_READ[i] || Number(verifiedLight(signs, i)) !== side) continue;
      const base = i * GLYPH_COUNT;
      let best = 0;
      for (let g = 1; g < GLYPH_COUNT; g += 1) {
        if (scores[base + g] > scores[base + best]) best = g;
      }
      let gap = 2048;
      for (let g = 0; g < GLYPH_COUNT; g += 1) {
        if (g !== best) gap = Math.min(gap, scores[base + best] - scores[base + g]);
        const diff = scores[base + g] - expected[best * GLYPH_COUNT + g];
        residual[g] = Math.max(-32768, Math.min(32767, diff));
      }
      residual[GLYPH_COUNT] = gap;
      n += 1;
      position(tiles[i]);
      for (let g = 0; g < residual.length; g += 1) total[g] += residual[g];
      for (let k = 0; k < pos.length; k += 1) {
        sums[k] += pos[k];
        squares[k] += pos[k] * pos[k];
        for (let g = 0; g < residual.length; g += 1) cross[k][g] += pos[k] * residual[g];
      }
    }
    if (!n) continue;
    // Fit each axis independently with eight fractional bits.
    for (let k = 0; k < pos.length; k += 1) {
      const d = n * squares[k] - sums[k] * sums[k];
      for (let g = 0; g < total.length; g += 1) {
        const v = 256 * (n * cross[k][g] - sums[k] * total[g]);
        cross[k][g] = d ? Math.trunc(v / d) : 0;
      }
    }
    for (let g = 0; g < GLYPH_COUNT; g += 1) {
      let offset = 0;
      for (let k = 0; k < pos.length; k += 1) offset += sums[k] * cross[k][g];
      total[g] = Math.trunc((256 * total[g] - offset) / n);
    }
    for (let i = 0; i < KANA_DATA_TILES; i += 1) {
      if (!TILE_READ[i] || Number(verifiedLight(signs, i)) !== side) continue;
      position(tiles[i]);
      // Confidence uses the linear terms only. The score bias uses all five.
      const h = (n * pos[0] - sums[0]) * cross[0][GLYPH_COUNT]
        + (n * pos[1] - sums[1]) * cross[1][GLYPH_COUNT];
      const change = Math.trunc(h / Math.max(1, total[GLYPH_COUNT]));
      const gain = Math.max(128, Math.min(384, 256 + change));
      const scale = side ? Math.floor((9 * gain + 4) / 8) : gain;
      for (let g = 0; g < GLYPH_COUNT; g += 1) {
        let bias = total[g];
        for (let k = 0; k < pos.length; k += 1) bias += pos[k] * cross[k][g];
        const index = i * GLYPH_COUNT + g;
        const diff = Math.max(-32768, Math.min(32767, Math.floor((bias + 128) / 256)));
        scores[index] = Math.floor(((scores[index] - diff) * scale + 128) / 256);
      }
    }
  }
  return scores;
}

/** Measure the residual effect of verified neighbour polarities on spatial scores. */
function neighbourScores(signs, scores) {
  // Groups 0–7 split each direction by polarity and 8–15 by agreement
  // with the tile. Both comparisons use the same whole-band mean.
  const totals = Array.from({ length: 17 }, () => new Int32Array(GLYPH_COUNT));
  const counts = new Uint16Array(totals.length);
  const bits = new Uint8Array(KANA_DATA_TILES);
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    if (!TILE_READ[i]) continue;
    const base = i * GLYPH_COUNT;
    let best = 0;
    for (let g = 1; g < GLYPH_COUNT; g += 1) {
      if (scores[base + g] > scores[base + best]) best = g;
    }
    const light = verifiedLight(signs, i);
    const expected = KANA_EXPECTED[light ? 1 : 0];
    const mask = NEIGHBOUR_MASKS[i];
    const agreement = light ? mask : mask ^ 15;
    bits[i] = mask | (agreement << 4);
    for (let g = 0; g < GLYPH_COUNT; g += 1) {
      const diff = scores[base + g] - expected[best * GLYPH_COUNT + g];
      SCORES[g] = Math.max(-3072, Math.min(3072, diff));
      totals[16][g] += SCORES[g];
    }
    counts[16] += 1;
    for (let k = 0; k < 8; k += 1) {
      const group = 2 * k + ((bits[i] >> k) & 1);
      counts[group] += 1;
      for (let g = 0; g < GLYPH_COUNT; g += 1) totals[group][g] += SCORES[g];
    }
  }
  // Keep eight fractional bits and truncate signed means toward zero.
  for (let k = 0; k < totals.length; k += 1) {
    if (!counts[k]) continue;
    for (let g = 0; g < GLYPH_COUNT; g += 1) {
      totals[k][g] = Math.trunc((256 * totals[k][g]) / counts[k]);
    }
  }
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    if (!TILE_READ[i]) continue;
    for (let g = 0; g < GLYPH_COUNT; g += 1) {
      let raw = -4 * totals[16][g];
      let same = raw;
      for (let k = 0; k < 4; k += 1) {
        raw += totals[2 * k + ((bits[i] >> k) & 1)][g];
        same += totals[8 + 2 * k + ((bits[i] >> (k + 4)) & 1)][g];
      }
      scores[i * GLYPH_COUNT + g] -= Math.floor((3 * raw + 6 * same + 512) / 1024);
    }
  }
  return scores;
}

/** Use the same verified frame and taps. Start with just the weak decisions. */
function opticalCompact(band, header, signs, light, dark) {
  const tiles = KANA_DATA_TILE_LIST[band];
  fitOpticalPlanes(tiles, signs, light, dark);
  // The full pilot reader's score buffer is free until the compact read ends.
  const opticalScores = LIGHT_SCORES;
  function score(i, filled) {
    const tile = tiles[i];
    const cell = latticeCell(tile);
    const side = filled ? 1 : 0;
    const weights = KANA_OPTICAL[side];
    const pedestal = filled ? light : dark;
    const x = TILE_COLUMN[tile] - 17;
    const y = 2 * TILE_ROW[tile] - 9;
    const { total, tx, ty } = OPTICAL_PLANES[side];
    const r = OPTICAL_RESIDUAL;
    let sum = 0;
    // Optical rows 0–35 are the centred samples, 135–138 the mask, 203 the intercept.
    compactScores(i, weights, pedestal, 135, 203);
    for (let k = 0; k < 9; k += 1) {
      r[k] = Math.max(-512, Math.min(512, (total[k] + x * tx[k] + y * ty[k] + 8) >> 4));
      sum += r[k];
      addCompactRow(SCORES, weights, 36 + k, r[k]);
    }
    const h = OPTICAL_FEATURES;
    h[0] = opticalFeature(sum, 72);
    h[1] = opticalFeature(r[6] + r[7] + r[8] - r[0] - r[1] - r[2], 36);
    h[2] = opticalFeature(r[2] + r[5] + r[8] - r[0] - r[3] - r[6], 24);
    h[3] = opticalFeature(9 * r[4] - sum, 72);
    h[4] = opticalFeature(2 * (light - dark - 50), 1);
    h[5] = opticalFeature(pedestal - (filled ? 182 : 133), 2);
    for (let dir = 0; dir < 4; dir += 1) {
      const adjacent = cell + COMPACT_DIRECTIONS[dir];
      const neighbour = LATTICE[adjacent];
      if (!neighbour) continue;
      for (let k = 0; k < 9; k += 1) {
        addCompactRow(SCORES, weights, 45 + dir * 9 + k, OPTICAL_POOL[adjacent * 9 + k]);
      }
      const row = 139 + dir * GLYPH_COUNT + Math.abs(neighbour) - 1;
      addCompactRow(SCORES, weights, row, Math.sign(neighbour));
    }
    for (let p = 0; p < 9; p += 1) {
      const z = OPTICAL_POOL[cell * 9 + p];
      for (let k = 0; k < 6; k += 1) {
        addCompactRow(SCORES, weights, 81 + p * 6 + k, (z * h[k] + 16) >> 5);
      }
    }
    opticalScores.set(SCORES, i * GLYPH_COUNT);
  }

  function classify(i, filled) {
    if (TILE_LEAD[i] >= 0.9) {
      GLYPH_CHOICE.glyph = TILE_GLYPH[i];
      GLYPH_CHOICE.confidence = TILE_LEAD[i];
    } else {
      score(i, filled);
      chooseCompactGlyph();
    }
  }

  function recalibrate() {
    // Preserve a neutral row for missing tiles, even with a nonzero intercept.
    for (let i = 0; i < KANA_DATA_TILES; i += 1) {
      if (!TILE_READ[i]) continue;
      const weights = KANA_RECALIBRATED[verifiedLight(signs, i) ? 1 : 0];
      const base = i * GLYPH_COUNT;
      SCORES.fill(128);
      for (let k = 0; k < GLYPH_COUNT; k += 1) {
        addCompactRow(SCORES, weights, k, opticalScores[base + k]);
      }
      for (let g = 0; g < GLYPH_COUNT; g += 1) {
        opticalScores[base + g] = weights[GLYPH_COUNT * GLYPH_COUNT + g] + (SCORES[g] >> 8);
      }
    }
    return opticalScores;
  }

  function retry() {
    // Only now score the confident tiles. A missing tile has no preference.
    for (let i = 0; i < KANA_DATA_TILES; i += 1) {
      if (!TILE_READ[i]) opticalScores.fill(0, i * GLYPH_COUNT, (i + 1) * GLYPH_COUNT);
      else if (TILE_LEAD[i] >= 0.9) score(i, verifiedLight(signs, i));
    }
    return recoverBinaryGlyphs(
      band, header, opticalScores, recalibrate,
      () => adjustScores(tiles, signs, opticalScores),
      () => neighbourScores(signs, opticalScores),
      (i) => TILE_READ[i] ? { light: verifiedLight(signs, i), mask: NEIGHBOUR_MASKS[i] } : null,
    );
  }
  return softGlyphWord(band, header, signs, classify, retry, OPTICAL_LIMIT);
}

/** Check all 33 parity bytes and the exact frame once, after ranking candidates. */
export function recoverBinaryGlyphs(band, header, scores, recalibrate, adjust, neighbours, context) {
  const spec = KANA_SPECS[2 * band + 1];
  const candidate = solveGlyphWord(scores, spec.whitening, recalibrate, adjust, neighbours, context);
  if (!candidate) return null;
  const result = decodeStatus(spec, candidate.word, []);
  if (typeof result === "number" || result.corrected !== 0) return null;
  if (!checks(header.tag, header.frame, spec, result.data)) return null;
  return Object.freeze({ data: result.data, corrected: candidate.corrected, erasures: 0, header });
}

/** All products and sums are exact integers. */
function compactScores(i, weights, pedestal, maskRow = COARSE_POINTS, interceptRow = COARSE_POINTS + 4) {
  const intercept = interceptRow * GLYPH_COUNT;
  for (let g = 0; g < GLYPH_COUNT; g += 1) SCORES[g] = weights[intercept + g];
  const neighbours = NEIGHBOUR_MASKS[i];
  for (let bit = 0; bit < 4; bit += 1) {
    if ((neighbours & (1 << bit)) === 0) continue;
    const row = (maskRow + bit) * GLYPH_COUNT;
    for (let g = 0; g < GLYPH_COUNT; g += 1) SCORES[g] += weights[row + g];
  }
  for (let p = 0; p < COARSE_POINTS; p += 1) {
    const sample = COMPACT_TAPS[i * COARSE_POINTS + p] - pedestal;
    const row = p * GLYPH_COUNT;
    for (let g = 0; g < GLYPH_COUNT; g += 1) SCORES[g] += sample * weights[row + g];
  }
}

/** Keep the first maximum on ties. */
function chooseCompactGlyph() {
  let first = 0;
  let second = -Infinity;
  for (let g = 1; g < GLYPH_COUNT; g += 1) {
    if (SCORES[g] > SCORES[first]) {
      second = SCORES[first];
      first = g;
    } else if (SCORES[g] > second) {
      second = SCORES[g];
    }
  }
  const gap = SCORES[first] - second;
  GLYPH_CHOICE.glyph = first;
  GLYPH_CHOICE.confidence = gap * gap / (gap * gap + 65536);
}

/** A single unshifted sample grid can settle both words without fitting pilots. */
function compactPair(image, pose, band, header) {
  let missing = 0;
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    const tile = KANA_DATA_TILE_LIST[band][i];
    TILE_READ[i] = tileInImage(image, pose, tile) ? 1 : 0;
    if ((i & 1) && (!TILE_READ[i - 1] || !TILE_READ[i])) {
      missing += 1;
      if (missing > KANA_GLYPH_PARITY) return null;
    }
    if (!TILE_READ[i]) continue;
    sampleGrid(image, pose, TILE_X[tile], TILE_Y[tile], 0, 0, COARSE_OFFSETS, COARSE_SAMPLES);
    let sum = 0;
    for (let p = 0; p < COARSE_POINTS; p += 1) {
      const sample = Math.floor(COARSE_SAMPLES[p] + 0.5);
      COMPACT_TAPS[i * COARSE_POINTS + p] = sample;
      sum += sample;
    }
    TILE_MEAN[i] = sum;
  }
  const polarity = recoverPolarity(band, header, TILE_READ, TILE_MEAN);
  if (!polarity) return null;
  const signs = encodeKanaLane(KANA_LANES[2 * band], polarity.data);
  const sums = [0, 0];
  const counts = [0, 0];
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    if (!TILE_READ[i]) continue;
    const side = verifiedLight(signs, i) ? 1 : 0;
    sums[side] += TILE_MEAN[i];
    counts[side] += COARSE_POINTS;
  }
  if (!counts[0] || !counts[1]) return null;
  const dark = Math.floor((sums[0] + counts[0] / 2) / counts[0]);
  const light = Math.floor((sums[1] + counts[1] / 2) / counts[1]);
  neighbourMasks(band, signs, NEIGHBOUR_MASKS);
  const glyphs = softGlyphWord(band, polarity.header, signs, (i, filled) => {
    compactScores(i, KANA_WEIGHTS[filled ? 1 : 0], filled ? light : dark);
    chooseCompactGlyph();
    TILE_GLYPH[i] = GLYPH_CHOICE.glyph; // RS erases bytes in the packed word.
  }, () => refineCompact(band, polarity.header, signs, light, dark), PREDICTION_LIMIT);
  return glyphs ? [polarity, glyphs] : null;
}

/**
 * Reads the kana lanes of the bands not flagged in `skip` (one flag per band, band 0 first) of a
 * capture whose square `frame` decoded under `header` (the stream tag and frame its lanes name).
 *
 * For glyphs around 5–7.5 pixels wide a compact read first tries to verify both lanes together.
 * Complete predictions can guide corrections for local brightness and adjacent glyphs,
 * then a fitted lighting model can rescore uncertain tiles. If its erasure trials fail,
 * the binary solver can recalibrate scores and correct spatial bias. It selects one
 * word across up to four rankings for exact parity and frame checks.
 * On the full read a coarse search finds pilots near their projected positions. The
 * pilots pick the band's blur, an affine shift field fitted to their offsets moves every tile and
 * their levels set the threshold between light and dark tiles; each data tile then takes the
 * polarity its level shows and the glyph whose template correlates best. Both Reed-Solomon and
 * {@link kanaCheck} must pass for the square or a neighbouring frame. A failed polarity read
 * gets a second threshold from the data tiles themselves. When a glyph word fails,
 * verified polarity lets the reader rank soft glyph decisions under that exact frame only.
 * If that also fails, the reader can retry on the central 8 × 8 samples or, at the strongest
 * blur, a 6 × 6 grid across the tile with reduced sensitivity to light from its neighbours.
 * A weak band can use verified polarity to remove neighbouring light on the same samples.
 *
 * @param {{width: number, height: number, data: Uint8Array | Uint8ClampedArray}} image the luma
 *   plane `frame` was decoded from
 * @param {{pose: PetalPose}} frame usually a `PetalDecodedFrame`
 * @param {{tag: number, frame: number}} header the stream tag and the frame the square's lanes name
 * @param {readonly boolean[]} [skip] one flag per band
 * @returns {Array<{data: Uint8Array, corrected: number, erasures: number,
 *   header: {tag: number, frame: number}} | null>} `P0`, `K0`, `P1`, `K1`; `header` is the one the
 *   lane's check matched
 */
export function readKana(image, frame, header, skip = NO_SKIP) {
  const usable = readable(image, frame);
  requireHeader(header);
  if (!Array.isArray(skip) || skip.length !== KANA_BANDS) {
    throw new TypeError("skip must hold one flag per band");
  }
  const results = [null, null, null, null];
  if (!usable || (skip[0] && skip[1])) {
    return results;
  }
  const tag = header.tag;
  const shown = Object.freeze({ tag, frame: header.frame });
  const compact = compactScale(frame.pose);
  for (let band = 0; band < KANA_BANDS; band += 1) {
    if (skip[band]) continue;
    if (compact) {
      const pair = compactPair(image, frame.pose, band, shown);
      if (pair) {
        [results[2 * band], results[2 * band + 1]] = pair;
        continue;
      }
    }
    if (!observeInto(image, frame.pose, band)) continue;
    POLARITY.fill(0);
    POLARITY_CONFIDENCE.fill(Number.MAX_VALUE);
    GLYPHS.fill(0);
    GLYPH_CONFIDENCE.fill(Number.MAX_VALUE);
    for (let i = 0; i < KANA_DATA_TILES; i += 1) {
      const read = TILE_READ[i] === 1;
      const light = read && TILE_LIGHT[i] === 1;
      const margin = read ? TILE_MARGIN[i] : 0;
      const glyph = read ? TILE_GLYPH[i] : 0;
      const lead = read ? TILE_LEAD[i] : 0;
      if (i < KANA_POLARITY_WORD * 8) {
        if (light) POLARITY[i >> 3] |= 1 << (7 - (i & 7));
        POLARITY_CONFIDENCE[i >> 3] = fmin(POLARITY_CONFIDENCE[i >> 3], margin);
      }
      GLYPHS[i >> 1] |= (i & 1) === 0 ? glyph << 4 : glyph;
      GLYPH_CONFIDENCE[i >> 1] = fmin(GLYPH_CONFIDENCE[i >> 1], lead);
    }
    results[2 * band] = decodeKanaWord(KANA_SPECS[2 * band], shown, POLARITY, POLARITY_CONFIDENCE)
      ?? recoverPolarity(band, shown, TILE_READ, TILE_MEAN);
    results[2 * band + 1] = decodeKanaWord(KANA_SPECS[2 * band + 1], shown, GLYPHS, GLYPH_CONFIDENCE);
    const verified = results[2 * band];
    if (!results[2 * band + 1] && verified) {
      const signs = encodeKanaLane(KANA_LANES[2 * band], verified.data);
      results[2 * band + 1] = recoverGlyphs(band, verified.header, signs);
      if (!results[2 * band + 1]) {
        results[2 * band + 1] = resampleGlyphs(band, verified.header, signs, image, frame.pose);
      }
    }
  }
  return results;
}

/**
 * What {@link readKana} sees of band `band` (0 above the square, 1 below it) before any
 * Reed-Solomon correction, for diagnostics: the blur (sigma in canvas units) the pilots chose, the
 * pilots found, and every data tile of the band in data order, `null` for a tile outside the image
 * or where the pilots show no contrast, otherwise its tile index, decided polarity and glyph, how
 * far its level lay from the threshold in half-contrasts (`lightMargin`) and how far the glyph's
 * correlation led the runner-up's (`glyphLead`). `null` when fewer than two pilots are found or
 * the pilots show no contrast between light and dark tiles.
 *
 * @returns {{blur: number, pilots: number, tiles: Array<{tile: number, light: boolean,
 *   lightMargin: number, glyph: number, glyphLead: number} | null>} | null}
 */
export function observeBand(image, frame, band) {
  const usable = readable(image, frame);
  requireIndex(band, "band");
  if (band >= KANA_BANDS) {
    throw new RangeError("band out of range");
  }
  if (!usable || !observeInto(image, frame.pose, band)) {
    return null;
  }
  const dataTiles = KANA_DATA_TILE_LIST[band];
  const tiles = [];
  for (let i = 0; i < KANA_DATA_TILES; i += 1) {
    tiles.push(
      TILE_READ[i] === 1
        ? Object.freeze({
            tile: dataTiles[i],
            light: TILE_LIGHT[i] === 1,
            lightMargin: TILE_MARGIN[i],
            glyph: TILE_GLYPH[i],
            glyphLead: TILE_LEAD[i],
          })
        : null,
    );
  }
  return Object.freeze({ blur: KANA_BLURS[bandBlur], pilots: bandPilots, tiles: Object.freeze(tiles) });
}
