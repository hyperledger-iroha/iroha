# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""The kana layer: data in the katakana tiles of the bands above and below the square.

The card (:data:`~iroha_petal.layout.CARD_HEIGHT`) is the square code with a band
of katakana tiles above and below it, in the part of an upright phone's camera
frame that the square leaves unused. Each band holds 306 tiles
(:func:`~iroha_petal.layout.kana_tiles`); eight are pilots with fixed symbols
(:data:`~iroha_petal.layout.KANA_PILOT_SYMBOLS`) and the other 298 carry two
lanes:

==================  ==========================================  ========  =====  ======
lane                cells                                       codeword  data   parity
==================  ==========================================  ========  =====  ======
P0, P1 (polarity)   296 data tiles x 1 bit (light or dark)      37 B      20 B   17 B
K0, K1 (glyph)      298 data tiles x 4 bits (one of sixteen)    149 B     116 B  33 B
==================  ==========================================  ========  =====  ======

A light tile has a glyph in ink. A dark tile has a coloured glyph on black,
shaded from pink to ice by row. Data tile ``i`` of a band (its tiles that are not pilots, in
reading order) shows bit ``i`` of the band's polarity codeword (most significant
bit first; the last two data tiles, beyond the codeword, are light) and nibble
``i`` of its glyph codeword (the high nibble of byte ``i // 2`` for even ``i``).

Every kana lane is one Reed-Solomon codeword, XOR-whitened: fountain atoms from
their own repair range (:data:`KANA_ID_BASE`, see :func:`kana_first_id`) and a
CRC-32C check that binds them to the stream tag, the frame and the lane
(:func:`kana_check`). The lanes have no header: a reader takes the frame from the
square's lanes and also tries the neighbouring frames, because a rolling shutter
or a stale frame can show a band from the frame before or after the square.

:func:`read_kana` reads the bands of a decoded capture. For narrow projected glyphs
it first tries to verify both words directly from a 6 × 6 grid per tile.
On the full read the square's pose places every tile. Pilots are found by a
small search around their places, and an affine correction fitted to their
offsets moves every tile of the band. The pilots also pick the blur of the glyph
templates and the levels that tell light tiles from dark ones. Each data tile
then takes the polarity its mean level shows and the glyph whose template
correlates best with its samples.

Every floating-point expression follows the reference operation by operation in
IEEE double precision, including the order of every sum (sums run through
:func:`functools.reduce` or explicit loops: Python's built-in ``sum`` of floats
is compensated from 3.12 on). The reader's templates are built once, on first
use.
"""

from __future__ import annotations

import enum
import math
import threading
from dataclasses import dataclass
from functools import cache, reduce
from operator import add, mul, sub
from typing import Callable, List, Optional, Sequence, Tuple

from ._kana_binary import solve_glyph_word
from ._kana_weights import (
    KANA_EXPECTED,
    KANA_OPTICAL,
    KANA_PROFILES,
    KANA_RECALIBRATED,
    KANA_REFINED,
    KANA_WEIGHTS,
)
from ._numeric import F64_MAX, f64_max, f64_min, total_key
from .crc import crc32c
from .decode import DecodedFrame, LaneResult, _two_means
from .glyphs import GLYPH_COUNT, GLYPH_GRID, inked_flags
from .image import Luma, Pose
from .lanes import ATOM_LEN, KanaSymbol
from .layout import (
    CANVAS,
    KANA_BANDS,
    KANA_COLUMNS,
    KANA_GLYPH_BOX,
    KANA_PILOT_SYMBOLS,
    KANA_PILOTS,
    KANA_ROWS,
    KANA_TILE,
    kana_data_tiles,
    kana_inside,
    kana_pilot_tiles,
    kana_tiles,
)
from .prng import Xorshift32
from .rs import ReedSolomon, RsError, RsErrorKind
from .stream import AtomPacket, LaneHeader
from .turns import TURN_ID_BASE

__all__ = [
    "KANA_DATA_TILES",
    "KANA_GLYPH_WORD",
    "KANA_GLYPH_PARITY",
    "KANA_GLYPH_ATOMS",
    "KANA_POLARITY_WORD",
    "KANA_POLARITY_PARITY",
    "KANA_POLARITY_ATOMS",
    "KANA_CHECK_LEN",
    "KANA_ID_BASE",
    "KANA_TILE_COUNT",
    "KANA_BLURS",
    "KANA_GRID",
    "KANA_COARSE_GRID",
    "KanaKind",
    "KanaLane",
    "KANA_LANES",
    "KanaSymbol",
    "kana_first_id",
    "kana_check",
    "kana_data",
    "kana_packet",
    "encode_kana_lane",
    "decode_kana_lane_counted",
    "pilot_symbols",
    "set_kana_symbols",
    "polarity_word",
    "glyph_word",
    "template_probe",
    "coarse_template_probe",
    "TileReading",
    "BandReading",
    "observe_band",
    "KanaResult",
    "read_kana",
]

#: Data tiles of each band.
KANA_DATA_TILES = 298
#: Codeword length of a glyph lane in bytes (two data tiles per byte).
KANA_GLYPH_WORD = KANA_DATA_TILES // 2
#: Parity bytes of a glyph lane.
KANA_GLYPH_PARITY = 33
#: Atoms carried by each glyph lane.
KANA_GLYPH_ATOMS = 7
#: Codeword length of a polarity lane in bytes (eight data tiles per byte).
KANA_POLARITY_WORD = KANA_DATA_TILES // 8
#: Parity bytes of a polarity lane.
KANA_POLARITY_PARITY = 17
#: Atoms carried by each polarity lane.
KANA_POLARITY_ATOMS = 1
#: Bytes of the check that closes a kana lane's data.
KANA_CHECK_LEN = 4
#: Fountain id of the first kana atom of frame 0, just above the turn lanes' range
#: (``2^31 + 16 * 65536``).
KANA_ID_BASE = TURN_ID_BASE + (1 << 20)
#: Kana atom ids reserved per frame (eight per band).
_KANA_IDS_PER_FRAME = 16
#: Tiles of both bands.
KANA_TILE_COUNT = 612

assert KANA_GLYPH_WORD - KANA_GLYPH_PARITY == KANA_GLYPH_ATOMS * ATOM_LEN + KANA_CHECK_LEN
assert KANA_POLARITY_WORD - KANA_POLARITY_PARITY == KANA_POLARITY_ATOMS * ATOM_LEN + KANA_CHECK_LEN
assert KANA_GLYPH_ATOMS + KANA_POLARITY_ATOMS <= _KANA_IDS_PER_FRAME // KANA_BANDS
assert KANA_TILE_COUNT == KANA_BANDS * (KANA_DATA_TILES + KANA_PILOTS) == len(kana_tiles())


class KanaKind(enum.Enum):
    """What a kana lane carries."""

    #: Light or dark tiles.
    POLARITY = "polarity"
    #: The tiles' katakana.
    GLYPH = "glyph"


class KanaLane(enum.Enum):
    """One of the four kana lanes: the polarity lane (``P0``, ``P1``) and the glyph lane
    (``K0``, ``K1``) of the band above the square (0) and of the band below it (1).
    Iteration yields them in the order ``P0``, ``K0``, ``P1``, ``K1``."""

    #: The light or dark tiles of the band above the square.
    P0 = "P0"
    #: The katakana of the band above the square.
    K0 = "K0"
    #: The light or dark tiles of the band below the square.
    P1 = "P1"
    #: The katakana of the band below the square.
    K1 = "K1"

    @classmethod
    def of(cls, band: int, kind: KanaKind) -> "KanaLane":
        """The lane of ``band`` (``0..2``) that carries ``kind``."""
        if not 0 <= band < KANA_BANDS:
            raise ValueError("band out of range")
        return KANA_LANES[2 * band + (kind is KanaKind.GLYPH)]

    @property
    def band(self) -> int:
        """Band: 0 above the square, 1 below it."""
        return int(self.value[1])

    @property
    def kind(self) -> KanaKind:
        """What the lane carries."""
        return KanaKind.GLYPH if self.value[0] == "K" else KanaKind.POLARITY

    @property
    def word_len(self) -> int:
        """Codeword length in bytes."""
        return KANA_GLYPH_WORD if self.kind is KanaKind.GLYPH else KANA_POLARITY_WORD

    @property
    def parity_len(self) -> int:
        """Parity bytes."""
        return KANA_GLYPH_PARITY if self.kind is KanaKind.GLYPH else KANA_POLARITY_PARITY

    @property
    def data_len(self) -> int:
        """Data bytes: the atoms, then their check."""
        return self.word_len - self.parity_len

    @property
    def atoms(self) -> int:
        """Atoms carried."""
        return KANA_GLYPH_ATOMS if self.kind is KanaKind.GLYPH else KANA_POLARITY_ATOMS

    @property
    def code(self) -> int:
        """The byte that names the lane in its check: ``0x10 | band << 1 | kind`` (polarity
        0, glyph 1)."""
        return 0x10 | self.band << 1 | (1 if self.kind is KanaKind.GLYPH else 0)

    def whitening(self) -> bytes:
        """The whitening sequence: one byte per codeword byte from a
        :class:`~iroha_petal.prng.Xorshift32` seeded "POL0", "POL1" for polarity, "KAN0",
        "KAN1" for glyphs (``0x504F4C30 + band``, ``0x4B414E30 + band``)."""
        return _WHITENING[self]


#: The four lanes: ``P0``, ``K0``, ``P1``, ``K1``.
KANA_LANES = (KanaLane.P0, KanaLane.K0, KanaLane.P1, KanaLane.K1)


def _whitening(lane: KanaLane) -> bytes:
    base = 0x4B414E30 if lane.kind is KanaKind.GLYPH else 0x504F4C30
    rng = Xorshift32(base + lane.band)
    return bytes(rng.next_byte() for _ in range(lane.word_len))


_WHITENING = {lane: _whitening(lane) for lane in KanaLane}
_CODES = {
    KANA_POLARITY_PARITY: ReedSolomon(KANA_POLARITY_PARITY),
    KANA_GLYPH_PARITY: ReedSolomon(KANA_GLYPH_PARITY),
}


def kana_first_id(frame: int, lane: KanaLane) -> int:
    """Fountain id of the first atom ``lane`` carries in ``frame``: ``KANA_ID_BASE + 16 *
    frame + 8 * band``, plus 7 for the polarity lane (the glyph lane's seven atoms come
    first)."""
    if not 0 <= frame <= 0xFFFF:
        raise ValueError("frame counters are 16-bit unsigned integers")
    slot = 0 if lane.kind is KanaKind.GLYPH else KANA_GLYPH_ATOMS
    return KANA_ID_BASE + frame * _KANA_IDS_PER_FRAME + lane.band * 8 + slot


def kana_check(header: LaneHeader, lane: KanaLane, atoms: bytes) -> int:
    """The check of a kana lane: CRC-32C over the stream tag, the frame (big-endian), the
    lane's :attr:`KanaLane.code` and the atoms."""
    frame = header.frame
    return crc32c(bytes((header.tag, frame >> 8, frame & 0xFF, lane.code)) + bytes(atoms))


def kana_data(header: LaneHeader, lane: KanaLane, atoms: bytes) -> bytes:
    """The data of a kana lane: the atoms followed by their :func:`kana_check`
    (big-endian).

    Raises :class:`ValueError` when ``atoms`` is not the lane's atom count long.
    """
    atoms = bytes(atoms)
    if len(atoms) != lane.atoms * ATOM_LEN:
        raise ValueError("kana atoms length mismatch")
    return atoms + kana_check(header, lane, atoms).to_bytes(KANA_CHECK_LEN, "big")


def kana_packet(header: LaneHeader, lane: KanaLane, data: bytes) -> Optional[AtomPacket]:
    """The atoms of kana lane data whose check matches ``header`` and ``lane``; ``None`` for
    data of the wrong length or a check that does not match."""
    if len(data) != lane.data_len:
        return None
    count = lane.atoms * ATOM_LEN
    atoms = bytes(data[:count])
    if kana_check(header, lane, atoms).to_bytes(KANA_CHECK_LEN, "big") != bytes(data[count:]):
        return None
    return AtomPacket(
        header=header,
        first_id=kana_first_id(header.frame, lane),
        atoms=tuple(atoms[i * ATOM_LEN : (i + 1) * ATOM_LEN] for i in range(lane.atoms)),
    )


def encode_kana_lane(lane: KanaLane, data: bytes) -> bytes:
    """Encode kana lane data into the transmitted (whitened) codeword.

    Raises :class:`ValueError` when ``data`` is not exactly :attr:`KanaLane.data_len` bytes.
    """
    if len(data) != lane.data_len:
        raise ValueError("kana data length mismatch")
    word = _CODES[lane.parity_len].encode(bytes(data))
    return bytes(a ^ b for a, b in zip(word, _WHITENING[lane]))


def decode_kana_lane_counted(
    lane: KanaLane, transmitted: bytes, erasures: Sequence[int] = ()
) -> Tuple[bytes, int]:
    """Decode a transmitted kana codeword, returning its data and how many byte positions
    the Reed-Solomon decoder rewrote. The check is not verified here (see
    :func:`kana_packet`).

    Raises :class:`~iroha_petal.rs.RsError` when the word is uncorrectable.
    """
    if len(transmitted) != lane.word_len:
        raise RsError(RsErrorKind.INVALID_SHAPE)
    word = bytearray(a ^ b for a, b in zip(transmitted, _WHITENING[lane]))
    corrected = _CODES[lane.parity_len].decode(word, erasures)
    return bytes(word[: lane.data_len]), corrected


def _check_band(band: int) -> int:
    if not 0 <= band < KANA_BANDS:
        raise IndexError("band index out of range")
    return band


def pilot_symbols() -> List[KanaSymbol]:
    """The symbols of every tile (pilots fixed, data tiles light with glyph 0)."""
    symbols = [KanaSymbol(0, True)] * KANA_TILE_COUNT
    for index, tile in enumerate(kana_tiles()):
        if tile.pilot is not None:
            glyph, light = KANA_PILOT_SYMBOLS[tile.pilot]
            symbols[index] = KanaSymbol(glyph, light)
    return symbols


def set_kana_symbols(symbols: List[KanaSymbol], band: int, polarity: bytes, glyphs: bytes) -> None:
    """Show the transmitted codewords of ``band`` on its data tiles of ``symbols`` (one
    entry per tile, changed in place): ``polarity`` (37 bytes) and ``glyphs`` (149 bytes).

    Raises :class:`ValueError` when a codeword has the wrong length.
    """
    if len(polarity) != KANA_POLARITY_WORD or len(glyphs) != KANA_GLYPH_WORD:
        raise ValueError("kana codeword length mismatch")
    if len(symbols) != KANA_TILE_COUNT:
        raise ValueError("a frame has exactly 612 katakana tiles")
    bits = KANA_POLARITY_WORD * 8
    for i, tile in enumerate(kana_data_tiles(_check_band(band))):
        light = (polarity[i >> 3] >> (7 - (i & 7))) & 1 == 1 if i < bits else True
        byte = glyphs[i >> 1]
        symbols[tile] = KanaSymbol(byte >> 4 if i % 2 == 0 else byte & 0x0F, light)


def polarity_word(symbols: Sequence[KanaSymbol], band: int) -> bytes:
    """Pack the polarity codeword ``band``'s data tiles show."""
    word = bytearray(KANA_POLARITY_WORD)
    for i, tile in enumerate(kana_data_tiles(_check_band(band))[: KANA_POLARITY_WORD * 8]):
        if symbols[tile].light:
            word[i >> 3] |= 1 << (7 - (i & 7))
    return bytes(word)


def glyph_word(symbols: Sequence[KanaSymbol], band: int) -> bytes:
    """Pack the glyph codeword ``band``'s data tiles show."""
    word = bytearray(KANA_GLYPH_WORD)
    for i, tile in enumerate(kana_data_tiles(_check_band(band))):
        nibble = symbols[tile].glyph & 0x0F
        word[i >> 1] |= nibble << 4 if i % 2 == 0 else nibble
    return bytes(word)


# ---- reading ------------------------------------------------------------------------------

#: Gaussian blurs (sigma in canvas units) of the glyph templates; the pilots pick one per band.
KANA_BLURS = (1.0, 1.6, 2.4, 3.4, 4.8)
#: The blur of the template the pilots are first searched with (3.4 units): coarse enough to
#: find a pilot on a 2-unit grid under any blur.
_COARSE_BLUR = 3
#: Step of the coarse pilot search in canvas units.
_COARSE_STEP = 2.0
#: Samples per tile side: points ``(i + 1/2) * 25 / 12`` units from the tile's top-left corner.
KANA_GRID = 12
#: Samples per tile side in the coarse pilot search: points ``(i + 1/2) * 25 / 6``.
KANA_COARSE_GRID = 6
#: Template raster step in canvas units.
_RASTER_STEP = 0.5
#: The raster starts this far outside the tile square, so blur reaches in from the gutter.
_RASTER_MARGIN = 4.0
#: Raster side in steps.
_RASTER_SIDE = 67
#: A pilot whose coarse correlation is below this is not followed further.
_PILOT_COARSE_MIN = 0.35
#: A pilot whose final correlation is below this is not used.
_PILOT_MIN = 0.5

_POINTS = KANA_GRID * KANA_GRID
_COARSE_POINTS = KANA_COARSE_GRID * KANA_COARSE_GRID
_HALF_TILE = KANA_TILE / 2.0


def _grid_point(i: int, side: int) -> float:
    """Tile-local coordinate of grid index ``i`` on either axis of a grid of ``side``
    points."""
    return (i + 0.5) * KANA_TILE / side


#: The fine and coarse grids' offsets from the tile centre, on either axis.
_FINE_STEPS = tuple(_grid_point(i, KANA_GRID) - _HALF_TILE for i in range(KANA_GRID))
_INNER_STEPS = _FINE_STEPS[2:-2]
_COARSE_STEPS = tuple(
    _grid_point(i, KANA_COARSE_GRID) - _HALF_TILE for i in range(KANA_COARSE_GRID)
)

#: The raster's sub-points along either axis, in order: raster point ``a`` is at
#: ``-4 + a / 2`` units, its sub-points ``(m - 1.5) / 8`` units around it.
_SUB_POINTS = tuple(
    -_RASTER_MARGIN + a * _RASTER_STEP + (m - 1.5) / 8.0
    for a in range(_RASTER_SIDE)
    for m in range(4)
)


def _coverage(rows: Sequence[bytes]) -> List[float]:
    """The raster from the flags of its sub-points (one row of flags per sub-row): each
    value is the share of its 4 x 4 sub-points that are covered."""
    table: List[float] = []
    for b in range(_RASTER_SIDE):
        r0, r1, r2, r3 = rows[4 * b : 4 * b + 4]
        columns = list(map(add, map(add, r0, r1), map(add, r2, r3)))
        for k in range(0, 4 * _RASTER_SIDE, 4):
            hits = columns[k] + columns[k + 1] + columns[k + 2] + columns[k + 3]
            table.append(hits / 16.0)
    return table


def _inside_rows() -> List[bytes]:
    """The flags of every sub-row of the tile's inside raster."""
    return [bytes(kana_inside(u, v) for u in _SUB_POINTS) for v in _SUB_POINTS]


def _ink_rows(glyph: int, inside: Sequence[bytes]) -> List[bytes]:
    """The flags of every sub-row of ``glyph``'s ink raster: ``kana_inked`` at every
    sub-point, the strokes classified a row at a time (:func:`~iroha_petal.glyphs.inked_flags`)
    and cut to the rounded tile."""
    inset = (KANA_TILE - KANA_GLYPH_BOX) / 2.0
    scale = GLYPH_GRID / KANA_GLYPH_BOX
    xs = [(u - inset) * scale for u in _SUB_POINTS]
    rows = []
    for v, inside_row in zip(_SUB_POINTS, inside):
        flags = inked_flags(glyph, (v - inset) * scale, xs)
        rows.append(bytes(map(mul, flags, inside_row)))
    return rows


# Output coordinate, first input coordinate and its normalized tap weights.
_BlurTaps = Tuple[int, int, Tuple[float, ...]]


def _blur_plan(sigma: float, coarse: bool) -> List[_BlurTaps]:
    """Only the two raster neighbours of each sampled grid point are needed.

    Precompute their clipped Gaussian kernels once for all glyphs. The coarse
    pilot search uses an additional grid at just one blur.
    """
    positions = set()
    for grid in (KANA_GRID, KANA_COARSE_GRID) if coarse else (KANA_GRID,):
        for i in range(grid):
            lo = math.floor((_grid_point(i, grid) + _RASTER_MARGIN) / _RASTER_STEP)
            positions.update((lo, lo + 1))
    reach = math.ceil(3.0 * sigma / _RASTER_STEP)
    weights = []
    for k in range(-reach, reach + 1):
        d = k * _RASTER_STEP
        weights.append(math.exp(-(d * d) / (2.0 * sigma * sigma)))
    total = reduce(add, weights, -0.0)
    kernel = tuple(w / total for w in weights)
    plan = []
    for at in sorted(positions):
        start = max(at - reach, 0)
        end = min(at + reach + 1, _RASTER_SIDE)
        plan.append((at, start, kernel[start + reach - at : end + reach - at]))
    return plan


def _blur_raster(table: Sequence[float], plan: Sequence[_BlurTaps]) -> List[float]:
    """Blur the raster where bilinear sampling reads it, preserving tap order."""
    side = _RASTER_SIDE
    horizontal = [0.0] * (side * side)
    for row in range(0, side * side, side):
        for x, start, weights in plan:
            values = table[row + start : row + start + len(weights)]
            horizontal[row + x] = reduce(add, map(mul, weights, values), 0.0)
    out = [0.0] * (side * side)
    for y, start, weights in plan:
        for x, _, _ in plan:
            offset = start * side + x
            values = horizontal[offset : offset + len(weights) * side : side]
            out[y * side + x] = reduce(add, map(mul, weights, values), 0.0)
    return out


def _sample_raster(table: Sequence[float], side: int) -> List[float]:
    """A blurred raster at the ``side x side`` grid points (bilinear), mean-centred."""
    raster = _RASTER_SIDE
    out = []
    for j in range(side):
        fb = (_grid_point(j, side) + _RASTER_MARGIN) / _RASTER_STEP
        b0 = math.floor(fb)
        tb = fb - b0
        for i in range(side):
            fa = (_grid_point(i, side) + _RASTER_MARGIN) / _RASTER_STEP
            a0 = math.floor(fa)
            ta = fa - a0
            at = b0 * raster + a0
            top = table[at] * (1.0 - ta) + table[at + 1] * ta
            bottom = table[at + raster] * (1.0 - ta) + table[at + raster + 1] * ta
            out.append(top * (1.0 - tb) + bottom * tb)
    mean = reduce(add, out, -0.0) / (side * side)
    return [value - mean for value in out]


def _norm(values: Sequence[float]) -> float:
    """The length of a vector, at least ``1e-12``."""
    return f64_max(math.sqrt(reduce(add, map(mul, values, values), -0.0)), 1e-12)


def _scaled(values: Sequence[float], length: float) -> Tuple[float, ...]:
    """A vector scaled by ``1 / length``."""
    return tuple(value / length for value in values)


@cache
def _inner_templates(blur: float, light: bool) -> Tuple[Tuple[float, ...], ...]:
    """Crop the same 8 × 8 points as the retry, then re-centre and normalize."""
    templates = _tables().blurs[KANA_BLURS.index(blur)]
    indices = range(2, KANA_GRID - 2)
    result = []
    for template in templates.light if light else templates.dark:
        inner = [template[j * KANA_GRID + i] for j in indices for i in indices]
        mean = reduce(add, inner, 0.0) / len(inner)
        centred = [value - mean for value in inner]
        result.append(_scaled(centred, _norm(centred)))
    return tuple(result)


@cache
def _blurred_templates(light: bool, corrected: bool = False) -> Tuple[Tuple[float, ...], ...]:
    """Pool 2 × 2 samples of the strongest blur and suppress light from adjacent tiles."""
    templates = _tables().blurs[-1]
    side = KANA_COARSE_GRID
    # Centred sum and difference of opposite edge profiles, decaying by a
    # factor of three for the neighbour estimate and four for the first read.
    if corrected:
        axes = ((23, -7, -16, -16, -7, 23), (121, 39, 9, -9, -39, -121))
        amount = 0.75
    else:
        axes = ((38, -13, -25, -25, -13, 38), (341, 84, 16, -16, -84, -341))
        amount = 0.9375
    result = []
    for full in templates.light if light else templates.dark:
        pooled = []
        for y in range(0, KANA_GRID, 2):
            for x in range(0, KANA_GRID, 2):
                p = y * KANA_GRID + x
                below = p + KANA_GRID
                pooled.append((full[p] + full[p + 1] + full[below] + full[below + 1]) * 0.25)
        if corrected:
            # Separable [1,3,1]/5 filter, repeating the closest edge sample.
            for step in (1, side):
                source = pooled.copy()
                for p, centre in enumerate(source):
                    i = (p // step) % side
                    left = source[p - step] if i else centre
                    right = source[p + step] if i + 1 < side else centre
                    pooled[p] = (left + centre * 3.0 + right) / 5.0
        mean = reduce(add, pooled, 0.0) / _COARSE_POINTS
        centred = [v - mean for v in pooled]
        weights = centred.copy()
        for axis in axes:
            dx = dy = 0.0
            for p, value in enumerate(centred):
                dx += value * axis[p % side]
                dy += value * axis[p // side]
            scale = amount / (side * sum(v * v for v in axis))
            for p in range(_COARSE_POINTS):
                weights[p] -= (dx * axis[p % side] + dy * axis[p // side]) * scale
        length = math.sqrt(reduce(add, map(mul, weights, centred), 0.0))
        result.append(_scaled(weights, length))
    return tuple(result)


@cache
def _neighbour_bias(light: bool) -> Tuple[Tuple[float, ...], ...]:
    """Score offsets for all 16 patterns of light neighbours in left, right, up, down order."""
    templates = _blurred_templates(light, True)
    edge = [1.0 / 3**i for i in range(KANA_COARSE_GRID)]
    result = []
    for mask in range(16):
        profile = []
        for y in range(KANA_COARSE_GRID):
            for x in range(KANA_COARSE_GRID):
                value = edge[x] if mask & 1 else 0.0
                if mask & 2:
                    value += edge[-1 - x]
                if mask & 4:
                    value += edge[y]
                if mask & 8:
                    value += edge[-1 - y]
                profile.append(value * (12.0 if light else 18.0))
        result.append(tuple(reduce(add, map(mul, profile, t), 0.0) for t in templates))
    return tuple(result)


class _Templates:
    """The templates of one blur at the :data:`KANA_GRID` points, each mean-centred: the
    tile's inside, every glyph's ink (a dark tile's template), and every glyph's light-tile
    template (inside less ink), with the lengths of the dark and light templates and both as
    unit vectors."""

    __slots__ = ("inside", "ink", "light_norm", "dark_norm", "light", "dark")

    def __init__(self) -> None:
        self.inside: Tuple[float, ...] = ()
        self.ink: List[Tuple[float, ...]] = []
        self.light_norm: List[float] = []
        self.dark_norm: List[float] = []
        self.light: List[Tuple[float, ...]] = []
        self.dark: List[Tuple[float, ...]] = []


class _Tables:
    """Every blur's templates and the coarse templates of every glyph under
    :data:`_COARSE_BLUR` at the :data:`KANA_COARSE_GRID` points, mean-centred and scaled to
    unit length: light tiles (inside less ink) and dark tiles (ink)."""

    __slots__ = ("blurs", "coarse_light", "coarse_dark")

    def __init__(self) -> None:
        inside_rows = _inside_rows()
        inside = _coverage(inside_rows)
        inks = [_coverage(_ink_rows(glyph, inside_rows)) for glyph in range(GLYPH_COUNT)]
        self.coarse_light: List[Tuple[float, ...]] = []
        self.coarse_dark: List[Tuple[float, ...]] = []
        blurs = []
        for index, sigma in enumerate(KANA_BLURS):
            plan = _blur_plan(sigma, index == _COARSE_BLUR)
            inside_blurred = _blur_raster(inside, plan)
            inside_points = _sample_raster(inside_blurred, KANA_GRID)
            if index == _COARSE_BLUR:
                coarse_inside = _sample_raster(inside_blurred, KANA_COARSE_GRID)
            templates = _Templates()
            templates.inside = tuple(inside_points)
            for ink in inks:
                ink_blurred = _blur_raster(ink, plan)
                ink_points = _sample_raster(ink_blurred, KANA_GRID)
                light = [a - b for a, b in zip(inside_points, ink_points)]
                light_norm = _norm(light)
                dark_norm = _norm(ink_points)
                templates.light_norm.append(light_norm)
                templates.dark_norm.append(dark_norm)
                templates.light.append(_scaled(light, light_norm))
                templates.dark.append(_scaled(ink_points, dark_norm))
                templates.ink.append(tuple(ink_points))
                if index == _COARSE_BLUR:
                    coarse_ink = _sample_raster(ink_blurred, KANA_COARSE_GRID)
                    coarse = [a - b for a, b in zip(coarse_inside, coarse_ink)]
                    self.coarse_light.append(_scaled(coarse, _norm(coarse)))
                    self.coarse_dark.append(_scaled(coarse_ink, _norm(coarse_ink)))
            blurs.append(templates)
        self.blurs: Tuple[_Templates, ...] = tuple(blurs)


_lock = threading.Lock()
_tables_built: Optional[_Tables] = None


def _tables() -> _Tables:
    """The reader's templates, built on first use."""
    global _tables_built
    tables = _tables_built
    if tables is None:
        with _lock:
            if _tables_built is None:
                _tables_built = _Tables()
            tables = _tables_built
    return tables


def _check_probe(glyph: int, i: int, j: int, side: int) -> None:
    if not 0 <= glyph < GLYPH_COUNT:
        raise IndexError("glyph index out of range")
    if not (0 <= i < side and 0 <= j < side):
        raise IndexError("grid point out of range")


def template_probe(blur: int, glyph: int, light: bool, i: int, j: int) -> float:
    """The template value of ``glyph`` (light or dark tile) under blur ``blur`` (an index into
    :data:`KANA_BLURS`) at grid point ``(i, j)``, mean-centred and scaled to unit length:
    what conformance tests compare an SDK's tables with."""
    if not 0 <= blur < len(KANA_BLURS):
        raise IndexError("blur index out of range")
    _check_probe(glyph, i, j, KANA_GRID)
    templates = _tables().blurs[blur]
    table = templates.light if light else templates.dark
    return table[glyph][j * KANA_GRID + i]


def coarse_template_probe(glyph: int, light: bool, i: int, j: int) -> float:
    """The coarse template value of ``glyph`` (light or dark tile) at coarse grid point
    ``(i, j)``: what conformance tests compare an SDK's tables with."""
    _check_probe(glyph, i, j, KANA_COARSE_GRID)
    tables = _tables()
    table = tables.coarse_light if light else tables.coarse_dark
    return table[glyph][j * KANA_COARSE_GRID + i]


def _sample_grid(
    image: Luma,
    pose: Pose,
    x: float,
    y: float,
    shift_x: float,
    shift_y: float,
    steps: Sequence[float],
) -> List[float]:
    """Samples the tile whose top-left corner is ``(x, y)`` (square coordinates), moved by
    the shift, at the grid points ``steps`` (offsets from the tile centre, rows ``b`` outer
    and columns ``a`` inner): the pose maps the tile's centre ``o`` and the points one unit
    to its right and below it (``o + u``, ``o + v``), and grid point ``(a, b)`` is sampled
    at ``(o + b v) + a u`` (bilinearly, clamped to the border, as
    :meth:`~iroha_petal.image.Luma.sample`). Returns raw luma values."""
    half = _HALF_TILE
    cx = x + half + shift_x
    cy = y + half + shift_y
    ox, oy = pose.apply(cx, cy)
    rx, ry = pose.apply(cx + 1.0, cy)
    dx, dy = pose.apply(cx, cy + 1.0)
    ux = rx - ox
    uy = ry - oy
    vx = dx - ox
    vy = dy - oy
    data = image.data
    w = image.width
    samples: List[float] = []
    append = samples.append
    # The samples are an affine image of the grid, so when the four corner samples lie a
    # pixel or more inside the image, every sample does: no clamp acts and the right and
    # lower neighbours always exist. The same arithmetic then runs without the border cases.
    first = steps[0]
    last = steps[-1]
    fwm2 = float(w - 2)
    fhm2 = float(image.height - 2)
    inside = True
    for b in (first, last):
        for a in (first, last):
            fx = ox + b * vx + a * ux - 0.5
            fy = oy + b * vy + a * uy - 0.5
            if not (1.0 <= fx <= fwm2 and 1.0 <= fy <= fhm2):
                inside = False
    if inside:
        for b in steps:
            row_x = ox + b * vx
            row_y = oy + b * vy
            for a in steps:
                fx = row_x + a * ux - 0.5
                fy = row_y + a * uy - 0.5
                x0 = int(fx)
                y0 = int(fy)
                tx = fx - x0
                ty = fy - y0
                r0 = y0 * w + x0
                r1 = r0 + w
                left = 1.0 - tx
                top = data[r0] * left + data[r0 + 1] * tx
                bottom = data[r1] * left + data[r1 + 1] * tx
                append(top * (1.0 - ty) + bottom * ty)
    else:
        sample = image.sample
        for b in steps:
            row_x = ox + b * vx
            row_y = oy + b * vy
            for a in steps:
                append(sample(row_x + a * ux, row_y + a * uy))
    return samples


def _sample_tile(
    image: Luma,
    pose: Pose,
    x: float,
    y: float,
    shift_x: float,
    shift_y: float,
    steps: Sequence[float],
) -> Tuple[List[float], float, float]:
    """Centre the samples and return their mean and energy for the template reader."""
    samples = _sample_grid(image, pose, x, y, shift_x, shift_y, steps)
    mean = reduce(add, samples, 0.0) / len(samples)
    centred = [value - mean for value in samples]
    energy = reduce(add, map(mul, centred, centred), 0.0)
    return centred, mean, energy


def _correlate(samples: Sequence[float], energy: float, template: Sequence[float]) -> float:
    """Correlation of mean-centred samples of energy ``energy`` with a unit, mean-centred
    template."""
    if energy <= 1e-9:
        return 0.0
    return reduce(add, map(mul, samples, template), -0.0) / math.sqrt(energy)


def _tile_in_image(image: Luma, pose: Pose, x: float, y: float) -> bool:
    """Whether every corner of the tile at ``(x, y)`` maps inside the image."""
    side = KANA_TILE
    width = float(image.width)
    height = float(image.height)
    for u, v in ((0.0, 0.0), (side, 0.0), (0.0, side), (side, side)):
        px, py = pose.apply(x + u, y + v)
        if not (px >= 0.0 and py >= 0.0 and px < width and py < height):
            return False
    return True


@dataclass(frozen=True)
class _FoundPilot:
    """A pilot as found: its tile centre, the shift that fits it best, its level and its
    polarity."""

    centre: Tuple[float, float]
    shift: Tuple[float, float]
    level: float
    light: bool


def _pilot_reach(y: float) -> float:
    """How far (canvas units) the pose can miss a pilot centred ``y`` units down the square
    (negative above it): 4 units at the square's edge, growing by 10 over a band's 290-unit
    height, because a lens's distortion grows away from the square the pose was fitted to."""
    beyond = -y if y < 0.0 else y - CANVAS
    return 4.0 + 10.0 * f64_min(f64_max(beyond, 0.0) / 290.0, 1.2)


_TILES = kana_tiles()


def _pilot_template(
    pilot: int,
    light_templates: Sequence[Sequence[float]],
    dark_templates: Sequence[Sequence[float]],
) -> Sequence[float]:
    """The template of what pilot ``pilot`` shows, from a light and a dark table."""
    glyph, light = KANA_PILOT_SYMBOLS[pilot]
    return light_templates[glyph] if light else dark_templates[glyph]


def _pilot_score(
    image: Luma, pose: Pose, tile: int, blur: int, shift: Tuple[float, float]
) -> float:
    """The correlation of a pilot tile's samples, moved by ``shift``, with its template under
    ``blur``."""
    t = _TILES[tile]
    if t.pilot is None:
        return -F64_MAX
    templates = _tables().blurs[blur]
    template = _pilot_template(t.pilot, templates.light, templates.dark)
    samples, _, energy = _sample_tile(image, pose, t.x, t.y, shift[0], shift[1], _FINE_STEPS)
    return _correlate(samples, energy, template)


def _coarse_pilot(image: Luma, pose: Pose, tile: int) -> Tuple[Tuple[float, float], float]:
    """Coarse search of a pilot: shifts on a :data:`_COARSE_STEP` grid within its
    :func:`_pilot_reach`, sampled on the coarse grid under the coarse template; returns the
    best shift and its correlation."""
    t = _TILES[tile]
    if t.pilot is None:
        return (0.0, 0.0), -F64_MAX
    tables = _tables()
    template = _pilot_template(t.pilot, tables.coarse_light, tables.coarse_dark)
    steps = math.floor(_pilot_reach(t.centre()[1]) / _COARSE_STEP)
    best_shift = (0.0, 0.0)
    best = -F64_MAX
    for dy in range(-steps, steps + 1):
        for dx in range(-steps, steps + 1):
            shift_x = _COARSE_STEP * dx
            shift_y = _COARSE_STEP * dy
            samples, _, energy = _sample_tile(
                image, pose, t.x, t.y, shift_x, shift_y, _COARSE_STEPS
            )
            score = _correlate(samples, energy, template)
            if score > best:
                best_shift = (shift_x, shift_y)
                best = score
    return best_shift, best


def _refine_pilot(
    image: Luma,
    pose: Pose,
    tile: int,
    blur: int,
    start: Tuple[float, float],
    steps: Sequence[float],
) -> Tuple[Tuple[float, float], float]:
    """Refines a pilot's shift under ``blur``: the best of the shifts one step around it, for
    steps of ``steps`` in turn (ties keep the earlier)."""
    best_shift = start
    best = _pilot_score(image, pose, tile, blur, start)
    for step in steps:
        cx, cy = best_shift
        for dy in (-1, 0, 1):
            for dx in (-1, 0, 1):
                if dx == 0 and dy == 0:
                    continue
                shift = (cx + step * dx, cy + step * dy)
                score = _pilot_score(image, pose, tile, blur, shift)
                if score > best:
                    best_shift = shift
                    best = score
    return best_shift, best


def _solve3(
    matrix: Sequence[Sequence[float]], right: Sequence[float]
) -> Optional[Tuple[float, float, float]]:
    """Solves the 3 x 3 system ``m x = r`` by Gauss-Jordan elimination with partial pivoting
    (of equal pivots the last, as Rust's ``max_by`` picks); ``None`` when a pivot is below
    ``1e-9``."""
    m = [list(row) for row in matrix]
    r = list(right)
    for col in range(3):
        pivot = col
        best = total_key(abs(m[col][col]))
        for row in range(col + 1, 3):
            key = total_key(abs(m[row][col]))
            if key >= best:
                best = key
                pivot = row
        if abs(m[pivot][col]) < 1e-9:
            return None
        m[col], m[pivot] = m[pivot], m[col]
        r[col], r[pivot] = r[pivot], r[col]
        pivot_row = m[col]
        for row in range(3):
            if row == col:
                continue
            target = m[row]
            factor = target[col] / pivot_row[col]
            for k in range(col, 3):
                target[k] -= factor * pivot_row[k]
            r[row] -= factor * r[col]
    return r[0] / m[0][0], r[1] / m[1][1], r[2] / m[2][2]


class _ShiftField:
    """The shift of every point of a band: an affine function of the tile centre fitted to
    the found pilots' shifts by least squares (``x`` scaled by 512 around the square's
    middle, ``y`` by 145 around the pilots' mean), or their mean shift when fewer than three
    pilots fit one."""

    __slots__ = ("x", "y", "y_centre")

    def __init__(self, pilots: Sequence[_FoundPilot]) -> None:
        n = len(pilots)
        y_centre = reduce(add, (p.centre[1] for p in pilots), -0.0) / n
        self.y_centre = y_centre
        self.x: Tuple[float, ...] = (reduce(add, (p.shift[0] for p in pilots), -0.0) / n, 0.0, 0.0)
        self.y: Tuple[float, ...] = (reduce(add, (p.shift[1] for p in pilots), -0.0) / n, 0.0, 0.0)
        if n < 3:
            return
        m = [[0.0] * 3 for _ in range(3)]
        rx = [0.0] * 3
        ry = [0.0] * 3
        half = CANVAS / 2.0
        for p in pilots:
            basis = (1.0, (p.centre[0] - half) / 512.0, (p.centre[1] - y_centre) / 145.0)
            for i in range(3):
                row = m[i]
                bi = basis[i]
                for j in range(3):
                    row[j] += bi * basis[j]
                rx[i] += bi * p.shift[0]
                ry[i] += bi * p.shift[1]
        x = _solve3(m, rx)
        y = _solve3(m, ry)
        if x is not None and y is not None:
            self.x = x
            self.y = y

    def at(self, centre: Tuple[float, float]) -> Tuple[float, float]:
        b1 = (centre[0] - CANVAS / 2.0) / 512.0
        b2 = (centre[1] - self.y_centre) / 145.0
        x = self.x
        y = self.y
        return (
            x[0] * 1.0 + x[1] * b1 + x[2] * b2,
            y[0] * 1.0 + y[1] * b1 + y[2] * b2,
        )


def _level_line(points: Sequence[Tuple[float, float]]) -> Optional[Tuple[float, float]]:
    """A level that varies linearly across the band, fitted by least squares to pilot levels
    against ``(x - 512) / 512``; a constant when the pilots do not spread."""
    if not points:
        return None
    n = len(points)
    mx = reduce(add, (p[0] for p in points), -0.0) / n
    my = reduce(add, (p[1] for p in points), -0.0) / n
    sxx = reduce(add, ((p[0] - mx) * (p[0] - mx) for p in points), -0.0)
    if sxx < 1e-6:
        return my, 0.0
    sxy = reduce(add, ((p[0] - mx) * (p[1] - my) for p in points), -0.0)
    slope = sxy / sxx
    return my - slope * mx, slope


@dataclass(frozen=True)
class TileReading:
    """What a band showed one data tile as."""

    #: Index into :func:`~iroha_petal.layout.kana_tiles`.
    tile: int
    #: Decided polarity.
    light: bool
    #: How far the tile's mean level lay from the threshold, in half-contrasts.
    light_margin: float
    #: Decided glyph.
    glyph: int
    #: How far the glyph's correlation led the runner-up's.
    glyph_lead: float


@dataclass(frozen=True)
class BandReading:
    """What a reader saw of one band."""

    #: The blur (sigma in canvas units) the pilots chose.
    blur: float
    #: Pilots found.
    pilots: int
    #: Every data tile of the band in data order, or ``None`` for tiles outside the image or
    #: where the pilots' levels show no contrast.
    tiles: Tuple[Optional[TileReading], ...]


def observe_band(image: Luma, frame: DecodedFrame, band: int) -> Optional[BandReading]:
    """Read one band's tiles, before any Reed-Solomon correction (for diagnostics); ``None``
    when fewer than two pilots are found or the pilots show no contrast between light and
    dark tiles (or the plane's buffer does not match its size)."""
    observed = _observe_band(image, frame, band, None)
    return observed[0] if observed else None


# Each visible tile stores dark and light glyph scores, then its raw mean level.
_GlyphScores = Tuple[List[float], List[float], float]


def _observe_band(
    image: Luma,
    frame: DecodedFrame,
    band: int,
    evidence: Optional[List[Optional[_GlyphScores]]],
) -> Optional[Tuple[BandReading, _ShiftField]]:
    _check_band(band)
    if len(image.data) != image.width * image.height:
        return None
    pose = frame.pose
    tiles = _TILES
    # coarse search of every pilot in view
    coarse: List[Tuple[int, Tuple[float, float]]] = []
    for tile in kana_pilot_tiles(band):
        t = tiles[tile]
        if not _tile_in_image(image, pose, t.x, t.y):
            continue
        shift, score = _coarse_pilot(image, pose, tile)
        if score >= _PILOT_COARSE_MIN:
            coarse.append((tile, shift))
    if len(coarse) < 2:
        return None
    # the blur under which the pilots, each at its best shift within a unit, correlate best
    blur = 0
    best = -F64_MAX
    for index in range(len(KANA_BLURS)):
        total = reduce(
            add,
            (_refine_pilot(image, pose, tile, index, shift, (1.0,))[1] for tile, shift in coarse),
            -0.0,
        )
        if total > best:
            best = total
            blur = index
    pilots: List[_FoundPilot] = []
    for tile, start in coarse:
        shift, score = _refine_pilot(image, pose, tile, blur, start, (1.0, 0.5, 0.25))
        if score < _PILOT_MIN:
            continue
        t = tiles[tile]
        _, level, _ = _sample_tile(image, pose, t.x, t.y, shift[0], shift[1], _FINE_STEPS)
        light = KANA_PILOT_SYMBOLS[t.pilot][1]  # type: ignore[index]
        pilots.append(_FoundPilot(t.centre(), shift, level, light))
    if len(pilots) < 2:
        return None
    field = _ShiftField(pilots)
    half = CANVAS / 2.0
    light_line = _level_line([((p.centre[0] - half) / 512.0, p.level) for p in pilots if p.light])
    dark_line = _level_line(
        [((p.centre[0] - half) / 512.0, p.level) for p in pilots if not p.light]
    )
    if light_line is None or dark_line is None:
        return None
    templates = _tables().blurs[blur]
    inside_template = templates.inside
    inks = templates.ink
    light_norms = templates.light_norm
    dark_norms = templates.dark_norm
    readings: List[Optional[TileReading]] = []
    for index, tile in enumerate(kana_data_tiles(band)):
        t = tiles[tile]
        if not _tile_in_image(image, pose, t.x, t.y):
            readings.append(None)
            continue
        centre = t.centre()
        shift_x, shift_y = field.at(centre)
        samples, mean, energy = _sample_tile(image, pose, t.x, t.y, shift_x, shift_y, _FINE_STEPS)
        x = (centre[0] - half) / 512.0
        high = light_line[0] + light_line[1] * x
        low = dark_line[0] + dark_line[1] * x
        contrast = (high - low) / 2.0
        if contrast <= 1.0:
            readings.append(None)
            continue
        threshold = (high + low) / 2.0
        # a light template is the inside less the ink, so one dot product with the inside
        # and one with each glyph's ink give both polarities' correlations
        scores = [0.0] * GLYPH_COUNT
        if evidence is not None:
            dark_scores = [0.0] * GLYPH_COUNT
            light_scores = [0.0] * GLYPH_COUNT
            evidence[index] = (dark_scores, light_scores, mean)
        if energy > 1e-9:
            root = math.sqrt(energy)
            inside = reduce(add, map(mul, samples, inside_template), -0.0)
            for g in range(GLYPH_COUNT):
                ink = reduce(add, map(mul, samples, inks[g]), -0.0)
                light = (inside - ink) / light_norms[g] / root
                dark = ink / dark_norms[g] / root
                scores[g] = f64_max(light, dark)
                if evidence is not None:
                    light_scores[g] = light
                    dark_scores[g] = dark
        first = 0
        for g in range(1, GLYPH_COUNT):
            if scores[g] > scores[first]:
                first = g
        second = -F64_MAX
        for g in range(GLYPH_COUNT):
            if g != first:
                second = f64_max(second, scores[g])
        readings.append(
            TileReading(
                tile=tile,
                light=mean > threshold,
                light_margin=abs(mean - threshold) / contrast,
                glyph=first,
                glyph_lead=scores[first] - second,
            )
        )
    return BandReading(blur=KANA_BLURS[blur], pilots=len(pilots), tiles=tuple(readings)), field


@dataclass(frozen=True)
class KanaResult:
    """A kana lane read from a capture, with the header (stream tag and frame) its check
    matched."""

    #: The lane data (atoms and check).
    result: LaneResult
    #: The header the check matched: the square's frame or a neighbouring one.
    header: LaneHeader


def _decode_kana_word(
    lane: KanaLane,
    header: LaneHeader,
    word: bytes,
    confidence: Sequence[float],
    *,
    verified_frame: bool = False,
    refit: bool = False,
) -> Optional[KanaResult]:
    """Rank erasures stably. A polarity-assisted retry must match that exact frame."""
    order = sorted(range(len(word)), key=lambda i: total_key(confidence[i]))
    if verified_frame:
        schedule = (7, 15, 23, 29)
        frames = (header.frame,)
    else:
        schedule = (0, 2, 4, 5, 8, 13) if lane.kind is KanaKind.POLARITY else (0, 4, 8, 11, 16)
        if refit:
            schedule = (0, 7, 13)
        frames = (header.frame, (header.frame + 1) & 0xFFFF, (header.frame - 1) & 0xFFFF)
    for erasures in schedule:
        positions = order[:erasures]
        trial = bytearray(word)
        for p in positions:
            trial[p] = 0
        try:
            data, corrected = decode_kana_lane_counted(lane, trial, positions)
        except RsError:
            continue
        for frame in frames:
            candidate = LaneHeader(header.tag, frame)
            if kana_packet(candidate, lane, data) is not None:
                return KanaResult(
                    result=LaneResult(data=data, corrected=corrected, erasures=len(positions)),
                    header=candidate,
                )
    return None


def _recover_polarity(
    lane: KanaLane, header: LaneHeader, evidence: Sequence[Optional[_GlyphScores]]
) -> Optional[KanaResult]:
    """Refit a threshold to visible data tiles, excluding the two fixed light tiles."""
    return _cluster_polarity(lane, header, [row[2] if row is not None else None for row in evidence])


def _cluster_polarity(
    lane: KanaLane, header: LaneHeader, values: Sequence[Optional[float]]
) -> Optional[KanaResult]:
    tiles = values[: KANA_POLARITY_WORD * 8]
    levels = [value for value in tiles if value is not None]
    if not levels:
        return None
    threshold = _two_means(levels)
    word = bytearray(KANA_POLARITY_WORD)
    confidence = [F64_MAX] * KANA_POLARITY_WORD
    for i, value in enumerate(tiles):
        delta = value - threshold if value is not None else 0.0
        if delta > 0:
            word[i >> 3] |= 1 << (7 - (i & 7))
        confidence[i >> 3] = f64_min(confidence[i >> 3], abs(delta))
    return _decode_kana_word(lane, header, bytes(word), confidence, refit=True)


def _soft_glyph(scores: Sequence[float]) -> Tuple[int, float]:
    """Estimate reliability from the whole distribution of template scores."""
    first = max(range(GLYPH_COUNT), key=scores.__getitem__)
    best = scores[first]
    mass = 0.0
    for score in scores:
        mass += math.exp((score - best) * 8.0 / (1.01 - best))
    return first, 1.0 / mass


def _blurred_glyph(
    samples: Sequence[float],
    energy: float,
    templates: Sequence[Sequence[float]],
    bias: Optional[Sequence[float]] = None,
) -> Tuple[int, float]:
    """Use the gap between the top two raw scores relative to sample energy."""
    if energy <= 1e-9:
        return 0, 0.0
    first = 0
    best = second = -math.inf
    for glyph, weights in enumerate(templates):
        score = reduce(add, map(mul, samples, weights), 0.0)
        if bias is not None:
            score -= bias[glyph]
        if score > best:
            first, best, second = glyph, score, best
        elif score > second:
            second = score
    gap = best - second
    scale = 16384.0 if bias is not None else 4096.0
    return first, gap * gap / (gap * gap + energy / scale)


def _glyph_retries(reading: BandReading) -> Tuple[bool, bool]:
    """Select the ordinary resample and the neighbour correction independently."""
    missing = 0
    count = 0
    lead = 0.0
    for i, tile in enumerate(reading.tiles):
        if i & 1 and (tile is None or reading.tiles[i - 1] is None):
            missing += 1
        if tile is not None:
            count += 1
            lead += tile.glyph_lead
    if missing > KANA_GLYPH_PARITY or not count:
        return False, False
    mean = lead / count
    if reading.blur == KANA_BLURS[-1]:
        return mean >= 3 / 64, 11 / 256 <= mean < 1 / 16
    return mean >= 0.06, False


def _neighbour_masks(band: int, signs: bytes) -> bytearray:
    """Rebuild the whole band, including clipped tiles, on a dark padded lattice."""
    stride = KANA_COLUMNS + 2
    grid = bytearray((KANA_ROWS + 2) * stride)
    for pilot, index in enumerate(kana_pilot_tiles(band)):
        tile = _TILES[index]
        grid[(tile.row + 1) * stride + tile.column + 1] = KANA_PILOT_SYMBOLS[pilot][1]
    cells = []
    for i, index in enumerate(kana_data_tiles(band)):
        tile = _TILES[index]
        cell = (tile.row + 1) * stride + tile.column + 1
        cells.append(cell)
        grid[cell] = i >= KANA_POLARITY_WORD * 8 or (signs[i >> 3] >> (7 - (i & 7))) & 1
    return bytearray(
        grid[p - 1] | grid[p + 1] << 1 | grid[p - stride] << 2 | grid[p + stride] << 3
        for p in cells
    )


def _recover_glyphs(
    lane: KanaLane,
    polarity: KanaResult,
    evidence: Sequence[Optional[_GlyphScores]],
    *,
    inner: Optional[Tuple[Luma, Pose, _ShiftField, float]] = None,
    corrected: bool = False,
    saved: Optional[List[Optional[Tuple[List[float], float, float]]]] = None,
) -> Optional[KanaResult]:
    """Reconstruct even the polarity parity bits before selecting glyph scores."""
    signs = encode_kana_lane(KANA_LANES[2 * lane.band], polarity.result.data)
    if inner is not None:
        image, pose, field, blur = inner
        tiles = kana_data_tiles(lane.band)
        blurred = blur == KANA_BLURS[-1]
        if blurred:
            templates = (_blurred_templates(False, corrected), _blurred_templates(True, corrected))
            if corrected:
                masks = _neighbour_masks(lane.band, signs)
                biases = (_neighbour_bias(False), _neighbour_bias(True))
        else:
            templates = (_inner_templates(blur, False), _inner_templates(blur, True))

    def classify(i: int) -> Optional[Tuple[int, float]]:
        scores = evidence[i]
        if scores is None:
            return None
        light = _verified_light(signs, i)
        if inner is None:
            return _soft_glyph(scores[light])
        sample = saved[i] if saved is not None else None
        if sample is None:
            # The first pass may have stopped early on high uncertainty.
            tile = _TILES[tiles[i]]
            sx, sy = field.at(tile.centre())
            sample = _sample_tile(
                image, pose, tile.x, tile.y, sx / 2, sy / 2,
                _COARSE_STEPS if blurred else _INNER_STEPS,
            )
            if saved is not None:
                saved[i] = sample
        samples, _, energy = sample
        if blurred:
            bias = biases[light][masks[i]] if corrected else None
            return _blurred_glyph(samples, energy, templates[light], bias)
        return _soft_glyph([_correlate(samples, energy, t) for t in templates[light]])

    return _soft_word(lane, polarity.header, classify)


def _verified_light(signs: bytes, i: int) -> bool:
    return i >= KANA_POLARITY_WORD * 8 or bool(signs[i >> 3] & (1 << (7 - (i & 7))))


def _soft_word(
    lane: KanaLane,
    header: LaneHeader,
    classify: Callable[[int], Optional[Tuple[int, float]]],
    retry: Optional[Callable[[bytes], Optional[KanaResult]]] = None,
    prediction_limit: float = 48.0,
) -> Optional[KanaResult]:
    """Both readers use the same erasure ranking and exact verified frame check."""
    word = bytearray(KANA_GLYPH_WORD)
    confidence = [1.0] * KANA_GLYPH_WORD
    uncertainty = 0.0
    for i in range(KANA_DATA_TILES):
        byte = i >> 1
        choice = classify(i)
        if choice is None:
            confidence[byte] = 0.0
        else:
            glyph, probability = choice
            word[byte] |= glyph if i & 1 else glyph << 4
            confidence[byte] *= probability
        if i & 1:
            uncertainty += 1.0 - confidence[byte]
            if uncertainty > prediction_limit:
                return None
    # A complete prediction can guide the next fit even when too uncertain to decode.
    packed = bytes(word)
    result = None
    if uncertainty <= 48.0:
        result = _decode_kana_word(lane, header, packed, confidence, verified_frame=True)
    return retry(packed) if result is None and retry is not None else result


def _compact_scale(pose: Pose) -> bool:
    """Measure the projected glyph along both axes, including lens distortion."""
    centre = CANVAS / 2
    half = KANA_GLYPH_BOX / 2
    lx, ly = pose.apply(centre - half, centre)
    rx, ry = pose.apply(centre + half, centre)
    tx, ty = pose.apply(centre, centre - half)
    bx, by = pose.apply(centre, centre + half)
    horizontal = (rx - lx) * (rx - lx) + (ry - ly) * (ry - ly)
    vertical = (bx - tx) * (bx - tx) + (by - ty) * (by - ty)
    return 50 <= horizontal + vertical <= 112.5


_PREDICTION_LIMIT = 68.0
_OPTICAL_LIMIT = 52.0
_RECALIBRATION_COLUMNS = tuple(
    tuple(zip(*rows[:GLYPH_COUNT], strict=True)) for rows in KANA_RECALIBRATED
)
_STRIP_WIDTH = 12
_STRIPS = math.ceil(KANA_COLUMNS / _STRIP_WIDTH)
# The refined table starts with the same 36 taps, four mask rows and intercept.
_SPILL_ROW = _COARSE_POINTS + 5
_RESIDUAL_ROW = _SPILL_ROW + 4 * GLYPH_COUNT
_SYMBOL_ROW = _RESIDUAL_ROW + _COARSE_POINTS
_MASK_ROW = _SYMBOL_ROW + GLYPH_COUNT


@cache
def _compact_templates(
    light: bool, refined: bool, optical: bool,
) -> Tuple[Tuple[Tuple[int, ...], ...], Tuple[Tuple[int, ...], ...]]:
    """Transpose the weights per glyph and fold each neighbour mask into its intercept."""
    if optical:
        rows = KANA_OPTICAL[light]
        mask_row, intercept = 135, 203
    else:
        rows = (KANA_REFINED if refined else KANA_WEIGHTS)[light]
        mask_row, intercept = _COARSE_POINTS, _COARSE_POINTS + 4
    columns = tuple(zip(*rows[:mask_row]))
    offsets = tuple(
        tuple(
            rows[intercept][g] + sum(rows[mask_row + b][g] for b in range(4) if mask & (1 << b))
            for g in range(GLYPH_COUNT)
        )
        for mask in range(16)
    )
    return columns, offsets


def _compact_glyph(
    centred: Sequence[int], light: bool, mask: int, correction: Optional[Sequence[int]] = None,
    *, optical_scores: Optional[List[int]] = None,
) -> Tuple[int, float]:
    """Score all glyphs in exact integer arithmetic, keeping the first maximum on ties."""
    columns, offsets = _compact_templates(light, correction is not None, optical_scores is not None)
    intercept = offsets[mask]
    if correction is not None:
        intercept = tuple(map(add, intercept, correction))
    first = 0
    best = second = -math.inf
    for g, weights in enumerate(columns):
        score = sum(map(mul, centred, weights), intercept[g])
        if optical_scores is not None:
            optical_scores.append(score)
        if score > best:
            first, best, second = g, score, best
        elif score > second:
            second = score
    gap = float(best - second)
    return first, gap * gap / (gap * gap + 65536.0)


def _refine_compact(
    lane: KanaLane, header: LaneHeader, signs: bytes, masks: bytearray,
    taps: Sequence[Optional[List[int]]], word: bytes, pedestals: Sequence[int],
) -> Optional[KanaResult]:
    """Pool the first decisions by polarity and 12-column strip, then correct adjacent spill."""
    stride = KANA_COLUMNS + 2
    directions = (-1, 1, -stride, stride)
    grid = [0] * ((KANA_ROWS + 2) * stride)
    counts = [0] * (2 * _STRIPS)
    sums = [[0] * _COARSE_POINTS for _ in counts]
    corrections = [[0] * GLYPH_COUNT for _ in counts]
    confidence = [0.0] * KANA_DATA_TILES
    tiles = kana_data_tiles(lane.band)
    for i, samples in enumerate(taps):
        if samples is None:
            continue
        tile = _TILES[tiles[i]]
        light = _verified_light(signs, i)
        rows = KANA_REFINED[light]
        group = light * _STRIPS + tile.column // _STRIP_WIDTH
        guess = word[i >> 1] & 15 if i & 1 else word[i >> 1] >> 4
        counts[group] += 1
        sums[group] = list(map(add, sums[group], samples))
        correction = list(map(add, corrections[group], rows[_SYMBOL_ROW + guess]))
        for bit in range(4):
            if masks[i] & (1 << bit):
                correction = list(map(add, correction, rows[_MASK_ROW + bit]))
        corrections[group] = correction
        # Signed (glyph + 1) leaves zero for pilots, missing tiles and the padded border.
        grid[(tile.row + 1) * stride + tile.column + 1] = (1 if light else -1) * (guess + 1)

    # Project the taps only once per group. Truncate each signed average towards zero.
    for group, count in enumerate(counts):
        if count:
            columns = zip(*KANA_REFINED[group // _STRIPS][_RESIDUAL_ROW:_SYMBOL_ROW])
            corrections[group] = [
                int(sum(map(mul, sums[group], column), offset) / count)
                for column, offset in zip(columns, corrections[group])
            ]

    def classify(i: int) -> Optional[Tuple[int, float]]:
        samples = taps[i]
        if samples is None:
            return None
        tile = _TILES[tiles[i]]
        light = _verified_light(signs, i)
        rows = KANA_REFINED[light]
        correction = corrections[light * _STRIPS + tile.column // _STRIP_WIDTH]
        cell = (tile.row + 1) * stride + tile.column + 1
        for direction, delta in enumerate(directions):
            neighbour = grid[cell + delta]
            if neighbour:
                row = rows[_SPILL_ROW + direction * GLYPH_COUNT + abs(neighbour) - 1]
                correction = list(map(add if neighbour > 0 else sub, correction, row))
        choice = _compact_glyph(samples, light, masks[i], correction)
        confidence[i] = choice[1]
        return choice

    def retry(refined: bytes) -> Optional[KanaResult]:
        return _optical_compact(lane, header, signs, masks, taps, refined, pedestals, confidence)

    return _soft_word(lane, header, classify, retry, _PREDICTION_LIMIT)


class _OpticalPlane:
    """Estimate residual lighting over a band for one ink polarity and nine pooled samples."""

    def __init__(self) -> None:
        self.n = self.x = self.y = self.xx = self.yy = 0
        self.total = [0] * 9
        self.tx = [0] * 9
        self.ty = [0] * 9

    def add(self, x: int, y: int, residual: Sequence[int]) -> None:
        self.n += 1
        self.x += x
        self.xx += x * x
        self.y += y
        self.yy += y * y
        for k, value in enumerate(residual):
            self.total[k] += value
            self.tx[k] += x * value
            self.ty[k] += y * value

    def fit(self) -> None:
        # Both polarities were required for the first read. Reuse the sums for the coefficients.
        n, x, y = self.n, self.x, self.y
        dx = n * self.xx - x * x
        dy = n * self.yy - y * y
        for k, total in enumerate(self.total):
            self.tx[k] = int(16 * (n * self.tx[k] - x * total) / dx) if dx else 0
            self.ty[k] = int(16 * (n * self.ty[k] - y * total) / dy) if dy else 0
            self.total[k] = int((16 * total - x * self.tx[k] - y * self.ty[k]) / n)

    def at(self, x: int, y: int) -> List[int]:
        return [
            max(-512, min(512, (b + x * bx + y * by + 8) >> 4))
            for b, bx, by in zip(self.total, self.tx, self.ty, strict=True)
        ]


def _optical_features(r: Sequence[int], light: bool, pedestals: Sequence[int]) -> List[int]:
    """Quantize brightness, gradients, centre contrast and the two band levels."""
    total = sum(r)
    features = (
        (total + 36) // 72,
        (r[6] + r[7] + r[8] - r[0] - r[1] - r[2] + 18) // 36,
        (r[2] + r[5] + r[8] - r[0] - r[3] - r[6] + 12) // 24,
        (9 * r[4] - total + 36) // 72,
        2 * (pedestals[1] - pedestals[0] - 50),
        (pedestals[light] - (182 if light else 133) + 1) // 2,
    )
    return [max(-32, min(32, value)) for value in features]


def _adjust_scores(
    scores: List[List[int]], tiles: Sequence[int], signs: bytes, taps: Sequence[Optional[List[int]]],
) -> List[List[int]]:
    """Estimate spatial score bias and confidence separately for dark and light tiles."""
    for light in (False, True):
        positions = []
        residuals = []
        for i, row in enumerate(scores):
            if taps[i] is None or _verified_light(signs, i) != light:
                continue
            tile = _TILES[tiles[i]]
            x, y = tile.column - 17, 2 * tile.row - 9
            positions.append((i, (x, y, x * y, x * x, y * y)))
            best = row.index(max(row))
            expected = KANA_EXPECTED[light][best]
            residual = [max(-32768, min(32767, a - b)) for a, b in zip(row, expected, strict=True)]
            gap = row[best] - max(v for j, v in enumerate(row) if j != best)
            residual.append(min(2048, gap))
            residuals.append(residual)

        n = len(positions)
        if not n:
            continue
        # Fit each axis separately. Slopes and intercepts use eight
        # fractional bits and truncate toward zero until the final rounding.
        columns = tuple(zip(*residuals, strict=True))
        totals = [sum(column) for column in columns]
        sums = []
        slopes = []
        for axis in zip(*(p for _, p in positions), strict=True):
            u = sum(axis)
            sums.append(u)
            d = n * sum(map(mul, axis, axis)) - u * u
            slopes.append([
                int(256 * (n * sum(map(mul, axis, column)) - u * total) / d) if d else 0
                for column, total in zip(columns, totals, strict=True)
            ])
        offsets = [
            int((256 * totals[j] - sum(map(mul, sums, weights))) / n)
            for j, weights in enumerate(zip(*slopes, strict=True)) if j < GLYPH_COUNT
        ]
        # Confidence varies on the two linear axes. The sixteen score
        # corrections also use both squared terms and their interaction.
        for i, pos in positions:
            h = sum((n * pos[k] - sums[k]) * slopes[k][-1] for k in (0, 1))
            gain = max(128, min(384, 256 + int(h / max(1, totals[-1]))))
            scale = (9 * gain + 4) // 8 if light else gain
            row = scores[i]
            for j, offset in enumerate(offsets):
                bias = offset + sum(p * slope[j] for p, slope in zip(pos, slopes, strict=True))
                corrected = row[j] - max(-32768, min(32767, (bias + 128) // 256))
                row[j] = (corrected * scale + 128) // 256
    return scores


def _neighbour_scores(
    scores: List[List[int]], signs: bytes, masks: bytearray, taps: Sequence[Optional[List[int]]],
) -> List[List[int]]:
    """Measure the residual effect of verified neighbour polarities on spatial scores."""
    # Groups 0–7 split each direction by polarity and 8–15 by agreement
    # with the tile. Both comparisons use the same whole-band mean.
    totals = [[0] * GLYPH_COUNT for _ in range(17)]
    counts = [0] * len(totals)
    visible = []
    for i, row in enumerate(scores):
        if taps[i] is None:
            continue
        light = _verified_light(signs, i)
        expected = KANA_EXPECTED[light][row.index(max(row))]
        residual = [max(-3072, min(3072, a - b)) for a, b in zip(row, expected, strict=True)]
        mask = masks[i]
        agreement = mask if light else mask ^ 15
        bits = mask | (agreement << 4)
        groups = tuple(2 * k + ((bits >> k) & 1) for k in range(8))
        visible.append((row, groups))
        for group in (*groups, 16):
            counts[group] += 1
            totals[group] = list(map(add, totals[group], residual))

    # Keep eight fractional bits and truncate signed means toward zero.
    for group, count in enumerate(counts):
        if count:
            totals[group] = [int(256 * value / count) for value in totals[group]]
    for row, groups in visible:
        for j, mean in enumerate(totals[16]):
            raw = sum(totals[k][j] for k in groups[:4]) - 4 * mean
            same = sum(totals[k][j] for k in groups[4:]) - 4 * mean
            row[j] -= (3 * raw + 6 * same + 512) // 1024
    return scores


def _optical_compact(
    lane: KanaLane, header: LaneHeader, signs: bytes, masks: bytearray,
    taps: Sequence[Optional[List[int]]], word: bytes, pedestals: Sequence[int],
    confidence: Sequence[float],
) -> Optional[KanaResult]:
    """Fit all visible tiles, then rescore only the uncertain glyphs without resampling."""
    stride = KANA_COLUMNS + 2
    directions = (-1, 1, -stride, stride)
    grid = [0] * ((KANA_ROWS + 2) * stride)
    pooled: List[Sequence[int]] = [(0,) * 9] * len(grid)
    planes = (_OpticalPlane(), _OpticalPlane())
    tiles = kana_data_tiles(lane.band)
    for i, samples in enumerate(taps):
        if samples is None:
            continue
        tile = _TILES[tiles[i]]
        light = _verified_light(signs, i)
        profiles = KANA_PROFILES[light]
        guess = word[i >> 1] & 15 if i & 1 else word[i >> 1] >> 4
        cell = (tile.row + 1) * stride + tile.column + 1
        grid[cell] = (1 if light else -1) * (guess + 1)
        pooled[cell] = [
            samples[p] + samples[p + 1] + samples[p + 6] + samples[p + 7]
            for p in (0, 2, 4, 12, 14, 16, 24, 26, 28)
        ]
        residual = [8 * z - b for z, b in zip(pooled[cell], profiles[guess], strict=True)]
        for j in range(4):
            if masks[i] & (1 << j):
                residual = list(map(sub, residual, profiles[GLYPH_COUNT + j]))
        planes[light].add(tile.column - 17, 2 * tile.row - 9, residual)
    for plane in planes:
        plane.fit()

    scores: List[List[int]] = [[] for _ in taps]

    def optical(i: int, samples: List[int]) -> Tuple[int, float]:
        tile = _TILES[tiles[i]]
        cell = (tile.row + 1) * stride + tile.column + 1
        light = _verified_light(signs, i)
        rows = KANA_OPTICAL[light]
        r = planes[light].at(tile.column - 17, 2 * tile.row - 9)
        features = _optical_features(r, light, pedestals)
        # The first 135 rows use the original taps, fitted residual, four neighbouring
        # pools and the 54 interactions of the tile's own pool with the lighting features.
        inputs = samples + r
        correction = [0] * GLYPH_COUNT
        for direction, delta in enumerate(directions):
            inputs.extend(pooled[cell + delta])
            neighbour = grid[cell + delta]
            if neighbour:
                row = rows[139 + direction * GLYPH_COUNT + abs(neighbour) - 1]
                correction = list(map(add if neighbour > 0 else sub, correction, row))
        inputs.extend((z * h + 16) >> 5 for z in pooled[cell] for h in features)
        return _compact_glyph(inputs, light, masks[i], correction, optical_scores=scores[i])

    def classify(i: int) -> Optional[Tuple[int, float]]:
        samples = taps[i]
        if samples is None:
            return None
        if confidence[i] >= 0.9:
            return (word[i >> 1] & 15 if i & 1 else word[i >> 1] >> 4), confidence[i]
        return optical(i, samples)

    def recalibrate() -> List[List[int]]:
        # Preserve a neutral row for missing tiles, even with a nonzero intercept.
        for i, samples in enumerate(taps):
            if samples is None:
                continue
            light = _verified_light(signs, i)
            bias = KANA_RECALIBRATED[light][GLYPH_COUNT]
            scores[i] = [
                bias[g] + (sum(map(mul, scores[i], weights), 128) >> 8)
                for g, weights in enumerate(_RECALIBRATION_COLUMNS[light])
            ]
        return scores

    def retry(_: bytes) -> Optional[KanaResult]:
        # Only now score the confident tiles. A missing tile has no preference.
        for i, samples in enumerate(taps):
            if samples is None:
                scores[i] = [0] * GLYPH_COUNT
            elif not scores[i]:
                optical(i, samples)
        return _recover_binary_glyphs(
            lane, header, scores, recalibrate, lambda: _adjust_scores(scores, tiles, signs, taps),
            lambda: _neighbour_scores(scores, signs, masks, taps),
            lambda i: (_verified_light(signs, i), masks[i]) if taps[i] is not None else None,
        )

    return _soft_word(lane, header, classify, retry, _OPTICAL_LIMIT)


def _recover_binary_glyphs(
    lane: KanaLane, header: LaneHeader, scores: Sequence[Sequence[int]],
    recalibrate: Optional[Callable[[], Sequence[Sequence[int]]]] = None,
    adjust: Optional[Callable[[], Sequence[Sequence[int]]]] = None,
    neighbours: Optional[Callable[[], Sequence[Sequence[int]]]] = None,
    context: Optional[Callable[[int], Optional[Tuple[bool, int]]]] = None,
) -> Optional[KanaResult]:
    """Check all 33 parity bytes and the exact frame once, after ranking candidates."""
    candidate = solve_glyph_word(scores, _WHITENING[lane], recalibrate, adjust, neighbours, context)
    if candidate is None:
        return None
    transmitted, corrected = candidate
    try:
        data, changes = decode_kana_lane_counted(lane, transmitted)
    except RsError:
        return None
    if changes or kana_packet(header, lane, data) is None:
        return None
    return KanaResult(result=LaneResult(data=data, corrected=corrected, erasures=0), header=header)


def _compact_pair(
    image: Luma, pose: Pose, band: int, header: LaneHeader
) -> Optional[Tuple[KanaResult, KanaResult]]:
    """A single unshifted sample grid can settle both words without fitting pilots."""
    taps: List[Optional[List[int]]] = [None] * KANA_DATA_TILES
    levels: List[Optional[int]] = [None] * KANA_DATA_TILES
    missing = 0
    for i, index in enumerate(kana_data_tiles(band)):
        tile = _TILES[index]
        if _tile_in_image(image, pose, tile.x, tile.y):
            raw = _sample_grid(image, pose, tile.x, tile.y, 0.0, 0.0, _COARSE_STEPS)
            samples = [math.floor(value + 0.5) for value in raw]
            taps[i] = samples
            levels[i] = sum(samples)
        if i & 1 and (taps[i - 1] is None or taps[i] is None):
            missing += 1
            if missing > KANA_GLYPH_PARITY:
                return None
    lane = KANA_LANES[2 * band]
    polarity = _cluster_polarity(lane, header, levels)
    if polarity is None:
        return None
    signs = encode_kana_lane(lane, polarity.result.data)
    sums = [0, 0]
    counts = [0, 0]
    for i, level in enumerate(levels):
        if level is not None:
            light = _verified_light(signs, i)
            sums[light] += level
            counts[light] += _COARSE_POINTS
    if not all(counts):
        return None
    pedestals = [(total + n // 2) // n for total, n in zip(sums, counts)]
    masks = _neighbour_masks(band, signs)
    glyph_lane = KANA_LANES[2 * band + 1]

    def classify(i: int) -> Optional[Tuple[int, float]]:
        samples = taps[i]
        if samples is None:
            return None
        light = _verified_light(signs, i)
        pedestal = pedestals[light]
        centred = [value - pedestal for value in samples]
        taps[i] = centred
        return _compact_glyph(centred, light, masks[i])

    def retry(word: bytes) -> Optional[KanaResult]:
        return _refine_compact(glyph_lane, polarity.header, signs, masks, taps, word, pedestals)

    glyphs = _soft_word(glyph_lane, polarity.header, classify, retry, _PREDICTION_LIMIT)
    return (polarity, glyphs) if glyphs is not None else None


_NO_SKIP = (False,) * KANA_BANDS


def read_kana(
    image: Luma,
    frame: DecodedFrame,
    header: LaneHeader,
    skip: Sequence[bool] = _NO_SKIP,
) -> Tuple[Optional[KanaResult], ...]:
    """Read the kana lanes of the bands not in ``skip`` (one flag per band, band 0 first) of
    a capture whose square ``frame`` decoded under ``header`` (the stream tag and frame its
    lanes name).

    For glyphs around 5–7.5 pixels wide, a compact read first tries to verify both lanes
    together. Complete predictions can guide corrections for local brightness and adjacent
    glyphs, then a fitted lighting model can rescore uncertain tiles. If its erasure trials
    fail, the binary solver can recalibrate scores and correct spatial bias. It selects one
    word across up to four rankings for exact parity and frame checks.
    The pilot pass tries 0, 2, 4, 5, 8 and 13 erasures on polarity and 0, 4, 8, 11
    and 16 on glyphs. If polarity fails, fit a new threshold to the visible data
    tiles and retry at 0, 7 and 13 erasures. A failed glyph word may use verified polarity to
    retry with soft scores under that exact frame. A final read uses the central 8 × 8
    samples or, at the strongest blur, a 6 × 6 grid across the whole tile with reduced
    sensitivity to light from its neighbours. A weak band can also use the verified
    polarity to remove light from adjacent tiles on the same samples. Every read must pass
    :func:`kana_check`. A first-pass byte's confidence is the least of
    its tiles' (a tile that is not read has confidence 0 and shows 0 bits). Returns four
    entries in the order ``P0``, ``K0``, ``P1``, ``K1``, ``None`` where no lane was read;
    :func:`kana_packet` turns a result into atoms under its :attr:`KanaResult.header`.

    ``image`` is the luma plane ``frame`` was decoded from (``frame.pose`` maps into its
    pixel coordinates).
    """
    skip = tuple(bool(s) for s in skip)
    if len(skip) != KANA_BANDS:
        raise ValueError("skip names the two bands")
    results: List[Optional[KanaResult]] = [None] * len(KANA_LANES)
    if len(image.data) != image.width * image.height or all(skip):
        return tuple(results)
    compact = _compact_scale(frame.pose)
    for band in range(KANA_BANDS):
        if skip[band]:
            continue
        if compact:
            pair = _compact_pair(image, frame.pose, band, header)
            if pair is not None:
                results[2 * band], results[2 * band + 1] = pair
                continue
        evidence: List[Optional[_GlyphScores]] = [None] * KANA_DATA_TILES
        observed = _observe_band(image, frame, band, evidence)
        if observed is None:
            continue
        reading, field = observed
        polarity = bytearray(KANA_POLARITY_WORD)
        polarity_confidence = [F64_MAX] * KANA_POLARITY_WORD
        glyphs = bytearray(KANA_GLYPH_WORD)
        glyph_confidence = [F64_MAX] * KANA_GLYPH_WORD
        bits = KANA_POLARITY_WORD * 8
        for i, tile in enumerate(reading.tiles):
            if tile is None:
                light, margin, glyph, lead = False, 0.0, 0, 0.0
            else:
                light, margin, glyph, lead = (
                    tile.light,
                    tile.light_margin,
                    tile.glyph,
                    tile.glyph_lead,
                )
            if i < bits:
                if light:
                    polarity[i >> 3] |= 1 << (7 - (i & 7))
                polarity_confidence[i >> 3] = f64_min(polarity_confidence[i >> 3], margin)
            glyphs[i >> 1] |= glyph << 4 if i % 2 == 0 else glyph
            glyph_confidence[i >> 1] = f64_min(glyph_confidence[i >> 1], lead)
        results[2 * band] = _decode_kana_word(
            KANA_LANES[2 * band], header, bytes(polarity), polarity_confidence
        )
        if results[2 * band] is None:
            results[2 * band] = _recover_polarity(KANA_LANES[2 * band], header, evidence)
        results[2 * band + 1] = _decode_kana_word(
            KANA_LANES[2 * band + 1], header, bytes(glyphs), glyph_confidence
        )
        verified = results[2 * band]
        if verified is not None and results[2 * band + 1] is None:
            lane = KANA_LANES[2 * band + 1]
            result = _recover_glyphs(lane, verified, evidence)
            if result is None:
                ordinary, corrected = _glyph_retries(reading)
                inner = (image, frame.pose, field, reading.blur)
                saved = [None] * KANA_DATA_TILES if ordinary and corrected else None
                if ordinary:
                    result = _recover_glyphs(lane, verified, evidence, inner=inner, saved=saved)
                if result is None and corrected:
                    result = _recover_glyphs(
                        lane, verified, evidence, inner=inner, saved=saved, corrected=True
                    )
            results[2 * band + 1] = result
    return tuple(results)
