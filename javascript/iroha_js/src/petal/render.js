// Reference software renderer and the platform-neutral draw list.
//
// The picture is black, with four sakura-blossom finders in the canvas
// corners, three dotted rings, and inside them a field of petals on concentric
// bands, each lit petal turned about its centre by its turn. A lit petal whose
// centre lies inside the `天` is drawn in the light colour, the others in
// sakura pink, over a faint backdrop of the `天` itself, so the character
// shows through the storm of petals. Above and below that square, the card's
// two bands show rows of katakana tiles (see `kana.js`): a light tile filled
// light with its glyph in ink, a dark tile black with its glyph in the same
// pink-to-ice gradient as the rings, mirrored around the square. Vector
// backends draw the `petalDrawList` primitives with their own 2D APIs;
// geometry, turns, glyphs and polarity match the software renderer.

import { GLYPH_COUNT, GLYPH_GRID, GLYPH_STROKES, STROKE_WIDTH } from "./glyphs.js";
import { PetalFrameCells } from "./lanes.js";
import {
  BACKDROP_RADIUS,
  CANVAS,
  CARD_HEIGHT,
  CELL_ANGLE,
  CELL_CENTER_X,
  CELL_CENTER_Y,
  CELL_LIGHT,
  CENTER,
  DOT_RADIUS,
  FIELD_CELLS,
  FINDER_CENTERS,
  FINDER_CORE,
  FINDER_NOTCH_RADIUS,
  FINDER_OUTER,
  FINDER_PETALS,
  FINDER_PETAL_DISTANCE,
  FINDER_PETAL_RADIUS,
  KANA_CORNER,
  KANA_GLYPH_BOX,
  KANA_PITCH,
  KANA_ROWS,
  KANA_TILE,
  KANA_TILE_COUNT,
  MASK,
  MASK_ORIGIN,
  MASK_PITCH,
  PETAL_COS,
  PETAL_HALF_LENGTH,
  PETAL_HALF_LENGTH_F32,
  PETAL_HALF_WIDTH,
  PETAL_NOTCH_DISTANCE,
  PETAL_NOTCH_RADIUS,
  PETAL_SIN,
  RING_COUNT,
  RING_RADII,
  RING_SLOTS,
  SLOT_RING,
  SQUARE_TOP,
  TILE_BAND,
  TILE_ROW,
  TILE_X,
  TILE_Y,
  TOTAL_SLOTS,
  finderLit,
  inMask,
  kanaInkedAt,
  kanaInside,
  kanaTileAtInto,
  petalLitAlong,
  ringOffset,
} from "./layout.js";
import { deepFreeze } from "./support.js";
import { TURN_POSITIONS, turnAngle } from "./turns.js";

/** Colours of the picture as `[r, g, b]` triples. */
export const DEFAULT_PALETTE = deepFreeze({
  /** Background. */
  background: [0, 0, 0],
  /** Finders, the petals inside the `天` and the light katakana tiles. */
  light: [255, 238, 255],
  /** Finder accents, petals outside the `天`, innermost dots and dark-tile glyphs. */
  pink: [255, 168, 216],
  /** Outermost ring dots and dark-tile glyphs. */
  ice: [136, 222, 255],
  /** The faint `天` drawn under the petals. */
  backdrop: [38, 10, 78],
  /** Glyphs on light katakana tiles. */
  ink: [17, 3, 32],
});

function readColor(value, name) {
  if (!Array.isArray(value) || value.length !== 3 || value.some((c) => !Number.isInteger(c) || c < 0 || c > 255)) {
    throw new TypeError(`palette.${name} must be an [r, g, b] byte triple`);
  }
  return Object.freeze(value.slice());
}

/** Completes a partial palette with the defaults. */
export function resolvePalette(palette) {
  if (palette === undefined || palette === null || palette === DEFAULT_PALETTE) {
    return DEFAULT_PALETTE;
  }
  if (typeof palette !== "object") {
    throw new TypeError("palette must be an object");
  }
  return Object.freeze({
    background: readColor(palette.background ?? DEFAULT_PALETTE.background, "background"),
    light: readColor(palette.light ?? DEFAULT_PALETTE.light, "light"),
    pink: readColor(palette.pink ?? DEFAULT_PALETTE.pink, "pink"),
    ice: readColor(palette.ice ?? DEFAULT_PALETTE.ice, "ice"),
    backdrop: readColor(palette.backdrop ?? DEFAULT_PALETTE.backdrop, "backdrop"),
    ink: readColor(palette.ink ?? DEFAULT_PALETTE.ink, "ink"),
  });
}

function requireCells(cells) {
  if (!(cells instanceof PetalFrameCells)) {
    throw new TypeError("cells must be a PetalFrameCells");
  }
  const { kanaGlyphs, kanaLight } = cells;
  if (
    !(kanaGlyphs instanceof Uint8Array) ||
    !(kanaLight instanceof Uint8Array) ||
    kanaGlyphs.length !== KANA_TILE_COUNT ||
    kanaLight.length !== KANA_TILE_COUNT ||
    kanaGlyphs.some((glyph) => glyph >= GLYPH_COUNT)
  ) {
    throw new RangeError("cells must show a glyph of 0..=15 on each of the 612 katakana tiles");
  }
  return cells;
}

const BACKGROUND = 0;
const LIGHT = 1;
const PINK = 2;
const BACKDROP = 3;
const INK = 4;
const RING_COLOR = 5;
const ROW_COLOR = RING_COLOR + RING_COUNT;
const TAU = 2 * Math.PI;

// Share one immutable colour per ring and per mirrored pair of rows. Canvas
// backends can then batch all the marks of each colour in one path.
function frameColors({ background, light, pink, ice, backdrop, ink }) {
  const colors = [background, light, pink, backdrop, ink];
  for (const count of [RING_COUNT, KANA_ROWS]) {
    const n = count - 1;
    colors.push(pink);
    for (let i = 1; i < n; i += 1) {
      colors.push(Object.freeze(pink.map((p, c) => Math.round((p * (n - i) + ice[c] * i) / n))));
    }
    colors.push(ice);
  }
  return colors;
}

function rowColor(tile) {
  return ROW_COLOR + (TILE_BAND[tile] === 0 ? KANA_ROWS - 1 - TILE_ROW[tile] : TILE_ROW[tile]);
}

// Index shape bounds by design row once, independently of the output
// resolution. This avoids a polar-coordinate search at every subpixel.
function byRow(ys, reach) {
  const rows = Array.from({ length: CANVAS }, () => []);
  for (let i = 0; i < ys.length; i += 1) {
    const end = Math.floor(ys[i] + reach);
    for (let row = Math.floor(ys[i] - reach); row <= end; row += 1) rows[row].push(i);
  }
  return rows;
}

let petalAxes = null;

/**
 * The sine and cosine of the axis of every field cell's petal at every turn position (the outward
 * direction plus the turn), `[cell * 4 + turn]`; built on first use.
 */
function axes() {
  if (petalAxes === null) {
    const sin = new Float64Array(FIELD_CELLS * TURN_POSITIONS);
    const cos = new Float64Array(FIELD_CELLS * TURN_POSITIONS);
    for (let cell = 0; cell < FIELD_CELLS; cell += 1) {
      for (let turn = 0; turn < TURN_POSITIONS; turn += 1) {
        const angle = CELL_ANGLE[cell] + turnAngle(turn);
        sin[cell * TURN_POSITIONS + turn] = Math.sin(angle);
        cos[cell * TURN_POSITIONS + turn] = Math.cos(angle);
      }
    }
    petalAxes = {
      sin, cos,
      petals: byRow(CELL_CENTER_Y, PETAL_HALF_LENGTH_F32),
      dots: byRow(DOT_CENTERS.ys, DOT_RADIUS),
    };
  }
  return petalAxes;
}

/** Paint one supersampled square row into a strip of palette indices. */
function squareRow(cells, x, y, axis, strip, offset) {
  const row = Math.floor(y);
  const scale = x.length / CANVAS;
  const dy = y - CENTER;
  strip.fill(BACKGROUND, offset, offset + x.length);
  if (Math.abs(dy) <= BACKDROP_RADIUS) {
    for (let i = 0; i < x.length; i += 1) {
      if (inMask(x[i], y) && Math.sqrt((x[i] - CENTER) ** 2 + dy * dy) <= BACKDROP_RADIUS) {
        strip[offset + i] = BACKDROP;
      }
    }
  }

  // The reference picks the innermost covering band first, so paint the
  // outer cells first. The same-band neighbours across slot zero are either
  // disjoint or share their colour.
  const petals = axis.petals[row];
  for (let p = petals.length - 1; p >= 0; p -= 1) {
    const cell = petals[p];
    if (cells.petals[cell] !== 1) continue;
    const cx = CELL_CENTER_X[cell];
    const v = y - CELL_CENTER_Y[cell];
    const at = cell * TURN_POSITIONS + cells.turns[cell];
    const sin = axis.sin[at];
    const cos = axis.cos[at];
    const color = CELL_LIGHT[cell] === 1 ? LIGHT : PINK;
    const end = Math.ceil((cx + PETAL_HALF_LENGTH_F32) * scale);
    for (let i = Math.floor((cx - PETAL_HALF_LENGTH_F32) * scale); i < end; i += 1) {
      if (petalLitAlong(x[i] - cx, v, sin, cos)) strip[offset + i] = color;
    }
  }

  // Ring dots, field and corner blossoms have disjoint bounds.
  for (const slot of axis.dots[row]) {
    if (cells.dots[slot] !== 1) continue;
    const cx = DOT_CENTERS.xs[slot];
    const v = dy - DOT_CENTERS.dy[slot];
    const end = Math.ceil((cx + DOT_RADIUS) * scale);
    for (let i = Math.floor((cx - DOT_RADIUS) * scale); i < end; i += 1) {
      const u = x[i] - CENTER - DOT_CENTERS.dx[slot];
      if (Math.sqrt(u * u + v * v) <= DOT_RADIUS) strip[offset + i] = RING_COLOR + SLOT_RING[slot];
    }
  }

  for (const [cx, cy] of FINDER_CENTERS) {
    const v = y - cy;
    if (Math.abs(v) > FINDER_OUTER) continue;
    const end = Math.ceil((cx + FINDER_OUTER) * scale);
    for (let i = Math.floor((cx - FINDER_OUTER) * scale); i < end; i += 1) {
      const u = x[i] - cx;
      if (Math.sqrt(u * u + v * v) > FINDER_OUTER || !finderLit(u, v)) continue;
      strip[offset + i] = LIGHT;
      for (const disc of FINDER_ACCENTS) {
        if ((u - disc.x) ** 2 + (v - disc.y) ** 2 <= disc.r ** 2) {
          strip[offset + i] = PINK;
          break;
        }
      }
    }
  }
}

const TILE_AT = new Float64Array(3);

/**
 * Colour index of the katakana tile at the square-coordinate point `(x, y)` outside the square, or
 * the background between tiles.
 */
function kanaShade(cells, x, y) {
  if (!kanaTileAtInto(x, y, TILE_AT)) {
    return BACKGROUND;
  }
  const tile = TILE_AT[0];
  const u = TILE_AT[1];
  const v = TILE_AT[2];
  if (!kanaInside(u, v)) {
    return BACKGROUND;
  }
  const inked = kanaInkedAt(cells.kanaGlyphs[tile], u, v);
  if (cells.kanaLight[tile] === 1) {
    return inked ? INK : LIGHT;
  }
  return inked ? rowColor(tile) : BACKGROUND;
}

// On small cards a stroke can be narrower than two pixels. Resolve the
// outlines at eighth-pixel spacing and compensate for lost edge brightness.
const SUB = 8;
const COVERAGE_WEIGHT = Uint16Array.from({ length: SUB * SUB + 1 }, (_, count) =>
  Math.round(4096 * (count / (SUB * SUB)) ** (5 / 8)),
);
let kanaCoverage = null;

/** Counts in the 8×8 window ending at each grid point, shared across all tile positions. */
function compactCoverage(size) {
  if (kanaCoverage?.size === size) return kanaCoverage;
  const scale = (size * SUB) / CANVAS;
  const stride = Math.ceil(KANA_TILE * scale) + SUB;
  const sum = new Uint16Array(stride * stride);
  const masks = Array.from({ length: GLYPH_COUNT + 1 }, (_, glyph) => {
    const mask = new Uint8Array(sum.length);
    for (let v = 1; v < stride; v += 1) {
      const y = (v - 0.5) / scale;
      const top = Math.max(0, v - SUB) * stride;
      let row = 0;
      for (let u = 1; u < stride; u += 1) {
        const x = (u - 0.5) / scale;
        if (glyph === GLYPH_COUNT ? kanaInside(x, y) : kanaInkedAt(glyph, x, y)) row += 1;
        const j = v * stride + u;
        const left = Math.max(0, u - SUB);
        sum[j] = sum[j - stride] + row;
        mask[j] = sum[j] - sum[v * stride + left] - sum[top + u] + sum[top + left];
      }
    }
    return mask;
  });
  // Retain only the last grid, independent of frame data and colours.
  kanaCoverage = { size, scale, stride, masks };
  return kanaCoverage;
}

function paintCompactKana(cells, size, colors, data) {
  const { scale, stride, masks } = compactCoverage(size);
  const tile = masks[GLYPH_COUNT];
  for (let i = 0; i < KANA_TILE_COUNT; i += 1) {
    const x = Math.round(TILE_X[i] * scale);
    const y = Math.round((TILE_Y[i] + SQUARE_TOP) * scale);
    const mask = masks[cells.kanaGlyphs[i]];
    const light = cells.kanaLight[i] === 1;
    const bright = (light ? LIGHT : rowColor(i)) * 3;
    let start = (Math.floor(y / SUB) * size + Math.floor(x / SUB)) * 4;
    for (let v = SUB - (y % SUB); v < stride; v += SUB) {
      let at = start;
      for (let u = SUB - (x % SUB); u < stride; u += SUB) {
        const j = v * stride + u;
        const ink = mask[j];
        const total = COVERAGE_WEIGHT[light ? tile[j] : ink];
        const lit = light ? COVERAGE_WEIGHT[tile[j] - ink] : total;
        for (let c = 0; c < 3; c += 1) {
          const sum = colors[bright + c] * lit + colors[INK * 3 + c] * (total - lit) + colors[c] * (4096 - total);
          data[at + c] = (sum + 2048) >> 12;
        }
        at += 4;
      }
      start += size * 4;
    }
  }
}

/** Height in pixels of a card rendered `size` pixels wide: `size * 1668 / 1024`, rounded. */
export function petalCardHeight(size) {
  if (!Number.isInteger(size) || size <= 0) {
    throw new RangeError("render size must be a positive integer");
  }
  return Math.floor((size * CARD_HEIGHT) / CANVAS + 0.5);
}

/**
 * Renders the whole card (`card`: `petalCardHeight(size)` rows, the first `SQUARE_TOP` canvas units
 * above the square's top edge) or only its square (`size` rows).
 */
function renderRows(cells, options, card) {
  requireCells(cells);
  const size = options.size ?? 1024;
  const supersample = options.supersample ?? 3;
  if (!Number.isInteger(size) || size <= 0) {
    throw new RangeError("render size must be a positive integer");
  }
  if (!Number.isInteger(supersample) || supersample < 1 || supersample > 4) {
    throw new RangeError("supersample must be an integer in 1..=4");
  }
  const height = card ? petalCardHeight(size) : size;
  const top = card ? SQUARE_TOP : 0;
  const unit = CANVAS / size;
  // The 256–438 px range has at least one pixel of gutter and strokes under two pixels.
  const compact = card && unit <= KANA_PITCH - KANA_TILE && TILE_SHAPE.strokeWidth < 2 * unit;
  const squareTop = (top * size) / CANVAS;
  const colors = Uint8Array.from(frameColors(resolvePalette(options.palette)).flat());
  const axis = axes();
  const data = new Uint8ClampedArray(size * height * 4);
  const n = supersample * supersample;
  // Only one output row of samples is retained, even at 4x supersampling.
  // Keep the reference order of floating-point operations on coordinates.
  const width = size * supersample;
  const strip = new Uint8Array(width * supersample);
  const x = new Float64Array(width);
  for (let px = 0; px < size; px += 1) {
    for (let sx = 0; sx < supersample; sx += 1) {
      x[px * supersample + sx] = (px + (sx + 0.5) / supersample) * unit;
    }
  }
  for (let py = 0; py < height; py += 1) {
    if (compact && (py + 1 <= squareTop || py >= squareTop + size)) {
      for (let at = py * size * 4; at < (py + 1) * size * 4; at += 4) {
        data[at] = colors[0];
        data[at + 1] = colors[1];
        data[at + 2] = colors[2];
        data[at + 3] = 255;
      }
      continue;
    }
    for (let sy = 0; sy < supersample; sy += 1) {
      const y = (py + (sy + 0.5) / supersample) * unit - top;
      const offset = sy * width;
      if (y >= 0 && y < CANVAS) {
        squareRow(cells, x, y, axis, strip, offset);
      } else {
        for (let i = 0; i < width; i += 1) strip[offset + i] = kanaShade(cells, x[i], y);
      }
    }
    for (let px = 0; px < size; px += 1) {
      let r = 0;
      let g = 0;
      let b = 0;
      for (let sy = 0; sy < supersample; sy += 1) {
        const start = sy * width + px * supersample;
        for (let sx = 0; sx < supersample; sx += 1) {
          const color = strip[start + sx] * 3;
          r += colors[color];
          g += colors[color + 1];
          b += colors[color + 2];
        }
      }
      const at = (py * size + px) * 4;
      data[at] = Math.floor((r + (n >> 1)) / n);
      data[at + 1] = Math.floor((g + (n >> 1)) / n);
      data[at + 2] = Math.floor((b + (n >> 1)) / n);
      data[at + 3] = 255;
    }
  }
  if (compact) paintCompactKana(cells, size, colors, data);
  return { width: size, height, data };
}

/**
 * Renders one frame in software, exactly like the reference renderer: the card, `size` pixels wide
 * and {@link petalCardHeight} pixels tall, whose square starts `SQUARE_TOP` (322) canvas units below
 * its top edge, with the band of katakana tiles above and below it.
 *
 * @param {PetalFrameCells} cells
 * @param {{size?: number, supersample?: number, palette?: object}} [options]
 *   output width in pixels (default 1024), samples per pixel side for
 *   anti-aliasing (1-4, default 3) and colours. Cards 256–438 px wide always
 *   use 8×8 coverage in the bands.
 * @returns {{width: number, height: number, data: Uint8ClampedArray}} RGBA pixels, ready for `ImageData`
 */
export function renderPetalFrame(cells, options = {}) {
  return renderRows(cells, options, true);
}

/**
 * Renders only the square of the card, `size` pixels on a side (as {@link renderPetalFrame} draws
 * it). Not exported from the package: the decoder's own tests work on bare squares.
 */
export function renderPetalSquare(cells, options = {}) {
  return renderRows(cells, options, false);
}

function circle(x, y, r) {
  return Object.freeze({ x, y, r });
}

// Relative to the finder centre, with the five smaller discs on the petal axes.
const FINDER_ACCENTS = [
  circle(0, 0, FINDER_CORE),
  ...Array.from({ length: FINDER_PETALS }, (_, i) => circle(26 * PETAL_COS[i], 26 * PETAL_SIN[i], 6)),
];

const FINDER_SHAPES = Object.freeze(
  FINDER_CENTERS.map(([fx, fy]) => {
    const petals = [];
    const notches = [];
    for (let petal = 0; petal < FINDER_PETALS; petal += 1) {
      const cos = PETAL_COS[petal];
      const sin = PETAL_SIN[petal];
      petals.push(circle(fx + FINDER_PETAL_DISTANCE * cos, fy + FINDER_PETAL_DISTANCE * sin, FINDER_PETAL_RADIUS));
      notches.push(circle(fx + FINDER_OUTER * cos, fy + FINDER_OUTER * sin, FINDER_NOTCH_RADIUS));
    }
    return Object.freeze({
      x: fx,
      y: fy,
      core: circle(fx, fy, FINDER_CORE),
      petals: Object.freeze(petals),
      notches: Object.freeze(notches),
      accents: Object.freeze(FINDER_ACCENTS.map(({ x, y, r }) => circle(fx + x, fy + y, r))),
    });
  }),
);

/** The `#` cells of the mask lattice as squares, row-major; drawn clipped to the backdrop disc. */
const BACKDROP_SHAPE = Object.freeze({
  x: CENTER,
  y: CENTER,
  r: BACKDROP_RADIUS,
  cells: Object.freeze(
    MASK.flatMap((line, row) =>
      Array.from(line).flatMap((mark, col) =>
        mark === "#" ? [Object.freeze({ x: MASK_ORIGIN + MASK_PITCH * col, y: MASK_ORIGIN + MASK_PITCH * row, size: MASK_PITCH })] : [],
      ),
    ),
  ),
});

/** The tile every katakana tile is drawn as, in canvas units, with the strokes of every glyph. */
const TILE_SHAPE = (() => {
  const inset = (KANA_TILE - KANA_GLYPH_BOX) / 2;
  const scale = KANA_GLYPH_BOX / GLYPH_GRID;
  return deepFreeze({
    /** Side of the tile square. */
    side: KANA_TILE,
    /** Corner radius of the tile square. */
    corner: KANA_CORNER,
    /** Width of a glyph's strokes: the design grid's stroke width scaled into the glyph box. */
    strokeWidth: (STROKE_WIDTH * KANA_GLYPH_BOX) / GLYPH_GRID,
    /**
     * The strokes of every glyph in tile-local units (from the tile's top-left corner; the glyph
     * box is inset by 1 unit): polylines of `[u, v]` points, `glyphs[glyph][stroke][point]`.
     */
    glyphs: GLYPH_STROKES.map((strokes) =>
      strokes.map((stroke) => stroke.map(([x, y]) => [inset + x * scale, inset + y * scale])),
    ),
  });
})();

/** The petal outline every lit cell is drawn with, in canvas units. */
const PETAL_SHAPE = Object.freeze({
  /** Half the length along the petal's axis. */
  halfLength: PETAL_HALF_LENGTH,
  /** Half the width. */
  halfWidth: PETAL_HALF_WIDTH,
  /** Radius of the notch cut into the tip (always drawn: the turn reader's templates include it). */
  notchRadius: PETAL_NOTCH_RADIUS,
  /** Distance from the petal centre to the notch centre, along the axis. */
  notchDistance: PETAL_NOTCH_DISTANCE,
});

const DOT_CENTERS = (() => {
  const xs = new Float64Array(TOTAL_SLOTS);
  const ys = new Float64Array(TOTAL_SLOTS);
  const dx = new Float64Array(TOTAL_SLOTS);
  const dy = new Float64Array(TOTAL_SLOTS);
  for (let ring = 0; ring < RING_COUNT; ring += 1) {
    const slots = RING_SLOTS[ring];
    for (let slot = 0; slot < slots; slot += 1) {
      const angle = (TAU * slot) / slots;
      const at = ringOffset(ring) + slot;
      dx[at] = RING_RADII[ring] * Math.cos(angle);
      dy[at] = RING_RADII[ring] * Math.sin(angle);
      xs[at] = CENTER + dx[at];
      ys[at] = CENTER + dy[at];
    }
  }
  return { xs, ys, dx, dy };
})();

// Only the default palette is cached. The immutable geometry has a fixed
// upper bound of four turns per cell and one dot per slot. No frame data
// or caller-supplied colours are retained.
const DEFAULT_PETALS = [];
const DEFAULT_DOTS = [];
const DEFAULT_COLORS = frameColors(DEFAULT_PALETTE);

/**
 * The frame as vector primitives in square design units (0..1024, `y` down), for backends that
 * draw with their own 2D APIs (Canvas 2D, SVG, Skia...). The card extends `squareTop` (322) units
 * above and below the square: a canvas of `canvas` x `cardHeight` (1024 x 1668) units translated
 * down by `squareTop` holds it all.
 *
 * Paint the card's background, then the `backdrop` cells (squares filled with
 * `palette.backdrop`, clipped to the backdrop disc), then the lit `petals`
 * (each an ellipse of `petal.halfLength` along `angle`, the outward direction
 * plus the petal's turn, and `petal.halfWidth` across it, centred on the petal
 * and filled with its `fill`, minus the notch of `petal.notchRadius` centred
 * `petal.notchDistance` along `angle`, which must be drawn: it tells a petal
 * from one turned by half a turn), then the lit dots in their own `fill`, then
 * each finder (`core` and `petals` filled with `palette.light`, then `notches`
 * in `palette.background` and `accents` in `palette.pink`), then the `kanaTiles`: a light tile is a
 * square of side `tile.side` at `(x, y)` with corners rounded to `tile.corner`,
 * filled with its `fill` (`palette.light`; a dark tile has no fill), and every
 * tile's glyph is stroked along `tile.glyphs[glyph]` (polylines in tile-local
 * units from the tile's top-left corner, round caps and joins, width
 * `tile.strokeWidth`) in its `ink` (`palette.ink` on a light tile,
 * a row colour from pink to ice on a dark one); every stroke lies inside its rounded tile, so
 * no clip is needed. Petals are small (12 x 7.5 units) and tiles 25 units:
 * draw them antialiased, at 768 pixels or more.
 *
 * @param {PetalFrameCells} cells
 * @param {{palette?: object}} [options]
 */
export function petalDrawList(cells, options = {}) {
  requireCells(cells);
  const palette = resolvePalette(options.palette);
  const colors = palette === DEFAULT_PALETTE ? DEFAULT_COLORS : frameColors(palette);
  const petals = [];
  for (let cell = 0; cell < FIELD_CELLS; cell += 1) {
    if (cells.petals[cell] !== 1) {
      continue;
    }
    const turn = cells.turns[cell];
    const angle = CELL_ANGLE[cell] + turnAngle(turn);
    const key = cell * TURN_POSITIONS + turn;
    let petal = palette === DEFAULT_PALETTE ? DEFAULT_PETALS[key] : undefined;
    if (petal === undefined) {
      const light = CELL_LIGHT[cell] === 1;
      petal = Object.freeze({
        index: cell,
        x: CELL_CENTER_X[cell],
        y: CELL_CENTER_Y[cell],
        angle,
        light,
        fill: light ? palette.light : palette.pink,
      });
      if (palette === DEFAULT_PALETTE) DEFAULT_PETALS[key] = petal;
    }
    petals.push(petal);
  }
  const dots = [];
  for (let slot = 0; slot < TOTAL_SLOTS; slot += 1) {
    if (cells.dots[slot] !== 1) continue;
    let dot = palette === DEFAULT_PALETTE ? DEFAULT_DOTS[slot] : undefined;
    if (dot === undefined) {
      dot = Object.freeze({
        x: DOT_CENTERS.xs[slot],
        y: DOT_CENTERS.ys[slot],
        r: DOT_RADIUS,
        fill: colors[RING_COLOR + SLOT_RING[slot]],
      });
      if (palette === DEFAULT_PALETTE) DEFAULT_DOTS[slot] = dot;
    }
    dots.push(dot);
  }
  const kanaTiles = [];
  for (let tile = 0; tile < KANA_TILE_COUNT; tile += 1) {
    const light = cells.kanaLight[tile] === 1;
    kanaTiles.push(
      Object.freeze({
        index: tile,
        x: TILE_X[tile],
        y: TILE_Y[tile],
        glyph: cells.kanaGlyphs[tile],
        light,
        fill: light ? palette.light : null,
        ink: light ? palette.ink : colors[rowColor(tile)],
      }),
    );
  }
  return Object.freeze({
    canvas: CANVAS,
    cardHeight: CARD_HEIGHT,
    squareTop: SQUARE_TOP,
    palette,
    finders: FINDER_SHAPES,
    backdrop: BACKDROP_SHAPE,
    petal: PETAL_SHAPE,
    petals: Object.freeze(petals),
    dots: Object.freeze(dots),
    tile: TILE_SHAPE,
    kanaTiles: Object.freeze(kanaTiles),
  });
}
