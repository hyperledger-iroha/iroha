# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""Reference software renderer and a platform-neutral draw list.

The picture is a black card. Its square has four sakura-blossom finders in the
canvas corners, three dotted rings, and inside them a field of petals on
concentric bands, each lit petal turned about its centre by its turn. A lit petal
whose centre lies inside the ``天`` is drawn in the light colour, the others in
sakura pink, over a faint backdrop of the ``天`` itself, so the character shows
through the storm of petals. Above and below the square, the card's two bands
show rows of katakana tiles (see :mod:`iroha_petal.kana`): a light tile filled
light with its glyph in ink, a dark tile black with its glyph shaded from pink
at the square to ice at the outer edge. The rings follow the same gradient.

:func:`render_frame` reproduces the Rust reference renderer pixel for pixel:
every supersample is shaded by the same predicates in the same IEEE double
arithmetic. It paints each drawn shape only over the samples near it (the
backdrop row by row, every lit petal over its own ellipse, every lit dot and
finder over its disc, every tile row by row), which is equivalent because the
finders, the rings, the field and the tiles never overlap; a sample that two
petals claim, or that sits at a petal tip, is shaded by the reference's own petal
search, and a tile's glyph strokes are classified a row at a time exactly as the
reference's per-sample test would (:func:`~iroha_petal.glyphs.inked_flags`).
At widths of 256–438 pixels the bands use an eighth-pixel coverage grid
independent of the square's supersampling.
:func:`render_square` renders the square alone, for tests that work on bare
squares.

:func:`draw_list` describes the same card as shapes for vector backends
(canvas, SVG, Core Graphics, ...). Platform renderers may use their own 2D
APIs as long as geometry, turns, glyphs and polarity match the reference.
"""

from __future__ import annotations

import math
from array import array
from bisect import bisect_left, bisect_right
from dataclasses import dataclass, field
from functools import lru_cache
from typing import Callable, Dict, List, Optional, Sequence, Set, Tuple

from ._numeric import round_half_away
from .glyphs import GLYPH_COUNT, GLYPH_GRID, STROKE_WIDTH, STROKES, inked_flags
from .image import Rgb
from .lanes import FrameCells
from .layout import (
    BACKDROP_RADIUS,
    BAND_COUNT,
    BAND_INNER,
    BAND_OFFSETS,
    BAND_SLOTS,
    BAND_SPACING,
    CANVAS,
    CARD_HEIGHT,
    CENTER,
    DOT_RADIUS,
    FIELD_CELLS,
    FINDER_CENTERS,
    FINDER_CORE,
    FINDER_NOTCH_RADIUS,
    FINDER_OUTER,
    FINDER_PETAL_RADIUS,
    FINDER_STAMEN_DISTANCE,
    FINDER_STAMEN_RADIUS,
    KANA_BAND_HEIGHT,
    KANA_BANDS,
    KANA_COLUMNS,
    KANA_CORNER,
    KANA_GAP,
    KANA_GLYPH_BOX,
    KANA_MARGIN,
    KANA_PITCH,
    KANA_ROWS,
    KANA_TILE,
    MASK,
    MASK_GRID,
    MASK_ORIGIN,
    MASK_PITCH,
    PETAL_HALF_LENGTH,
    PETAL_HALF_WIDTH,
    PETAL_NOTCH_DISTANCE,
    PETAL_NOTCH_RADIUS,
    RING_COUNT,
    RING_RADII,
    RING_SLOTS,
    SQUARE_TOP,
    band_phase,
    band_radius,
    cell_angle,
    cell_center,
    cell_light,
    finder_lit,
    finder_notch_centers,
    finder_petal_centers,
    finder_stamen_centers,
    in_mask,
    kana_inside,
    kana_tiles,
    petal_lit,
    ring_offset,
)
from .turns import TURN_POSITIONS, turn_angle

__all__ = [
    "Color",
    "Palette",
    "RenderOptions",
    "card_height_px",
    "render_frame",
    "render_square",
    "Circle",
    "DotShape",
    "FinderShape",
    "BackdropCell",
    "PetalShape",
    "KanaTileShape",
    "DrawList",
    "kana_glyph_strokes",
    "draw_list",
]

Color = Tuple[int, int, int]


@dataclass(frozen=True)
class Palette:
    """Colours of the picture."""

    #: Background.
    background: Color = (0, 0, 0)
    #: Finder petals, the petals inside the ``天`` and the light katakana tiles.
    light: Color = (255, 238, 255)
    #: Finder cores and stamens, petals outside the ``天`` and the inner gradient stop.
    pink: Color = (255, 168, 216)
    #: The faint ``天`` drawn under the petals.
    backdrop: Color = (38, 10, 78)
    #: Glyphs on light katakana tiles.
    ink: Color = (17, 3, 32)
    #: Outer ring and the outermost rows of dark-tile glyphs.
    ice: Color = (136, 222, 255)

    def _gradient(self, step: int, last: int) -> Color:
        """Interpolate from pink to ice in sRGB, rounding halves up."""
        return tuple(
            (self.pink[k] * (last - step) + self.ice[k] * step + last // 2) // last
            for k in range(3)
        )


@dataclass(frozen=True)
class RenderOptions:
    """Rendering options."""

    #: Output width in pixels; the card is :func:`card_height_px` pixels tall.
    size: int = 1024
    #: Samples per pixel side (1-4). Compact cards always sample the bands at 8×8.
    supersample: int = 3
    #: Colours.
    palette: Palette = field(default_factory=Palette)


# Sample colour codes painted before the colour lookup.
_BACKGROUND, _LIGHT, _PINK, _BACKDROP, _INK = 0, 1, 2, 3, 4
_RING_BASE = 5
_KANA_BASE = _RING_BASE + RING_COUNT


def _kana_step(band: int, row: int) -> int:
    """Row distance from the square, mirrored between the bands."""
    return KANA_ROWS - 1 - row if band == 0 else row


#: The axis of every field cell's petal at every turn position (the outward direction plus
#: the turn), ``[cell * 4 + turn]``.
_AXIS = tuple(
    cell_angle(cell) + turn_angle(turn)
    for cell in range(FIELD_CELLS)
    for turn in range(TURN_POSITIONS)
)
_AXIS_COS = tuple(math.cos(angle) for angle in _AXIS)
_AXIS_SIN = tuple(math.sin(angle) for angle in _AXIS)
_CELL_CODE = tuple(_LIGHT if cell_light(cell) else _PINK for cell in range(FIELD_CELLS))
_NOTCH_RADIUS_SQUARED = PETAL_NOTCH_RADIUS * PETAL_NOTCH_RADIUS
#: Samples this close to a petal tip are shaded by the reference's petal search: only
#: there can its band test (``|radius - band radius| <= half-length``) disagree with the
#: petal's own ellipse, however the petal is turned (a point of the ellipse within this
#: distance of the tips along its axis lies less than the half-length from its centre).
_TIP = PETAL_HALF_LENGTH - 0.01


def card_height_px(size: int) -> int:
    """Height in pixels of a card rendered ``size`` pixels wide: ``size * 1668 / 1024``,
    rounded."""
    height = size * CARD_HEIGHT / CANVAS
    return math.floor(height + 0.5)


def _round(value: float) -> float:
    """Rust's ``f64::round`` (halves away from zero) for finite values."""
    if value < 0.0:
        return -round_half_away(-value)
    return round_half_away(value)


def _petal_code(cells: FrameCells, x: float, y: float) -> Optional[int]:
    """The reference's petal search for the canvas sample ``(x, y)``: the colour code of
    the first lit petal that covers it, turned by its turn, or ``None``."""
    petals = cells.petals
    turns = cells.turns
    dx = x - CENTER
    dy = y - CENTER
    radius = math.sqrt(dx * dx + dy * dy)
    theta = math.atan2(dy, dx)
    if theta < 0.0:
        theta += math.tau
    reach = PETAL_HALF_LENGTH
    nearest = _round((radius - BAND_INNER) / BAND_SPACING)
    for band in (nearest - 1.0, nearest, nearest + 1.0):
        if band < 0.0 or band >= BAND_COUNT:
            continue
        b = int(band)
        if abs(radius - band_radius(b)) > reach:
            continue
        slots = BAND_SLOTS[b]
        around = int(_round(theta / math.tau * slots - band_phase(b)))
        for slot in (around - 1, around, around + 1):
            cell = BAND_OFFSETS[b] + slot % slots
            if not petals[cell]:
                continue
            cx, cy = cell_center(cell)
            if petal_lit(x - cx, y - cy, cell_angle(cell) + turn_angle(turns[cell])):
                return _CELL_CODE[cell]
    return None


def _ring_lit(dx: float, dy: float, dots: Sequence[bool]) -> bool:
    """The reference's ring-dot test for a sample at ``(dx, dy)`` from the centre."""
    radius = math.sqrt(dx * dx + dy * dy)
    for ring in range(RING_COUNT):
        ring_radius = RING_RADII[ring]
        if abs(radius - ring_radius) > DOT_RADIUS:
            continue
        slots = RING_SLOTS[ring]
        theta = math.atan2(dy, dx)
        if theta < 0.0:
            theta += math.tau
        slot = int(round_half_away(theta / math.tau * slots)) % slots
        if not dots[ring_offset(ring) + slot]:
            continue
        angle = math.tau * slot / slots
        ex = dx - ring_radius * math.cos(angle)
        ey = dy - ring_radius * math.sin(angle)
        if math.sqrt(ex * ex + ey * ey) <= DOT_RADIUS:
            return True
    return False


def _paint_backdrop(xs: Sequence[float], ys: Sequence[float], codes: bytearray) -> None:
    """The ``#`` lattice cells inside :data:`BACKDROP_RADIUS`."""
    span = len(xs)
    offsets = [x - CENTER for x in xs]
    # the lattice column of every sample column (`in_mask`), as one pattern per mask row
    columns = []
    for x in xs:
        col = int((x - MASK_ORIGIN) / MASK_PITCH) if x >= MASK_ORIGIN else MASK_GRID
        columns.append(col if col < MASK_GRID else MASK_GRID)
    patterns = [
        bytes(_BACKDROP if col < MASK_GRID and line[col] == "#" else _BACKGROUND for col in columns)
        for line in MASK
    ]
    middle = bisect_left(offsets, 0.0)

    def inside(i: int, dy2: float) -> bool:
        dx = offsets[i]
        return math.sqrt(dx * dx + dy2) <= BACKDROP_RADIUS

    for j, y in enumerate(ys):
        if y < MASK_ORIGIN:
            continue
        row = int((y - MASK_ORIGIN) / MASK_PITCH)
        if row >= MASK_GRID:
            continue
        dy = y - CENTER
        dy2 = dy * dy
        # the samples within the radius form one run around the column nearest the centre
        if middle < span and inside(middle, dy2):
            m = middle
        elif middle > 0 and inside(middle - 1, dy2):
            m = middle - 1
        else:
            continue
        lo, hi = 0, m
        while lo < hi:
            mid = (lo + hi) // 2
            if inside(mid, dy2):
                hi = mid
            else:
                lo = mid + 1
        first = lo
        lo, hi = m, span - 1
        while lo < hi:
            mid = (lo + hi + 1) // 2
            if inside(mid, dy2):
                lo = mid
            else:
                hi = mid - 1
        last = lo
        base = j * span
        codes[base + first : base + last + 1] = patterns[row][first : last + 1]


@lru_cache(maxsize=1)
def _petal_masks(
    xs: Tuple[float, ...], ys: Tuple[float, ...]
) -> Callable[[int], Tuple[array, List[int]]]:
    """Cache only geometry for the last animation grid.

    Each axis identifies one petal at one of its four turn positions. Compact
    offsets leave the final colour and any overlap resolution up to the frame.
    """
    span = len(xs)
    a = PETAL_HALF_LENGTH
    b = PETAL_HALF_WIDTH
    a2 = a * a
    b2 = b * b
    notch = PETAL_NOTCH_DISTANCE
    # Bound storage by the size of the largest possible petal mask on this
    # grid. Large export grids keep fewer orientations in memory.
    diameter = math.ceil(2 * a * span / CANVAS) + 2
    kind = "I" if span * len(ys) <= 2 ** (8 * array("I").itemsize) else "Q"
    mask_bytes = diameter * diameter * array(kind).itemsize
    capacity = min(len(_AXIS), (16 * 1024 * 1024) // mask_bytes)

    @lru_cache(maxsize=capacity)
    def mask(axis: int) -> Tuple[array, List[int]]:
        samples = array(kind)
        tips = []
        cell = axis // TURN_POSITIONS
        cx, cy = cell_center(cell)
        cos = _AXIS_COS[axis]
        sin = _AXIS_SIN[axis]
        # the ellipse's quadratic in dx for a row at dy: qa dx^2 + qb dx + qc <= 0; the
        # bounds only choose the samples to test, with a margin
        qa = cos * cos / a2 + sin * sin / b2
        cross = cos * sin * (1.0 / a2 - 1.0 / b2)
        tall = math.sqrt(a2 * sin * sin + b2 * cos * cos) + 0.05
        for j in range(bisect_left(ys, cy - tall), bisect_right(ys, cy + tall)):
            dy = ys[j] - cy
            qb = 2.0 * dy * cross
            qc = dy * dy * (sin * sin / a2 + cos * cos / b2) - 1.0
            disc = qb * qb - 4.0 * qa * qc
            half = math.sqrt(disc) / (2.0 * qa) if disc > 0.0 else 0.0
            middle = -qb / (2.0 * qa)
            base = j * span
            for i in range(
                bisect_left(xs, cx + middle - half - 0.05),
                bisect_right(xs, cx + middle + half + 0.05),
            ):
                dx = xs[i] - cx
                along = dx * cos + dy * sin
                across = -dx * sin + dy * cos
                u = along / a
                v = across / b
                if u * u + v * v > 1.0:
                    continue
                tip = along - notch
                if not tip * tip + across * across > _NOTCH_RADIUS_SQUARED:
                    continue
                if along > _TIP or along < -_TIP:
                    tips.append(base + i)
                else:
                    samples.append(base + i)
        return samples, tips

    return mask


def _paint_petals(
    cells: FrameCells, xs: Tuple[float, ...], ys: Tuple[float, ...], codes: bytearray
) -> None:
    """Resolve tips and contested samples through the reference petal search."""
    span = len(xs)
    mask = _petal_masks(xs, ys)
    special: Set[int] = set()
    for cell, lit in enumerate(cells.petals):
        if not lit:
            continue
        samples, tips = mask(cell * TURN_POSITIONS + cells.turns[cell])
        code = _CELL_CODE[cell]
        special.update(tips)
        for index in samples:
            current = codes[index]
            if current == _LIGHT or current == _PINK:
                special.add(index)
            else:
                codes[index] = code
    for index in special:
        j, i = divmod(index, span)
        x = xs[i]
        y = ys[j]
        resolved = _petal_code(cells, x, y)
        if resolved is None:
            dx = x - CENTER
            dy = y - CENTER
            inside = math.sqrt(dx * dx + dy * dy) <= BACKDROP_RADIUS
            resolved = _BACKDROP if inside and in_mask(x, y) else _BACKGROUND
        codes[index] = resolved


def _paint_fixed(xs: Sequence[float], ys: Sequence[float], codes: bytearray) -> None:
    """Paint the backdrop and blossoms, which are identical across frame counters."""
    span = len(xs)
    _paint_backdrop(xs, ys, codes)
    # finders: the disc of radius FINDER_OUTER belongs to the blossom
    outer = FINDER_OUTER
    stamens = finder_stamen_centers()
    for fx, fy in FINDER_CENTERS:
        cols = range(bisect_left(xs, fx - outer - 1.0), bisect_right(xs, fx + outer + 1.0))
        for j in range(bisect_left(ys, fy - outer - 1.0), bisect_right(ys, fy + outer + 1.0)):
            dy = ys[j] - fy
            dy2 = dy * dy
            base = j * span
            for i in cols:
                dx = xs[i] - fx
                distance = math.sqrt(dx * dx + dy2)
                if distance > outer or not finder_lit(dx, dy):
                    continue
                accent = distance <= FINDER_CORE or (
                    abs(distance - FINDER_STAMEN_DISTANCE) <= FINDER_STAMEN_RADIUS
                    and any(
                        (dx - cx) * (dx - cx) + (dy - cy) * (dy - cy)
                        <= FINDER_STAMEN_RADIUS * FINDER_STAMEN_RADIUS
                        for cx, cy in stamens
                    )
                )
                codes[base + i] = _PINK if accent else _LIGHT


@lru_cache(maxsize=1)
def _fixed_layer(xs: Tuple[float, ...], ys: Tuple[float, ...]) -> bytes:
    """Reuse only the last grid. The immutable result stores palette indices."""
    codes = bytearray(len(xs) * len(ys))
    _paint_fixed(xs, ys, codes)
    return bytes(codes)


def _paint_square(
    cells: FrameCells, xs: Tuple[float, ...], ys: Tuple[float, ...], codes: bytearray
) -> None:
    """The square's shapes over the samples of the rows ``ys`` and columns ``xs`` (both
    ascending; every shape lies within the square, so rows outside it are never touched)."""
    # The finders, the ring dots and the field (petals over the backdrop) occupy disjoint
    # parts of the canvas, so painting each over its own samples shades every sample as
    # the reference's priority order (finders, dots, petals, backdrop) does.
    span = len(xs)
    _paint_petals(cells, xs, ys, codes)
    # ring dots: paint around every lit slot. Near a slot only that slot's dot can be drawn
    # (slots are 29 units apart, rings 35), and a sample well inside its disc passes every
    # test of the reference's ring search, so only the rim needs the search itself.
    dots = cells.dots
    reach = DOT_RADIUS + 1.0
    inner = DOT_RADIUS - 1e-6
    x_offsets = [x - CENTER for x in xs]
    y_offsets = [y - CENTER for y in ys]
    for ring in range(RING_COUNT):
        slots = RING_SLOTS[ring]
        ring_radius = RING_RADII[ring]
        offset = ring_offset(ring)
        for slot in range(slots):
            if not dots[offset + slot]:
                continue
            angle = math.tau * slot / slots
            px = ring_radius * math.cos(angle)
            py = ring_radius * math.sin(angle)
            cols = range(
                bisect_left(xs, CENTER + px - reach), bisect_right(xs, CENTER + px + reach)
            )
            for j in range(
                bisect_left(ys, CENTER + py - reach), bisect_right(ys, CENTER + py + reach)
            ):
                dy = y_offsets[j]
                ey = dy - py
                ey2 = ey * ey
                base = j * span
                for i in cols:
                    dx = x_offsets[i]
                    ex = dx - px
                    distance = math.sqrt(ex * ex + ey2)
                    if distance > DOT_RADIUS:
                        continue
                    if distance <= inner or _ring_lit(dx, dy, dots):
                        codes[base + i] = _RING_BASE + ring


#: Left edge of the tile lattice and the top of each band's lattice (square coordinates).
_LATTICE_LEFT = (CANVAS - KANA_COLUMNS * KANA_PITCH) / 2.0
_LATTICE_TOP = (-KANA_BAND_HEIGHT + KANA_MARGIN, CANVAS + KANA_GAP)
#: The tile square sits this far inside its lattice cell.
_TILE_INSET = (KANA_PITCH - KANA_TILE) / 2.0
#: The glyph box sits this far inside the tile square; design-grid units per tile unit.
_GLYPH_INSET = (KANA_TILE - KANA_GLYPH_BOX) / 2.0
_GLYPH_SCALE = GLYPH_GRID / KANA_GLYPH_BOX
#: Width of a glyph's strokes in tile units.
_KANA_STROKE_WIDTH = STROKE_WIDTH * KANA_GLYPH_BOX / GLYPH_GRID


def _tile_index() -> Tuple[Optional[int], ...]:
    """The tile at every lattice cell, ``[(band * rows + row) * columns + column]``."""
    index: List[Optional[int]] = [None] * (KANA_BANDS * KANA_ROWS * KANA_COLUMNS)
    for i, tile in enumerate(kana_tiles()):
        index[(tile.band * KANA_ROWS + tile.row) * KANA_COLUMNS + tile.column] = i
    return tuple(index)


_TILE_AT = _tile_index()


def _paint_kana(
    cells: FrameCells, xs: Sequence[float], ys: Sequence[float], codes: bytearray
) -> None:
    """The katakana tiles over the samples of the rows ``ys`` outside the square: the
    reference's ``kana_tile_at``, ``kana_inside`` and ``kana_inked`` for every sample.

    A sample's lattice column and tile-local ``u`` depend on its ``x`` alone, and its band,
    row and ``v`` on its ``y`` alone, so each tile's samples form runs of columns and rows.
    Along a row of a tile the glyph's strokes are classified at once
    (:func:`~iroha_petal.glyphs.inked_flags`), and only the samples in the tile's rounded
    corners need the inside test.
    """
    span = len(xs)
    # sample columns: per lattice column, the first sample of its run and every u of it
    runs: Dict[int, Tuple[int, List[float]]] = {}
    for i, x in enumerate(xs):
        gx = (x - _LATTICE_LEFT) / KANA_PITCH
        if gx < 0.0 or not gx < KANA_COLUMNS:
            continue
        column = int(gx)
        u = (gx - column) * KANA_PITCH - _TILE_INSET
        if not 0.0 <= u <= KANA_TILE:
            continue
        run = runs.get(column)
        if run is None:
            runs[column] = (i, [u])
        else:
            run[1].append(u)
    low = KANA_CORNER
    high = KANA_TILE - KANA_CORNER
    columns = []
    for column, (first, us) in sorted(runs.items()):
        design = [(u - _GLYPH_INSET) * _GLYPH_SCALE for u in us]
        corners = [k for k, u in enumerate(us) if u < low or u > high]
        columns.append((column, first, us, design, corners))
    # sample rows: band, lattice row and v
    rows: Dict[Tuple[int, int], List[Tuple[int, float]]] = {}
    for j, y in enumerate(ys):
        if 0.0 <= y < CANVAS:
            continue
        band = 0 if y < 0.0 else 1
        gy = (y - _LATTICE_TOP[band]) / KANA_PITCH
        if gy < 0.0 or not gy < KANA_ROWS:
            continue
        row = int(gy)
        v = (gy - row) * KANA_PITCH - _TILE_INSET
        if not 0.0 <= v <= KANA_TILE:
            continue
        rows.setdefault((band, row), []).append((j, v))
    symbols = cells.kana
    light_table = bytes.maketrans(b"\x00\x01", bytes((_LIGHT, _INK)))
    for (band, row), samples in rows.items():
        dark_table = bytes.maketrans(
            b"\x00\x01", bytes((_BACKGROUND, _KANA_BASE + _kana_step(band, row)))
        )
        base_index = (band * KANA_ROWS + row) * KANA_COLUMNS
        for column, first, us, design, corners in columns:
            tile = _TILE_AT[base_index + column]
            if tile is None:
                continue
            glyph, light = symbols[tile]
            table = light_table if light else dark_table
            count = len(us)
            for j, v in samples:
                pattern = inked_flags(glyph, (v - _GLYPH_INSET) * _GLYPH_SCALE, design)
                pattern = pattern.translate(table)
                if corners and (v < low or v > high):
                    for k in corners:
                        if not kana_inside(us[k], v):
                            pattern[k] = _BACKGROUND
                start = j * span + first
                codes[start : start + count] = pattern


_SUB = 8
_AREA = _SUB * _SUB
_WEIGHTS = tuple(math.floor(4096 * (n / _AREA) ** (5 / 8) + 0.5) for n in range(_AREA + 1))


@lru_cache(maxsize=1)
def _compact_coverage(size: int) -> Tuple[int, Tuple[bytes, ...]]:
    """Counts in the 8×8 window ending at each grid point, for each glyph and the tile."""
    scale = size * _SUB / CANVAS
    side = math.ceil(KANA_TILE * scale)
    stride = side + _SUB
    points = [(i + 0.5) / scale for i in range(side)]
    design = [(u - _GLYPH_INSET) * _GLYPH_SCALE for u in points]
    tile = [int.from_bytes(bytes(kana_inside(x, y) for x in points), "little") for y in points]
    # Pack one row of flags into an integer. Multiply by eight 01 bytes to
    # sum eight adjacent columns. Even after summing eight rows, no byte exceeds 64.
    repeat = int.from_bytes(b"\x01" * _SUB, "little")
    masks = []
    for glyph in range(GLYPH_COUNT + 1):
        rows = tile
        if glyph < GLYPH_COUNT:
            rows = [
                inside & int.from_bytes(inked_flags(glyph, y, design), "little")
                for inside, y in zip(tile, design)
            ]
        out = bytearray(stride * stride)
        window = 0
        for v in range(1, stride):
            if v <= side:
                window += rows[v - 1] * repeat
            if v > _SUB:
                window -= rows[v - 1 - _SUB] * repeat
            start = v * stride
            out[start + 1 : start + stride] = window.to_bytes(stride - 1, "little")
        masks.append(bytes(out))
    return stride, tuple(masks)


@lru_cache(maxsize=1)
def _compact_colours(tables: Tuple[bytes, ...]) -> Tuple[List[List[bytes]], List[List[bytes]]]:
    """Compensate for edge brightness while keeping solid colours exact."""

    def mix(bright: int, total: int, lit: int) -> bytes:
        return bytes(
            (c[bright] * lit + c[_INK] * (total - lit) + c[_BACKGROUND] * (4096 - total) + 2048) >> 12
            for c in tables
        )

    light = [
        [mix(_LIGHT, total, _WEIGHTS[inside - ink]) for ink in range(inside + 1)]
        for inside, total in enumerate(_WEIGHTS)
    ]
    dark = [[mix(_KANA_BASE + row, w, w) for w in _WEIGHTS] for row in range(KANA_ROWS)]
    return light, dark


def _paint_compact_kana(cells: FrameCells, size: int, tables: Tuple[bytes, ...], out: bytearray) -> None:
    """Place tiles at their nearest eighth-pixel positions in the two bands."""
    stride, masks = _compact_coverage(size)
    light, dark = _compact_colours(tables)
    inside = masks[GLYPH_COUNT]
    scale = size * _SUB / CANVAS
    for tile, (glyph, filled) in zip(kana_tiles(), cells.kana):
        x = math.floor(tile.x * scale + 0.5)
        y = math.floor((tile.y + SQUARE_TOP) * scale + 0.5)
        mask = masks[glyph]
        accent = dark[_kana_step(tile.band, tile.row)]
        start = (y // _SUB * size + x // _SUB) * 3
        for v in range(_SUB - y % _SUB, stride, _SUB):
            at = start
            for j in range(v * stride + _SUB - x % _SUB, (v + 1) * stride, _SUB):
                ink = mask[j]
                out[at : at + 3] = light[inside[j]][ink] if filled else accent[ink]
                at += 3
            start += size * 3


def _render_rows(cells: FrameCells, options: RenderOptions, height: int, top: float) -> Rgb:
    """Renders ``height`` pixel rows of the card, the first ``top`` canvas units above the
    square's top edge."""
    size = options.size
    s = options.supersample
    if size <= 0 or not 1 <= s <= 4:
        raise ValueError("render size must be positive and supersample within 1-4")
    unit = CANVAS / size
    span = size * s
    # A one-pixel gutter separates adjacent tiles, and strokes span under two pixels.
    compact = top == SQUARE_TOP and unit <= KANA_PITCH - KANA_TILE and _KANA_STROKE_WIDTH < 2 * unit
    # Keep the square's original sample positions, including partial edge rows.
    first = math.floor(top * size / CANVAS) if compact else 0
    end = math.ceil(top * size / CANVAS) + size if compact else height
    xs = tuple((i // s + ((i % s) + 0.5) / s) * unit for i in range(span))
    ys = tuple((j // s + ((j % s) + 0.5) / s) * unit - top for j in range(first * s, end * s))
    # Keep the animation cache bounded even when a caller exports a very large card.
    if span * len(ys) <= 16 * 1024 * 1024:
        codes = bytearray(_fixed_layer(xs, ys))
    else:
        codes = bytearray(span * len(ys))
        _paint_fixed(xs, ys, codes)
    _paint_square(cells, xs, ys, codes)
    if not compact and ys and (ys[0] < 0.0 or ys[-1] >= CANVAS):
        _paint_kana(cells, xs, ys, codes)
    palette = options.palette
    colours = (palette.background, palette.light, palette.pink, palette.backdrop, palette.ink)
    colours += tuple(palette._gradient(ring, RING_COUNT - 1) for ring in range(RING_COUNT))
    colours += tuple(palette._gradient(step, KANA_ROWS - 1) for step in range(KANA_ROWS))
    tables = tuple(bytes(c[k] for c in colours) + bytes(256 - len(colours)) for k in range(3))
    pixels = _resolve_rgb(codes, tables, size, end - first, s)
    if compact:
        out = bytearray(palette.background) * (size * height)
        out[first * size * 3 : end * size * 3] = pixels
        _paint_compact_kana(cells, size, tables, out)
        pixels = out
    return Rgb(size, height, pixels)


def _resolve_rgb(
    codes: bytearray, tables: Sequence[bytes], size: int, height: int, s: int
) -> bytearray:
    """Average supersamples exactly, processing a whole row in integer arithmetic.

    Pack each output pixel into s little-endian bytes per channel. A mask
    selects one subsample per pixel so that no addition can carry between
    pixels. After rounding, keep the low byte of each pixel.
    """
    stride = 3 * size
    out = bytearray(height * stride)
    if s == 1:
        for k, table in enumerate(tables):
            out[k::3] = codes.translate(table)
        return out
    span = size * s
    mask = int.from_bytes((bytes([255]) + bytes(s - 1)) * size, "little")
    bias = (mask // 255) * (s * s // 2)
    for py in range(height):
        base = py * s * span
        lines = [codes[i : i + span] for i in range(base, base + s * span, span)]
        row = py * stride
        for k, table in enumerate(tables):
            total = bias
            for line in lines:
                samples = int.from_bytes(line.translate(table), "little")
                for shift in range(0, 8 * s, 8):
                    total += (samples >> shift) & mask
            if s == 3:
                # 7282 * 9 = 65536 + 2. For a biased sum x <= 2299 the extra
                # 2*x < 65536 cannot round x/9 up, and 7282*x fits in 24 bits.
                total = (total * 7282) >> 16
            else:
                total >>= 2 if s == 2 else 4
            out[row + k : row + stride : 3] = total.to_bytes(span, "little")[::s]
    return out


def render_frame(cells: FrameCells, options: Optional[RenderOptions] = None) -> Rgb:
    """Render one frame as RGB, identical to the reference renderer: the card,
    ``options.size`` pixels wide and :func:`card_height_px` tall, whose square starts
    :data:`~iroha_petal.layout.SQUARE_TOP` units below its top edge.

    Raises :class:`ValueError` when ``options.size`` is not positive or
    ``options.supersample`` is outside 1-4.
    """
    if options is None:
        options = RenderOptions()
    return _render_rows(cells, options, card_height_px(options.size), SQUARE_TOP)


def render_square(cells: FrameCells, options: Optional[RenderOptions] = None) -> Rgb:
    """Render only the square of the card, ``options.size`` pixels on a side (the rows of
    :func:`render_frame` from :data:`~iroha_petal.layout.SQUARE_TOP` down, but sampled from
    the square's own top edge): what decoder tests that work on bare squares use.

    Raises :class:`ValueError` as :func:`render_frame` does.
    """
    if options is None:
        options = RenderOptions()
    return _render_rows(cells, options, options.size, 0.0)


@dataclass(frozen=True)
class Circle:
    """A filled circle in canvas units."""

    x: float
    y: float
    radius: float


@dataclass(frozen=True)
class DotShape(Circle):
    """A lit ring dot with its interpolated fill colour."""

    color: Color


@dataclass(frozen=True)
class FinderShape:
    """Fill ``petals`` light and ``notches`` background, then ``core`` and ``stamens`` pink."""

    #: Finder centre.
    center: Tuple[float, float]
    #: Solid centre disc.
    core: Circle
    #: Five petal circles, the first pointing up.
    petals: Tuple[Circle, ...]
    #: Five notch circles cut into the petal tips.
    notches: Tuple[Circle, ...]
    #: Five pink discs on the petal axes.
    stamens: Tuple[Circle, ...]


@dataclass(frozen=True)
class BackdropCell:
    """One ``#`` cell of the ``天`` mask lattice, a square filled with the backdrop colour
    and clipped to :attr:`DrawList.backdrop_clip`."""

    #: Left edge.
    x: float
    #: Top edge.
    y: float
    #: Side (the 33-unit lattice pitch).
    size: float


@dataclass(frozen=True)
class PetalShape:
    """One lit petal: an ellipse of :attr:`DrawList.petal_half_length` along ``angle``
    (its axis: the outward direction plus its turn) and :attr:`DrawList.petal_half_width`
    across it, centred on the field cell, minus the notch at its tip."""

    #: Field cell (``0..3376``).
    index: int
    #: Centre ``x``.
    x: float
    #: Centre ``y``.
    y: float
    #: The petal's axis in radians, clockwise on screen from 3 o'clock: the cell's outward
    #: direction plus its turn (see :func:`~iroha_petal.turns.turn_angle`).
    angle: float
    #: Whether the petal lies inside the ``天`` (light) or not (pink).
    light: bool
    #: Fill colour.
    color: Color


@dataclass(frozen=True)
class KanaTileShape:
    """One katakana tile: a square of side :attr:`DrawList.kana_tile` with corners rounded
    to :attr:`DrawList.kana_corner`, filled with the light colour when it is light (a dark
    tile is not filled), and its glyph's strokes (:func:`kana_glyph_strokes`, in tile-local
    units from the tile's top-left corner) drawn over it in ``glyph_color``."""

    #: Tile (:func:`~iroha_petal.layout.kana_tiles` order).
    index: int
    #: Left edge of the tile square (square coordinates).
    x: float
    #: Top edge of the tile square (square coordinates: negative above the square).
    y: float
    #: The glyph it shows (``0..16``, see :mod:`iroha_petal.glyphs`).
    glyph: int
    #: Whether the tile is light (filled, glyph in ink) or dark (gradient glyph).
    light: bool
    #: Colour of the glyph's strokes.
    glyph_color: Color


#: Every glyph's strokes in tile-local units.
_KANA_STROKES = tuple(
    tuple(
        tuple(
            (
                _GLYPH_INSET + x * (KANA_GLYPH_BOX / GLYPH_GRID),
                _GLYPH_INSET + y * (KANA_GLYPH_BOX / GLYPH_GRID),
            )
            for x, y in stroke
        )
        for stroke in strokes
    )
    for strokes in STROKES
)


def kana_glyph_strokes(glyph: int) -> Tuple[Tuple[Tuple[float, float], ...], ...]:
    """The strokes of ``glyph`` (``0..16``) in tile-local units: polylines of ``(u, v)``
    points measured from the tile's top-left corner (the glyph box is inset by 1 unit and
    the design grid scaled by 23/32). Stroke them with round caps and joins, of width
    :attr:`DrawList.kana_stroke_width`; every stroke lies inside its rounded tile, so no
    clip is needed."""
    if not 0 <= glyph < GLYPH_COUNT:
        raise IndexError("glyph index out of range")
    return _KANA_STROKES[glyph]


@dataclass(frozen=True)
class DrawList:
    """Shapes of one frame in square design units (the square spans ``0..1024``; the
    card's bands lie above and below it, so a canvas of :attr:`canvas` x
    :attr:`card_height` units moved down by :attr:`square_top` holds it all), in painting
    order: the background over the whole card, then the backdrop cells clipped to
    :attr:`backdrop_clip`, the lit petals, the lit dots, the finders and the katakana tiles
    (light tiles filled, then every glyph stroked).

    Every petal is an ellipse along its axis minus its notch (a disc of
    :attr:`petal_notch_radius` centred :attr:`petal_notch_distance` along the axis), which
    must be drawn: it tells a petal from one turned by half a turn, and the turn reader's
    templates include it. Petals are small (12 x 7.5 units) and tiles 25 units: draw them
    antialiased, at 768 pixels or more.
    """

    #: Canvas side in design units: the card's width.
    canvas: float
    #: Height of the card in design units: the square with a band above and below it.
    card_height: float
    #: Distance from the card's top edge to the square's, in design units.
    square_top: float
    #: Colours.
    palette: Palette
    #: The ``#`` cells of the mask lattice, row-major.
    backdrop: Tuple[BackdropCell, ...]
    #: The disc the backdrop is clipped to (radius 390 about the canvas centre).
    backdrop_clip: Circle
    #: Every lit petal in field-cell order.
    petals: Tuple[PetalShape, ...]
    #: Half the length of a petal, along its axis.
    petal_half_length: float
    #: Half the width of a petal.
    petal_half_width: float
    #: Radius of the notch cut into a petal tip (always drawn).
    petal_notch_radius: float
    #: Distance from a petal centre to its notch centre, along its axis.
    petal_notch_distance: float
    #: Every lit ring dot (gates included), with its fill colour.
    dots: Tuple[DotShape, ...]
    #: The four corner finders, clockwise from the top-left one.
    finders: Tuple[FinderShape, ...]
    #: Every katakana tile of both bands, in tile order.
    kana_tiles: Tuple[KanaTileShape, ...]
    #: Side of a katakana tile.
    kana_tile: float
    #: Corner radius of a katakana tile.
    kana_corner: float
    #: Width of a glyph's strokes (round caps and joins), in tile units.
    kana_stroke_width: float

    def petal_outline(self) -> str:
        """The SVG path data of the petal outline in its own frame (``x`` along its axis,
        the centre at the origin): the ellipse the long way round from one edge of the
        notch to the other, then the notch's inner arc back."""
        a = self.petal_half_length
        b = self.petal_half_width
        r = self.petal_notch_radius
        d = self.petal_notch_distance
        # (a cos t - d)^2 + (b sin t)^2 = r^2 is a quadratic in cos t
        qa = a * a - b * b
        qb = -2.0 * a * d
        qc = d * d + b * b - r * r
        cos = None
        discriminant = qb * qb - 4.0 * qa * qc
        if qa != 0.0 and discriminant >= 0.0:
            root = math.sqrt(discriminant)
            cos = next(
                (
                    c
                    for c in ((-qb - root) / (2.0 * qa), (-qb + root) / (2.0 * qa))
                    if -1.0 < c < 1.0
                ),
                None,
            )
        if r <= 0.0 or cos is None:
            # the notch does not cut the outline
            return (
                f"M {_svg_number(a)} 0 A {_svg_number(a)} {_svg_number(b)} 0 1 1 "
                f"{_svg_number(-a)} 0 A {_svg_number(a)} {_svg_number(b)} 0 1 1 {_svg_number(a)} 0 Z"
            )
        x = _svg_number(a * cos)
        y = _svg_number(b * math.sqrt(1.0 - cos * cos))
        return (
            f"M {x} {y} A {_svg_number(a)} {_svg_number(b)} 0 1 1 {x} -{y} "
            f"A {_svg_number(r)} {_svg_number(r)} 0 0 0 {x} {y} Z"
        )

    def to_svg(self, size: Optional[int] = None) -> str:
        """Serialise the draw list as a standalone SVG document of the card, ``size`` units
        wide (the canvas width by default); every petal is drawn notched along its turned
        axis and every glyph stroked with round caps and joins, and SVG renderers antialias
        them."""
        side = self.canvas if size is None else size
        p = self.palette

        def rgb(color: Color) -> str:
            return "#%02x%02x%02x" % tuple(color)

        num = _svg_number

        def circle(c: Circle, color: Optional[Color] = None) -> str:
            fill = "" if color is None else f' fill="{rgb(color)}"'
            return f'<circle cx="{num(c.x)}" cy="{num(c.y)}" r="{num(c.radius)}"{fill}/>'

        clip = self.backdrop_clip
        top = -self.square_top
        parts = [
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{num(side)}" '
            f'height="{num(side * self.card_height / self.canvas)}" '
            f'viewBox="0 {num(top)} {num(self.canvas)} {num(self.card_height)}">',
            f'<rect y="{num(top)}" width="{num(self.canvas)}" height="{num(self.card_height)}" '
            f'fill="{rgb(p.background)}"/>',
            f'<defs><clipPath id="backdrop">{circle(clip)}</clipPath>'
            f'<path id="petal" d="{self.petal_outline()}"/>',
        ]
        used = sorted({tile.glyph for tile in self.kana_tiles})
        for glyph in used:
            lines = "".join(
                '<polyline points="' + " ".join(f"{num(u)},{num(v)}" for u, v in stroke) + '"/>'
                for stroke in kana_glyph_strokes(glyph)
            )
            parts.append(f'<g id="kana{glyph}">{lines}</g>')
        parts.append("</defs>")
        parts.append(f'<g fill="{rgb(p.backdrop)}" clip-path="url(#backdrop)">')
        for cell in self.backdrop:
            parts.append(
                f'<rect x="{num(cell.x)}" y="{num(cell.y)}" width="{num(cell.size)}" '
                f'height="{num(cell.size)}"/>'
            )
        parts.append("</g>")
        for light in (True, False):
            parts.append(f'<g fill="{rgb(p.light if light else p.pink)}">')
            for petal in self.petals:
                if petal.light is light:
                    parts.append(
                        f'<use href="#petal" transform="translate({num(petal.x)} {num(petal.y)}) '
                        f'rotate({num(math.degrees(petal.angle))})"/>'
                    )
            parts.append("</g>")
        parts.extend(circle(c, c.color) for c in self.dots)
        parts.append(f'<g fill="{rgb(p.light)}">')
        for finder in self.finders:
            parts.extend(circle(c) for c in finder.petals)
        parts.append(f'</g><g fill="{rgb(p.background)}">')
        for finder in self.finders:
            parts.extend(circle(c) for c in finder.notches)
        parts.append(f'</g><g fill="{rgb(p.pink)}">')
        for finder in self.finders:
            parts.append(circle(finder.core))
            parts.extend(circle(c) for c in finder.stamens)
        parts.append(f'</g><g fill="{rgb(p.light)}">')
        tile = num(self.kana_tile)
        corner = num(self.kana_corner)
        for shape in self.kana_tiles:
            if shape.light:
                parts.append(
                    f'<rect x="{num(shape.x)}" y="{num(shape.y)}" width="{tile}" '
                    f'height="{tile}" rx="{corner}"/>'
                )
        parts.append(
            f'</g><g fill="none" stroke-width="{num(self.kana_stroke_width)}" '
            'stroke-linecap="round" stroke-linejoin="round">'
        )
        for shape in self.kana_tiles:
            parts.append(
                f'<use href="#kana{shape.glyph}" x="{num(shape.x)}" y="{num(shape.y)}" '
                f'stroke="{rgb(shape.glyph_color)}"/>'
            )
        parts.append("</g></svg>")
        return "\n".join(parts) + "\n"


def _svg_number(value: float) -> str:
    """``value`` with at most four decimals, for SVG attributes."""
    text = ("%.4f" % value).rstrip("0").rstrip(".")
    return text if text not in ("", "-0") else "0"


_BACKDROP_CELLS = tuple(
    BackdropCell(MASK_ORIGIN + MASK_PITCH * col, MASK_ORIGIN + MASK_PITCH * row, MASK_PITCH)
    for row, line in enumerate(MASK)
    for col, mark in enumerate(line)
    if mark == "#"
)


def draw_list(cells: FrameCells, palette: Optional[Palette] = None) -> DrawList:
    """Describe ``cells`` as shapes for a vector backend."""
    if palette is None:
        palette = Palette()
    finders = []
    for fx, fy in FINDER_CENTERS:
        finders.append(
            FinderShape(
                center=(fx, fy),
                core=Circle(fx, fy, FINDER_CORE),
                petals=tuple(
                    Circle(fx + px, fy + py, FINDER_PETAL_RADIUS)
                    for px, py in finder_petal_centers()
                ),
                notches=tuple(
                    Circle(fx + nx, fy + ny, FINDER_NOTCH_RADIUS)
                    for nx, ny in finder_notch_centers()
                ),
                stamens=tuple(
                    Circle(fx + sx, fy + sy, FINDER_STAMEN_RADIUS)
                    for sx, sy in finder_stamen_centers()
                ),
            )
        )
    petals = []
    for cell in range(FIELD_CELLS):
        if cells.petals[cell]:
            x, y = cell_center(cell)
            light = cell_light(cell)
            petals.append(
                PetalShape(
                    index=cell,
                    x=x,
                    y=y,
                    angle=cell_angle(cell) + turn_angle(cells.turns[cell]),
                    light=light,
                    color=palette.light if light else palette.pink,
                )
            )
    dots = []
    for ring in range(RING_COUNT):
        slots = RING_SLOTS[ring]
        offset = ring_offset(ring)
        color = palette._gradient(ring, RING_COUNT - 1)
        for slot in range(slots):
            if cells.dots[offset + slot]:
                angle = math.tau * slot / slots
                dots.append(
                    DotShape(
                        CENTER + RING_RADII[ring] * math.cos(angle),
                        CENTER + RING_RADII[ring] * math.sin(angle),
                        DOT_RADIUS,
                        color,
                    )
                )
    tiles = tuple(
        KanaTileShape(
            index=index,
            x=tile.x,
            y=tile.y,
            glyph=symbol.glyph,
            light=symbol.light,
            glyph_color=(
                palette.ink
                if symbol.light
                else palette._gradient(_kana_step(tile.band, tile.row), KANA_ROWS - 1)
            ),
        )
        for index, (tile, symbol) in enumerate(zip(kana_tiles(), cells.kana))
    )
    return DrawList(
        canvas=CANVAS,
        card_height=CARD_HEIGHT,
        square_top=SQUARE_TOP,
        palette=palette,
        backdrop=_BACKDROP_CELLS,
        backdrop_clip=Circle(CENTER, CENTER, BACKDROP_RADIUS),
        petals=tuple(petals),
        petal_half_length=PETAL_HALF_LENGTH,
        petal_half_width=PETAL_HALF_WIDTH,
        petal_notch_radius=PETAL_NOTCH_RADIUS,
        petal_notch_distance=PETAL_NOTCH_DISTANCE,
        dots=tuple(dots),
        finders=tuple(finders),
        kana_tiles=tiles,
        kana_tile=KANA_TILE,
        kana_corner=KANA_CORNER,
        kana_stroke_width=_KANA_STROKE_WIDTH,
    )
