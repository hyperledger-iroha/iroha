# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""The card: katakana glyphs, the band layout, the kana lane codec, the band reader and the
session's band tries (ports of the ``glyphs.rs``, ``kana.rs`` and card ``layout.rs`` unit
tests, the reference's katakana render test and its upright-camera session test)."""

from __future__ import annotations

import math
import unittest
from dataclasses import replace
from functools import reduce
from operator import add
from typing import Callable, List

from petal_test_support import (
    FIXTURES,
    camera_homography,
    capture,
    captures_fixture,
    decode_test_payload,
    luma_of,
    payload,
    rendered,
)

from iroha_petal import (
    CAPTURE_BUDGET_MS,
    DecodedFrame,
    FrameCells,
    LaneHeader,
    Luma,
    RenderOptions,
    RsError,
    ScanSession,
    StreamEncoder,
    Work,
    WorkKind,
    Xorshift32,
    decode_frame,
    render_frame,
    render_square,
)
from iroha_petal.glyphs import (
    GLYPH_CHARS,
    GLYPH_COUNT,
    GLYPH_GRID,
    STROKE_WIDTH,
    STROKES,
    inked_flags,
    is_inked,
)
from iroha_petal.kana import (
    KANA_BLURS,
    KANA_COARSE_GRID,
    KANA_DATA_TILES,
    KANA_GLYPH_WORD,
    KANA_GRID,
    KANA_ID_BASE,
    KANA_LANES,
    KANA_POLARITY_WORD,
    KANA_TILE_COUNT,
    KanaKind,
    KanaLane,
    KanaSymbol,
    _blurred_glyph,
    _blurred_templates,
    _decode_kana_word,
    _glyph_retries,
    _inner_templates,
    _neighbour_bias,
    _neighbour_masks,
    _observe_band,
    _recover_binary_glyphs,
    _recover_glyphs,
    _recover_polarity,
    _soft_glyph,
    coarse_template_probe,
    decode_kana_lane_counted,
    encode_kana_lane,
    glyph_word,
    kana_check,
    kana_data,
    kana_first_id,
    kana_packet,
    observe_band,
    pilot_symbols,
    polarity_word,
    read_kana,
    set_kana_symbols,
    template_probe,
)
from iroha_petal.layout import (
    CANVAS,
    CARD_HEIGHT,
    KANA_BAND_HEIGHT,
    KANA_BANDS,
    KANA_GLYPH_BOX,
    KANA_PILOT_SYMBOLS,
    KANA_PILOTS,
    KANA_ROWS,
    KANA_TILE,
    SQUARE_TOP,
    kana_data_tiles,
    kana_inked,
    kana_inside,
    kana_pilot_tiles,
    kana_tile_at,
    kana_tiles,
)
from iroha_petal.render import Palette, card_height_px, draw_list, kana_glyph_strokes
from iroha_petal.rs import ReedSolomon
from iroha_petal.session import KANA_BACKOFF, KANA_MEMORY
from iroha_petal.turns import turn_first_id


def coverage(glyph: int) -> list:
    """Inked share of every cell of an 8 x 8 grid over the design square."""
    cell = GLYPH_GRID / 8.0
    values = []
    for i in range(64):
        u, v = float(i % 8), float(i // 8)
        inked = 0
        for sy in range(8):
            for sx in range(8):
                x = (u + (sx + 0.5) / 8.0) * cell
                y = (v + (sy + 0.5) / 8.0) * cell
                inked += is_inked(glyph, x, y)
        values.append(inked / 64.0)
    return values


class GlyphTest(unittest.TestCase):
    def test_every_glyph_has_ink_inside_the_design_grid(self) -> None:
        self.assertEqual(len(GLYPH_CHARS), GLYPH_COUNT)
        self.assertEqual((GLYPH_CHARS[0], GLYPH_CHARS[15]), ("イ", "ン"))
        for glyph, strokes in enumerate(STROKES):
            self.assertGreater(reduce(add, coverage(glyph)), 6.0, f"glyph {glyph}")
            for stroke in strokes:
                for x, y in stroke:
                    self.assertTrue(2.0 <= x <= 30.0 and 2.0 <= y <= 30.0)
        with self.assertRaises(IndexError):
            is_inked(16, 0.0, 0.0)

    def test_glyphs_are_pairwise_distinct_under_blur(self) -> None:
        # zero-mean cosine distance of the coarse coverage must stay well apart
        def feature(glyph: int) -> list:
            values = coverage(glyph)
            mean = reduce(add, values) / len(values)
            centred = [v - mean for v in values]
            norm = math.sqrt(reduce(add, (v * v for v in centred)))
            return [v / norm for v in centred]

        features = [feature(glyph) for glyph in range(GLYPH_COUNT)]
        for a in range(GLYPH_COUNT):
            for b in range(a + 1, GLYPH_COUNT):
                dot = reduce(add, (x * y for x, y in zip(features[a], features[b])))
                self.assertGreater(1.0 - dot, 0.2, f"glyphs {a} and {b}: {1.0 - dot}")

    def test_a_row_of_points_is_classified_as_point_by_point(self) -> None:
        # the spans narrow and widen the stroke a hair; every point between is decided by
        # the reference's own test, so the flags never differ from it
        rng = Xorshift32(91)
        for trial in range(160):
            glyph = trial % GLYPH_COUNT
            y = (rng.next_u32() % 40_000) / 1_000.0 - 4.0
            step = 0.01 + (rng.next_u32() % 1_000) / 1_000.0
            start = (rng.next_u32() % 4_000) / 1_000.0 - 6.0
            xs = [start + step * i for i in range(int(42.0 / step))]
            expected = bytearray(is_inked(glyph, x, y) for x in xs)
            self.assertEqual(inked_flags(glyph, y, xs), expected, f"glyph {glyph} at y {y}")
        # rows through segment ends, along horizontal strokes and at a stroke's very edge,
        # where the row touches the stroke's outline
        xs = [i / 16.0 for i in range(-64, 576)]
        for glyph, strokes in enumerate(STROKES):
            for stroke in strokes:
                for _, y in stroke:
                    for row in (y, y - 3.25, y + 3.25, y + 3.249999, y - 3.2500001):
                        expected = bytearray(is_inked(glyph, x, row) for x in xs)
                        self.assertEqual(inked_flags(glyph, row, xs), expected, (glyph, row))

    def test_every_glyph_stroke_lies_inside_its_rounded_tile(self) -> None:
        # what lets a vector canvas stroke the glyphs without clipping them to the tile
        inset = (KANA_TILE - KANA_GLYPH_BOX) / 2.0
        scale = GLYPH_GRID / KANA_GLYPH_BOX
        points = [-1.0 + 0.25 * i for i in range(109)]
        for glyph in range(GLYPH_COUNT):
            for v in points:
                xs = [(u - inset) * scale for u in points]
                for u, inked in zip(points, inked_flags(glyph, (v - inset) * scale, xs)):
                    if inked:
                        self.assertTrue(kana_inside(u, v), f"glyph {glyph} at ({u}, {v})")
        # the vector strokes: the design grid scaled into the glyph box, inset by one unit
        self.assertEqual(kana_glyph_strokes(0)[0][0], (inset + 22.0 / scale, inset + 4.0 / scale))
        shapes = draw_list(FrameCells((False,) * 296, (False,) * 3376))
        self.assertEqual(shapes.kana_stroke_width, STROKE_WIDTH * KANA_GLYPH_BOX / GLYPH_GRID)
        with self.assertRaises(IndexError):
            kana_glyph_strokes(16)


class CardLayoutTest(unittest.TestCase):
    def test_the_card_holds_306_tiles_per_band_and_eight_pilots_each(self) -> None:
        self.assertEqual((KANA_BAND_HEIGHT, CARD_HEIGHT, SQUARE_TOP), (322.0, 1668.0, 322.0))
        tiles = kana_tiles()
        self.assertEqual(len(tiles), KANA_TILE_COUNT)
        for band in range(KANA_BANDS):
            in_band = [t for t in tiles if t.band == band]
            self.assertEqual(len(in_band), 306, f"band {band}")
            self.assertEqual(sum(t.pilot is not None for t in in_band), KANA_PILOTS)
            self.assertEqual(len(kana_data_tiles(band)), 306 - KANA_PILOTS)
            for pilot, tile in enumerate(kana_pilot_tiles(band)):
                self.assertEqual(tiles[tile].pilot, pilot)
        # the bands mirror each other about the square's middle
        for tile in (t for t in tiles if t.band == 0):
            mirror = next(
                t
                for t in tiles
                if t.band == 1 and t.column == tile.column and t.row == KANA_ROWS - 1 - tile.row
            )
            self.assertLess(abs(mirror.y + KANA_TILE - CANVAS + tile.y), 1e-9)
            self.assertEqual(mirror.pilot, tile.pilot)
        # every tile centre maps back to its tile, and the square holds none
        for index, tile in enumerate(tiles):
            found = kana_tile_at(*tile.centre())
            self.assertIsNotNone(found)
            self.assertEqual(found[0], index)
            self.assertEqual(found[1:], (12.5, 12.5))
        self.assertIsNone(kana_tile_at(512.0, 512.0))
        # gutters, the margins and points beyond the lattice fall in no tile
        first = tiles[0]
        self.assertIsNone(kana_tile_at(first.x - 1.0, first.y + 5.0))
        self.assertIsNone(kana_tile_at(first.x + 5.0, -SQUARE_TOP + 1.0))
        self.assertIsNone(kana_tile_at(2.0, -100.0))
        self.assertIsNone(kana_tile_at(1022.0, -100.0))
        self.assertIsNone(kana_tile_at(512.0, CARD_HEIGHT))
        self.assertIsNone(kana_tile_at(math.nan, -100.0))
        self.assertIsNone(kana_tile_at(math.inf, -100.0))
        # no tile near a finder: the corners of the bands next to the square are empty
        self.assertIsNone(kana_tile_at(72.0, -20.0))
        with self.assertRaises(IndexError):
            kana_data_tiles(2)

    def test_tiles_are_rounded_squares_and_glyphs_are_cut_to_them(self) -> None:
        self.assertTrue(kana_inside(0.0, 12.0) and kana_inside(25.0, 3.0) and kana_inside(3.0, 0.0))
        self.assertFalse(kana_inside(0.0, 0.0) or kana_inside(25.0, 25.0) or kana_inside(-0.1, 9.0))
        self.assertTrue(
            kana_inside(3.0 - 3.0 * math.sqrt(0.5) + 1e-9, 3.0 - 3.0 * math.sqrt(0.5) + 1e-9)
        )
        # ロ is a box: its left stroke runs 5.3 units inside the tile's edge
        scale = KANA_GLYPH_BOX / GLYPH_GRID
        stroke = 1.0 + 6.0 * scale
        self.assertTrue(kana_inked(1, stroke, 12.5))
        self.assertFalse(kana_inked(1, 12.5, 12.5))
        self.assertFalse(kana_inked(1, stroke, 30.0))


def kana_words(header: LaneHeader) -> list:
    """The transmitted kana codewords (``P0``, ``K0``, ``P1``, ``K1``) of the reference tests'
    atoms under ``header``."""
    words = []
    for lane in KANA_LANES:
        if lane.kind is KanaKind.GLYPH:
            atoms = bytes(((i * 7) & 0xFF) ^ lane.band for i in range(112))
        else:
            atoms = bytes(i ^ lane.band for i in range(16))
        words.append(encode_kana_lane(lane, kana_data(header, lane, atoms)))
    return words


class KanaLaneTest(unittest.TestCase):
    def test_polarity_refit_excludes_missing_and_fixed_tiles_and_checks_header(self) -> None:
        header = LaneHeader(3, 65535)
        signs = kana_words(header)[0]
        evidence = [
            ([], [], 180.0 if b & (1 << i) else 90.0) for b in signs for i in reversed(range(8))
        ]
        evidence[: 8 * 13] = [None] * (8 * 13)
        evidence.extend([([], [], 1e6)] * 2)
        recovered = _recover_polarity(KanaLane.P0, LaneHeader(3, 0), evidence)
        self.assertEqual(recovered.header, header)
        self.assertEqual(recovered.result.erasures, 13)
        self.assertEqual(recovered.result.data, decode_kana_lane_counted(KanaLane.P0, signs)[0])
        self.assertIsNone(_recover_polarity(KanaLane.P0, LaneHeader(4, 0), evidence))
        self.assertIsNone(_recover_polarity(KanaLane.P0, header, [None] * KANA_DATA_TILES))

    def test_verified_polarity_recovers_glyphs_only_under_its_own_frame(self) -> None:
        self.assertEqual(_soft_glyph([0.5] * 16), (0, 1 / 16))
        header = LaneHeader(3, 65535)
        signs, glyphs = kana_words(header)[:2]
        damaged = bytearray(signs)
        for i in range(13):
            damaged[i] ^= 0x56
        verified = _decode_kana_word(KanaLane.P0, LaneHeader(3, 0), bytes(damaged), [1.0] * 37)
        self.assertEqual((verified.header, verified.result.erasures), (header, 13))
        evidence = []
        for i in range(KANA_DATA_TILES):
            light = i >= 296 or (signs[i // 8] >> (7 - i % 8)) & 1
            glyph = glyphs[i // 2] >> (4 if i % 2 == 0 else 0) & 15
            scores = [0.0] * 16
            scores[glyph] = 0.98
            other = [0.0] * 16
            other[glyph ^ 1] = 0.99
            evidence.append((other, scores, 200.0) if light else (scores, other, 100.0))
        evidence[:52] = [None] * 52
        result = _recover_glyphs(KanaLane.K0, verified, evidence)
        self.assertEqual(result.result.data, decode_kana_lane_counted(KanaLane.K0, glyphs)[0])
        self.assertEqual(result.header, header)
        wrong = replace(verified, header=LaneHeader(3, 0))
        self.assertIsNone(_recover_glyphs(KanaLane.K0, wrong, evidence))
        self.assertIsNone(_recover_glyphs(KanaLane.K0, verified, [None] * KANA_DATA_TILES))

    def test_lane_sizes_and_ids_are_consistent(self) -> None:
        self.assertEqual((KANA_GLYPH_WORD, KANA_POLARITY_WORD), (149, 37))
        self.assertEqual(len(kana_tiles()), KANA_TILE_COUNT)
        self.assertEqual(len(kana_data_tiles(0)), KANA_DATA_TILES)
        ids = set()
        for frame in (0, 1, 65_535):
            for lane in KANA_LANES:
                for k in range(lane.atoms):
                    atom_id = kana_first_id(frame, lane) + k
                    self.assertNotIn(atom_id, ids)
                    ids.add(atom_id)
        # above every turn atom id and below the u32 limit
        self.assertGreaterEqual(kana_first_id(0, KanaLane.K0), turn_first_id(65_535, 3) + 4)
        self.assertLess(kana_first_id(65_535, KanaLane.P1), 0xFFFFFFFF - 16)
        self.assertEqual(KANA_ID_BASE, (1 << 31) + (1 << 20))
        self.assertEqual([lane.value for lane in KANA_LANES], ["P0", "K0", "P1", "K1"])
        self.assertEqual(list(KanaLane), list(KANA_LANES))
        self.assertEqual([lane.code for lane in KANA_LANES], [0x10, 0x11, 0x12, 0x13])
        self.assertEqual([lane.band for lane in KANA_LANES], [0, 0, 1, 1])
        self.assertEqual(
            [(lane.atoms, lane.data_len) for lane in KANA_LANES[:2]], [(1, 20), (7, 116)]
        )
        self.assertIs(KanaLane.of(1, KanaKind.GLYPH), KanaLane.K1)
        self.assertIs(KanaLane.of(0, KanaKind.POLARITY), KanaLane.P0)
        with self.assertRaises(ValueError):
            KanaLane.of(2, KanaKind.GLYPH)
        with self.assertRaises(ValueError):
            kana_first_id(65_536, KanaLane.P0)

    def test_binary_recovery_requires_all_parity_roots_and_the_exact_frame(self) -> None:
        header = LaneHeader(42, 900)
        lane = KanaLane.K1
        data = kana_data(header, lane, bytes([0xA3]) * 112)
        word = bytearray(encode_kana_lane(lane, data))

        def hard_scores() -> List[List[int]]:
            rows = [[-6144] * 16 for _ in range(KANA_DATA_TILES)]
            for i, row in enumerate(rows):
                row[(word[i // 2] >> (0 if i & 1 else 4)) & 15] = 0
            return rows

        scores = hard_scores()
        for i in range(0, 50, 2):
            scores[i] = [0] * 16
        read = _recover_binary_glyphs(lane, header, scores)
        self.assertEqual(read.result.data, data)
        self.assertEqual(read.result.erasures, 0)
        self.assertEqual(read.result.corrected, sum(v >= 16 for v in word[:25]))
        self.assertIsNone(_recover_binary_glyphs(lane, LaneHeader(42, 901), scores, self.fail))
        self.assertIsNone(_recover_binary_glyphs(lane, LaneHeader(43, 900), scores))
        self.assertIsNone(_recover_binary_glyphs(KanaLane.K0, header, scores))
        # The right first glyph is outside the gap limit. With one retry supplied,
        # the search starts over once and counts changes from the new hard word.
        wrong = hard_scores()
        first = word[0] >> 4
        wrong[0][first] = -6144
        wrong[0][first ^ 1] = 0
        retry = _recover_binary_glyphs(lane, header, wrong, hard_scores)
        self.assertEqual(retry.result.data, data)
        self.assertEqual((retry.result.corrected, retry.result.erasures), (0, 0))
        retries = 0

        def exhausted() -> List[List[int]]:
            nonlocal retries
            retries += 1
            return wrong

        self.assertIsNone(_recover_binary_glyphs(lane, header, wrong, exhausted))
        self.assertEqual(retries, 1)

        # A 65535 penalty ends the search. At 65536, keep the first match in
        # reserve while later rankings can offer a less costly match.
        def costly(count: int, discount: int = 0) -> List[List[int]]:
            values = hard_scores()
            for i in range(count):
                glyph = word[i] >> 4
                values[2 * i][glyph] = -4096
                values[2 * i][glyph ^ 1] = 0
            values[0][first] += discount
            return values

        reserved = costly(16)
        fallback = _recover_binary_glyphs(lane, header, costly(16, 1), self.fail)
        self.assertEqual((fallback.result.data, fallback.result.corrected), (data, 16))
        self.assertEqual(
            _recover_binary_glyphs(lane, header, reserved, lambda: costly(17), lambda: wrong),
            fallback,
        )
        self.assertEqual(
            _recover_binary_glyphs(lane, header, reserved, lambda: wrong, hard_scores), retry,
        )

        # The 32-root codeword makes these competing nibble changes dependent.
        # Neither that ambiguity nor a failure at root 33 may retry the search.
        dependent = hard_scores()
        for i, delta in enumerate(ReedSolomon(32).encode(bytes([1]))):
            p = len(data) + i
            word[p] ^= delta
            if delta >> 4:
                dependent[2 * p][word[p] >> 4] = -1
            if delta & 15:
                dependent[2 * p + 1][word[p] & 15] = -1
        self.assertIsNone(_recover_binary_glyphs(lane, header, dependent, self.fail))
        self.assertIsNone(_recover_binary_glyphs(lane, header, hard_scores(), self.fail))
        self.assertEqual(
            _recover_binary_glyphs(lane, header, reserved, lambda: dependent, self.fail), fallback,
        )
        # Once the preferred word fails verification, the reserved word cannot be tried.
        self.assertIsNone(_recover_binary_glyphs(lane, header, reserved, hard_scores, self.fail))

    def test_each_ranking_stops_after_742_moves(self) -> None:
        header = LaneHeader(4, 0)
        lane = KanaLane.K0
        data = kana_data(header, lane, bytes(112))
        word = encode_kana_lane(lane, data)

        # One wrong bit, with eligible moves ordered by tile then bit.
        def ranked(error: int, allow_moves: bool = True) -> List[List[int]]:
            rows = [[-6144] * 16 for _ in range(KANA_DATA_TILES)]
            for i, row in enumerate(rows):
                best = (word[i // 2] >> (0 if i & 1 else 4)) & 15
                if i == error // 4:
                    best ^= 1 << (error % 4)
                row[best] = 0
                if allow_moves:
                    for bit in range(4):
                        row[best ^ (1 << bit)] = -(4 * i + bit + 1)
            return rows

        def miss() -> List[List[int]]:
            return ranked(0, False)

        earlier = _recover_binary_glyphs(lane, header, ranked(741), self.fail)
        self.assertEqual((earlier.result.data, earlier.result.corrected), (data, 1))
        self.assertEqual(
            _recover_binary_glyphs(lane, header, miss(), miss, miss, lambda: ranked(741)), earlier,
        )
        self.assertIsNone(_recover_binary_glyphs(lane, header, ranked(742)))
        self.assertIsNone(_recover_binary_glyphs(lane, header, miss(), miss, miss, lambda: ranked(742)))

        # Fill the list ahead of the true glyph at gap 500. Two XOR pairs give
        # equal and opposite support (+319 and -319). The lower glyph wins the tie,
        # so only the spatial pass can move the true glyph to gap 421.
        target = 186
        scores = ranked(target * 4, False)
        for bit in range(741):
            tile = bit // 4
            best = (word[tile // 2] >> (0 if tile & 1 else 4)) & 15
            scores[tile][best ^ (1 << (bit % 4))] = -422
        row = scores[target]
        best = row.index(0)
        lower, higher = sorted((best ^ 2, best ^ 4))
        row[best ^ 1] = -500
        row[lower] = -400
        row[lower ^ 1] = -501
        row[higher] = -1
        original = [row.copy() for row in scores]
        self.assertIsNone(
            _recover_binary_glyphs(lane, header, scores, lambda: scores, miss, lambda: scores),
        )
        self.assertEqual(
            _recover_binary_glyphs(lane, header, miss(), miss, lambda: scores, self.fail), earlier,
        )
        self.assertEqual(scores, original)

    def test_confidence_weights_use_only_the_intended_ranking(self) -> None:
        header = LaneHeader(4, 0)
        lane = KanaLane.K0
        data = kana_data(header, lane, bytes(112))
        word = encode_kana_lane(lane, data)
        glyphs = [g for v in word for g in (v >> 4, v & 15)]
        target = len(glyphs) - 1
        glyphs[target] ^= 1
        missing = [[-6144] * 16 for _ in glyphs]
        for row, best in zip(missing, glyphs, strict=True):
            row[best] = 0
        def read(
            light: bool, mask: int, gap: int, *, peak: int = 0, positive: int = 0,
            spread: int | None = None, cutoff: int = 1000,
        ):
            # Fill the move list at the cutoff ahead of one wrong final tile.
            scores = [row.copy() for row in missing]
            for row, best in zip(scores, glyphs, strict=True):
                for bit in range(4):
                    row[best ^ (1 << bit)] = -cutoff
            row = scores[target] = [-6144] * 16
            best = glyphs[target]
            row[best], row[best ^ 1] = peak, peak - gap
            for delta in range(2, positive):
                row[best ^ delta] = 1
            if spread is not None:
                row[best ^ 2] = peak - gap - spread

            def context(i: int):
                return (light, mask) if i == target else None

            if peak:
                return _recover_binary_glyphs(
                    lane, header, missing, lambda: missing, lambda: missing, lambda: scores, context,
                )
            return _recover_binary_glyphs(lane, header, scores, context=context)

        optical = read(True, 15, 1023)
        self.assertEqual((optical.result.data, optical.result.corrected), (data, 1))
        self.assertIsNone(read(True, 15, 1024))
        self.assertIsNone(read(False, 0, 999))
        for light, mask in ((True, 15), (False, 0)):
            self.assertEqual(read(light, mask, 1200, peak=4095, positive=12), optical)
            self.assertIsNone(read(light, mask ^ 1, 1200, peak=4095, positive=12))
            self.assertIsNone(read(light, mask, 1200, peak=4096, positive=12))
            self.assertIsNone(read(light, mask, 1200, peak=4095, positive=11))

        # Two light horizontal neighbours can promote nearly tied alternatives.
        # A gap of 1332 scales to 999, while 1333 ties the earlier moves at 1000.
        self.assertEqual(read(False, 3, 1024, peak=6143, spread=31), optical)
        self.assertIsNone(read(False, 3, 1024, peak=6143, spread=32))
        self.assertIsNone(read(False, 3, 1023, peak=6143, spread=31))
        self.assertIsNone(read(False, 3, 1024, peak=6144, spread=31))
        for mask in (1, 2):
            self.assertIsNone(read(False, mask, 1024, peak=6143, spread=31))
        self.assertEqual(read(True, 7, 1332, peak=5000, spread=0), optical)
        self.assertIsNone(read(True, 7, 1333, peak=5000, spread=0))
        self.assertEqual(read(False, 3, 1535, peak=5000, spread=0, cutoff=1200), optical)
        self.assertIsNone(read(False, 3, 1536, peak=5000, spread=0, cutoff=1200))
        # Both rules apply here. Only the stronger flat-tile adjustment fits.
        self.assertEqual(read(True, 15, 1400, peak=4095, positive=12, spread=31), optical)

    def test_binary_ties_follow_rank_order_until_one_word_is_plausible(self) -> None:
        header = LaneHeader(4, 0)
        lane = KanaLane.K0
        data = kana_data(header, lane, bytes(112))
        word = encode_kana_lane(lane, data)
        # Permute the bit positions so each single-bit change has a distinct rank.
        def recover(
            ranks: list[int], stride: int, scale: int, unranked_gap: int = 743, *, repeat: bool = False,
        ):
            bits = [rank * stride % (8 * len(word)) for rank in range(230 + 512)]
            glyphs = [g for v in word for g in (v >> 4, v & 15)]
            for rank in ranks:
                b = bits[rank]
                glyphs[b >> 2] ^= 1 << (b & 3)
            scores = [[8192 - unranked_gap * scale] * 16 for _ in glyphs]
            for row, glyph in zip(scores, glyphs, strict=True):
                row[glyph] = 8192
            for rank, b in enumerate(bits):
                i = b >> 2
                scores[i][glyphs[i] ^ (1 << (b & 3))] = 8192 - (rank + 1) * scale
            return _recover_binary_glyphs(lane, header, scores, (lambda: scores) if repeat else None)

        # These pairs have the same residual. After the preferred word fails its
        # independent checks, trying the other pair would incorrectly yield a pass.
        read = recover([261, 402, 403, 735], 429, 1, 8192)
        self.assertEqual(read.result.data, data)
        self.assertEqual((read.result.corrected, read.result.erasures), (4, 0))
        self.assertIsNone(recover([288, 383, 403, 735], 429, 1, 8192))

        # Tied triples, tied pairs within a quadruple and a triple before a quadruple.
        # Scaling all score gaps disqualifies the first solution
        # when the second one is the true word, without changing the move order.
        for stride, first, second in (
            (37, [3, 9, 418], [1, 10, 290]),
            (3, [27, 100, 102, 511], [30, 34, 102, 511]),
            (37, [0, 319, 511], [1, 72, 78, 376]),
        ):
            a = [230 + i for i in first]
            b = [230 + i for i in second]
            preferred = recover(a, stride, 1)
            self.assertEqual((preferred.result.data, preferred.result.corrected), (data, len(a)))
            self.assertIsNone(recover(b, stride, 1))
            later = recover(b, stride, 8)
            self.assertEqual((later.result.data, later.result.corrected), (data, len(b)))

        # The true word is the 32nd exact match in the first case and the 33rd in the second.
        last = recover([230 + i for i in (40, 116, 251, 435)], 3, 8)
        self.assertEqual((last.result.data, last.result.corrected), (data, 4))
        outside = [230 + i for i in (64, 114, 263, 490)]
        self.assertIsNone(recover(outside, 3, 8))
        # With the same scores the second ranking reaches that word at match 32.
        # Its own 33rd match remains outside the per-ranking budget.
        self.assertEqual(recover(outside, 3, 8, repeat=True), last)
        beyond = [230 + i for i in (126, 127, 268, 333)]
        self.assertIsNone(recover(beyond, 3, 8, repeat=True))

    def test_each_ranking_joins_only_the_intended_quadruple_pairs(self) -> None:
        header = LaneHeader(4, 0)
        lane = KanaLane.K0
        data = kana_data(header, lane, bytes(112))
        word = encode_kana_lane(lane, data)
        bits = [rank * 37 % (8 * len(word)) for rank in range(742)]

        # Hold the last two extras at their limits. All gaps stay at least 320
        # apart from the best and excluded glyphs so spatial scoring keeps the order.
        def read(ranking: int, i: int, j: int):
            glyphs = [g for v in word for g in (v >> 4, v & 15)]
            for extra in (i, j, 383, 511):
                b = bits[230 + extra]
                glyphs[b >> 2] ^= 1 << (b & 3)
            missing = [[-6144] * 16 for _ in glyphs]
            for row, g in zip(missing, glyphs, strict=True):
                row[g] = 0
            scores = [row.copy() for row in missing]
            for rank, b in enumerate(bits):
                tile = b >> 2
                scores[tile][glyphs[tile] ^ (1 << (b & 3))] = -320 - 7 * rank
            passes = [lambda: missing] * ranking + [lambda: scores]
            return _recover_binary_glyphs(lane, header, passes[0](), *passes[1:])

        expected = read(0, 95, 191)
        self.assertEqual((expected.result.data, expected.result.corrected, expected.result.erasures), (data, 4, 0))
        self.assertIsNone(read(0, 96, 191))
        self.assertEqual(read(1, 127, 159), expected)
        self.assertIsNone(read(1, 128, 159))
        self.assertEqual(read(1, 47, 191), expected)
        self.assertIsNone(read(1, 48, 160))
        self.assertIsNone(read(1, 47, 192))
        self.assertEqual(read(2, 103, 159), expected)
        self.assertIsNone(read(2, 104, 159))
        self.assertEqual(read(2, 15, 191), expected)
        self.assertIsNone(read(2, 16, 160))
        self.assertIsNone(read(2, 15, 192))
        self.assertIsNone(read(2, 191, 193))
        self.assertEqual(read(2, 192, 193), expected)
        self.assertEqual(read(2, 254, 255), expected)
        self.assertIsNone(read(2, 192, 256))
        self.assertEqual(read(3, 127, 151), expected)
        self.assertIsNone(read(3, 128, 151))
        self.assertEqual(read(3, 79, 175), expected)
        self.assertIsNone(read(3, 80, 152))
        self.assertEqual(read(3, 39, 191), expected)
        self.assertIsNone(read(3, 40, 176))
        self.assertIsNone(read(3, 39, 192))

    def test_whitening_is_balanced_and_distinct_per_lane(self) -> None:
        whitening = [lane.whitening() for lane in KANA_LANES]
        for lane, sequence in zip(KANA_LANES, whitening):
            self.assertEqual(len(sequence), lane.word_len)
            ones = sum(bin(byte).count("1") for byte in sequence)
            bits = len(sequence) * 8
            self.assertTrue(bits * 35 // 100 < ones < bits * 65 // 100, lane)
        self.assertNotEqual(whitening[1][:37], whitening[0])
        self.assertNotEqual(whitening[1], whitening[3])

    def test_symbols_roundtrip_through_codewords(self) -> None:
        header = LaneHeader(0x5A, 77)
        words = kana_words(header)
        symbols = pilot_symbols()
        for band in range(KANA_BANDS):
            set_kana_symbols(symbols, band, words[2 * band], words[2 * band + 1])
        cells = FrameCells((False,) * 296, (False,) * 3376).with_kana(words)
        self.assertEqual(list(cells.kana), symbols)
        for band in range(KANA_BANDS):
            polarity, glyph = (
                KanaLane.of(band, KanaKind.POLARITY),
                KanaLane.of(band, KanaKind.GLYPH),
            )
            self.assertEqual(polarity_word(symbols, band), words[2 * band])
            self.assertEqual(glyph_word(symbols, band), words[2 * band + 1])
            data, corrected = decode_kana_lane_counted(glyph, words[2 * band + 1])
            self.assertEqual(corrected, 0)
            packet = kana_packet(header, glyph, data)
            self.assertIsNotNone(packet, "check matches")
            self.assertEqual(packet.first_id, kana_first_id(77, glyph))
            self.assertEqual(
                b"".join(packet.atoms), bytes(((i * 7) & 0xFF) ^ band for i in range(112))
            )
            self.assertEqual(
                int.from_bytes(data[112:], "big"), kana_check(header, glyph, data[:112])
            )
            # the check refuses another frame, band or kind
            self.assertIsNone(kana_packet(LaneHeader(0x5A, 78), glyph, data))
            self.assertIsNone(kana_packet(LaneHeader(0x5B, 77), glyph, data))
            self.assertIsNone(kana_packet(header, KanaLane.of(1 - band, KanaKind.GLYPH), data))
            self.assertIsNone(kana_packet(header, polarity, data[:20]))
            data, _ = decode_kana_lane_counted(polarity, words[2 * band])
            self.assertEqual(
                kana_packet(header, polarity, data).atoms, (bytes(i ^ band for i in range(16)),)
            )
            # data tiles 296 and 297, beyond the polarity codeword, are light
            data_tiles = kana_data_tiles(band)
            self.assertTrue(symbols[data_tiles[296]].light and symbols[data_tiles[297]].light)
        # pilots keep their symbols
        for index, tile in enumerate(kana_tiles()):
            if tile.pilot is not None:
                self.assertEqual(symbols[index], KanaSymbol(*KANA_PILOT_SYMBOLS[tile.pilot]))
        # fifteen wrong bytes of a glyph lane are corrected (its 33 parity bytes correct
        # sixteen); a word whitened for the other band does not decode
        damaged = bytearray(words[1])
        for position in range(0, 149, 10):
            damaged[position] ^= 0x3C
        self.assertEqual(decode_kana_lane_counted(KanaLane.K0, bytes(damaged))[1], 15)
        with self.assertRaises(RsError):
            decode_kana_lane_counted(KanaLane.K1, words[1])
        with self.assertRaises(RsError):
            decode_kana_lane_counted(KanaLane.K0, words[1][:148])
        with self.assertRaises(ValueError):
            kana_data(header, KanaLane.P0, bytes(15))
        with self.assertRaises(ValueError):
            encode_kana_lane(KanaLane.K0, bytes(115))
        with self.assertRaises(ValueError):
            set_kana_symbols(symbols, 0, words[0][:36], words[1])
        with self.assertRaises(ValueError):
            cells.with_kana(words[:3])
        with self.assertRaises(ValueError):
            FrameCells((False,) * 296, (False,) * 3376, kana=((16, True),) * KANA_TILE_COUNT)
        with self.assertRaises(ValueError):
            FrameCells((False,) * 296, (False,) * 3376, kana=((0, True),) * 611)

    def test_templates_are_unit_and_tell_glyphs_apart(self) -> None:
        points = KANA_GRID * KANA_GRID
        for blur in range(len(KANA_BLURS)):
            for glyph in range(GLYPH_COUNT):
                for light in (True, False):
                    norm = reduce(
                        add,
                        (template_probe(blur, glyph, light, p % KANA_GRID, p // KANA_GRID) ** 2
                         for p in range(points)),
                    )  # fmt: skip
                    self.assertLess(abs(norm - 1.0), 1e-9)
        for glyph in range(GLYPH_COUNT):
            for light in (True, False):
                values = [
                    coarse_template_probe(glyph, light, p % KANA_COARSE_GRID, p // KANA_COARSE_GRID)
                    for p in range(KANA_COARSE_GRID * KANA_COARSE_GRID)
                ]
                self.assertLess(abs(reduce(add, (v * v for v in values)) - 1.0), 1e-9)
                self.assertLess(abs(reduce(add, values)), 1e-9)
        # at the sharpest blur no two light templates correlate above 0.8
        light = [
            [template_probe(0, glyph, True, p % KANA_GRID, p // KANA_GRID) for p in range(points)]
            for glyph in range(GLYPH_COUNT)
        ]
        for a in range(GLYPH_COUNT):
            for b in range(a + 1, GLYPH_COUNT):
                dot = reduce(add, (x * y for x, y in zip(light[a], light[b])))
                self.assertLess(dot, 0.8, f"glyphs {a} and {b}: {dot}")
        with self.assertRaises(IndexError):
            template_probe(len(KANA_BLURS), 0, True, 0, 0)
        with self.assertRaises(IndexError):
            template_probe(0, 0, True, KANA_GRID, 0)
        with self.assertRaises(IndexError):
            coarse_template_probe(16, True, 0, 0)


def card(cells: FrameCells, size: int = 512) -> Luma:
    """A card of ``cells`` ``size`` pixels wide, 2 x 2 supersampled."""
    return render_frame(cells, RenderOptions(size=size, supersample=2)).to_luma()


class BandReaderTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.encoder = StreamEncoder(payload(3_000, 3), 2)
        cls.cells = cls.encoder.cells(5)
        cls.image = card(cls.cells)
        cls.frame = decode_frame(cls.image)
        cls.header = LaneHeader(cls.encoder.meta.tag, 5)

    def test_a_clean_card_shows_every_tile_and_reads_every_kana_lane(self) -> None:
        self.assertEqual(self.frame.lanes, "D0123")
        truth = self.encoder.lane_data(5)
        results = read_kana(self.image, self.frame, self.header)
        self.assertEqual(len(results), len(KANA_LANES))
        for lane, result, data in zip(KANA_LANES, results, truth.kana):
            self.assertIsNotNone(result, lane)
            self.assertEqual(result.result.data, data, lane)
            self.assertEqual((result.result.corrected, result.result.erasures), (0, 0))
            self.assertEqual(result.header, self.header)
            packet = kana_packet(result.header, lane, result.result.data)
            self.assertEqual(packet.first_id, kana_first_id(5, lane))
        # the diagnostics see every pilot, and every data tile as drawn
        for band in range(KANA_BANDS):
            reading = observe_band(self.image, self.frame, band)
            self.assertEqual(reading.pilots, KANA_PILOTS)
            self.assertIn(reading.blur, KANA_BLURS)
            self.assertEqual(len(reading.tiles), KANA_DATA_TILES)
            for tile, read in zip(kana_data_tiles(band), reading.tiles):
                self.assertEqual(read.tile, tile)
                self.assertEqual((read.glyph, read.light), tuple(self.cells.kana[tile]), tile)
                self.assertGreater(read.glyph_lead, 0.0)
                self.assertGreater(read.light_margin, 0.0)

    def test_blurred_320px_card_at_60_percent_fill_in_480p_verifies_both_bands(self) -> None:
        encoder = StreamEncoder(decode_test_payload()[:900], 2)
        image = Luma(640, 480, (FIXTURES / "narrow_320_480p.y").read_bytes())
        frame = decode_frame(image)
        header = frame.atom_packets()[0].header
        self.assertEqual(header, LaneHeader(encoder.meta.tag, 41881))
        lanes = read_kana(image, frame, replace(header, frame=header.frame + 1))
        for result, data in zip(lanes, encoder.lane_data(header.frame).kana, strict=True):
            self.assertIsNotNone(result)
            self.assertEqual(result.header, header)
            self.assertEqual(result.result.data, data)
        self.assertEqual(read_kana(image, frame, replace(header, tag=header.tag ^ 1)), (None,) * 4)

    def test_320px_senders_recover_both_blurred_bands(self) -> None:
        encoder = StreamEncoder(decode_test_payload()[:900], 2)
        for name, index, corrected, erasures in (
            ("narrow_320_android.y", 15447, (0, 20, 2, 41), (0, 0, 0, 0)),
            ("narrow_320_spatial.y", 44150, (0, 34, 0, 16), (0, 0, 0, 7)),
        ):
            image = Luma(640, 480, (FIXTURES / name).read_bytes())
            frame = decode_frame(image)
            header = frame.atom_packets()[0].header
            self.assertEqual(header, LaneHeader(encoder.meta.tag, index))
            lanes = read_kana(image, frame, replace(header, frame=header.frame - 1))
            expected = encoder.lane_data(header.frame).kana
            for lane, data, count, erased in zip(lanes, expected, corrected, erasures, strict=True):
                self.assertIsNotNone(lane)
                self.assertEqual(lane.header, header)
                self.assertEqual(lane.result.data, data)
                self.assertEqual((lane.result.corrected, lane.result.erasures), (count, erased))
            self.assertEqual(read_kana(image, frame, replace(header, tag=header.tag ^ 1)), (None,) * 4)

    def test_legacy_480p_checks_refined_optical_and_binary_reads_under_the_band_frame(self) -> None:
        encoder = StreamEncoder(payload(15411, 20261215), 2)
        plane = (FIXTURES / "narrow_320_legacy.y").read_bytes()

        def quantize(step: int, percent: int = 100) -> bytes:
            return bytes(v // step * step * percent // 100 for v in plane)

        # Rounding at both steps exercises the upper margin limit on the first band.
        rounded = bytes(((v + 12) // 25 * 25 * 82 + 50) // 100 for v in plane)
        # At 90% brightness K0 needs optical correction. At 80% both words need binary
        # recovery, using two extra moves and none. Quantization at step 16 needs
        # moves beyond the first 160 extras. Step 18 needs a pair in the lower band.
        for samples, corrections in (
            (plane, [(0, 0), (19, 7), (0, 0), (18, 7)]),
            (bytes(9 * v // 10 for v in plane), [(0, 0), (24, 15), (0, 0), (19, 7)]),
            (bytes(4 * v // 5 for v in plane), [(0, 0), (23, 0), (0, 0), (19, 0)]),
            (quantize(14), [(0, 0), (19, 0), (0, 0), (23, 0)]),
            (quantize(16), [(0, 0), (20, 0), (0, 0), (25, 0)]),
            (quantize(18), [(0, 0), (19, 0), (0, 0), (27, 0)]),
            (quantize(18, 95), [(0, 0), (22, 0), (0, 0), (30, 0)]),
            # Step 9 needs recalibration in the lower band. Step 10 needs four extras in both.
            (quantize(9, 81), [(0, 0), (23, 0), (0, 0), (30, 0)]),
            (quantize(10, 79), [(0, 0), (26, 0), (0, 0), (27, 0)]),
            # Residual score bias varies across these two blurred bands.
            (quantize(19), [(0, 0), (43, 0), (0, 0), (34, 0)]),
            (quantize(15, 79), [(0, 0), (38, 0), (0, 0), (39, 0)]),
            (quantize(19, 95), [(0, 0), (41, 0), (0, 0), (32, 0)]),
            (quantize(18, 90), [(0, 0), (23, 0), (0, 0), (26, 0)]),
            # The lower band needs the 14th, 5th and 2nd exact matches on the spatial ranking.
            (quantize(19, 98), [(0, 0), (44, 0), (0, 0), (32, 0)]),
            (quantize(19, 91), [(0, 0), (44, 0), (0, 0), (30, 0)]),
            (quantize(17, 78), [(0, 0), (30, 0), (0, 0), (33, 0)]),
            # The first and final rankings respectively recover these lower bands.
            (quantize(15, 77), [(0, 0), (28, 0), (0, 0), (39, 0)]),
            (quantize(19, 86), [(0, 0), None, (0, 0), (38, 0)]),
            (rounded, [(0, 0), (35, 0), (0, 0), None]),
        ):
            image = Luma(640, 480, samples)
            frame = decode_frame(image)
            header = frame.atom_packets()[0].header
            self.assertEqual(header, LaneHeader(encoder.meta.tag, 36937))
            lanes = read_kana(image, frame, replace(header, frame=header.frame - 1))
            expected = encoder.lane_data(header.frame).kana
            for lane, data, counts in zip(lanes, expected, corrections, strict=True):
                if counts is None:
                    self.assertIsNone(lane)
                    continue
                self.assertIsNotNone(lane)
                self.assertEqual(lane.header, header)
                self.assertEqual(lane.result.data, data)
                self.assertEqual((lane.result.corrected, lane.result.erasures), counts)
            wrong = replace(header, tag=header.tag ^ 1)
            self.assertEqual(read_kana(image, frame, wrong), (None,) * 4)

    def test_inner_glyphs_recover_small_480p_only_under_verified_frame(self) -> None:
        entry = next(c for c in captures_fixture()["captures"] if c["name"] == "small-480p")
        image = luma_of(entry)
        frame = decode_frame(image)
        header = frame.atom_packets()[0].header
        neighbour = replace(header, frame=header.frame + 1)
        results = read_kana(image, frame, neighbour)
        for band in range(2):
            polarity, glyph = results[2 * band : 2 * band + 2]
            lane = KANA_LANES[2 * band + 1]
            evidence = [None] * KANA_DATA_TILES
            reading, field = _observe_band(image, frame, band, evidence)
            self.assertTrue(_glyph_retries(reading)[0])
            self.assertIsNone(_recover_glyphs(lane, polarity, evidence))
            self.assertEqual(glyph.header, header)
            self.assertEqual(glyph.result.data.hex(), entry["kana_data"][2 * band + 1])
            wrong = replace(polarity, header=neighbour)
            inner = (image, frame.pose, field, reading.blur)
            self.assertIsNone(_recover_glyphs(lane, wrong, evidence, inner=inner))

    def test_inner_retry_counts_missing_bytes_and_ignores_absent_tile_leads(self) -> None:
        reading = observe_band(self.image, self.frame, 0)
        tile = replace(reading.tiles[0], glyph_lead=0.061)
        tiles = (None, None) * 33 + (tile,) * (KANA_DATA_TILES - 66)
        self.assertEqual(_glyph_retries(replace(reading, tiles=tiles)), (True, False))
        extra = tiles[:66] + (None,) + tiles[67:]
        self.assertEqual(_glyph_retries(replace(reading, tiles=extra)), (False, False))
        weak = (replace(tile, glyph_lead=0.059),) * KANA_DATA_TILES
        self.assertEqual(_glyph_retries(replace(reading, tiles=weak)), (False, False))
        blurred = replace(reading, blur=KANA_BLURS[-1], tiles=weak)
        self.assertEqual(_glyph_retries(blurred), (True, True))
        self.assertEqual(_glyph_retries(replace(blurred, tiles=extra)), (False, False))
        for lead, expected in (
            (0.042, (False, False)),
            (11 / 256, (False, True)),
            (0.046, (False, True)),
            (3 / 64, (True, True)),
            (1 / 16, (True, False)),
        ):
            uniform = (replace(tile, glyph_lead=lead),) * KANA_DATA_TILES
            self.assertEqual(_glyph_retries(replace(blurred, tiles=uniform)), expected)

    def test_neighbour_masks_include_pilots_and_fixed_light_tail(self) -> None:
        for band in range(2):
            masks = _neighbour_masks(band, bytes(KANA_POLARITY_WORD))
            self.assertEqual(masks[0], 1)  # light pilot to the left
            self.assertEqual(list(masks[-3:]), [2, 2, 3])
            lit = _neighbour_masks(band, bytes([255]) * KANA_POLARITY_WORD)
            self.assertEqual((lit[0], lit[-1]), (11, 7))  # no wrap at top or bottom

    def test_neighbour_correction_uses_the_same_480p_samples(self) -> None:
        entry = next(c for c in captures_fixture()["captures"] if c["name"] == "small-480p")
        image = luma_of(entry)
        data = bytearray(image.data)
        for _ in range(3):
            for step in (1, image.width):
                source = data.copy()
                for p in range(step, len(data) - step):
                    if step == 1 and p % image.width in (0, image.width - 1):
                        continue
                    data[p] = (source[p - step] + 2 * source[p] + source[p + step] + 2) >> 2
        image = Luma(image.width, image.height, data)
        frame = decode_frame(image)
        header = frame.atom_packets()[0].header
        evidence = [None] * KANA_DATA_TILES
        reading, field = _observe_band(image, frame, 0, evidence)
        self.assertEqual(_glyph_retries(reading), (True, True))
        polarity, glyph, _, _ = read_kana(image, frame, header, (False, True))
        self.assertEqual(glyph.header, header)
        self.assertEqual(glyph.result.data.hex(), entry["kana_data"][1])
        self.assertEqual((glyph.result.corrected, glyph.result.erasures), (14, 7))
        saved = [None] * KANA_DATA_TILES
        inner = (image, frame.pose, field, reading.blur)
        ordinary = _recover_glyphs(KanaLane.K0, polarity, evidence, inner=inner, saved=saved)
        self.assertIsNone(ordinary)
        previous = saved.copy()
        recovered = _recover_glyphs(
            KanaLane.K0, polarity, evidence, inner=inner, saved=saved, corrected=True
        )
        self.assertEqual(recovered, glyph)
        self.assertTrue(any(previous))
        for first, second in zip(previous, saved):
            if first is not None:
                self.assertIs(first, second)

    def test_inner_templates_are_centred_unit_vectors(self) -> None:
        for blur in KANA_BLURS:
            for light in (False, True):
                for template in _inner_templates(blur, light):
                    self.assertEqual(len(template), 64)
                    self.assertAlmostEqual(sum(template), 0.0, places=12)
                    self.assertAlmostEqual(sum(v * v for v in template), 1.0, places=12)

    def test_blurred_templates_recover_each_pooled_glyph(self) -> None:
        for light in (False, True):
            templates = _blurred_templates(light)
            # Rust broad_templates at glyph 12, row 2, column 1, after weighted normalization.
            expected = 0.1932135022770359 if light else -0.08506717349999725
            self.assertAlmostEqual(templates[12][13], expected, places=12)
            broad = _blurred_templates(light, True)
            bias = _neighbour_bias(light)
            self.assertEqual(bias[0], (0.0,) * 16)
            expected_weight = 0.22731284890939912 if light else -0.023755836280411488
            expected_bias = 1.5240045699804678 if light else -13.173213059812515
            self.assertAlmostEqual(broad[12][13], expected_weight, places=12)
            self.assertAlmostEqual(bias[5][12], expected_bias, places=12)
            for glyph, weights in enumerate(templates):
                self.assertEqual(len(weights), 36)
                self.assertAlmostEqual(sum(weights), 0.0, places=12)
                samples = [
                    sum(
                        template_probe(4, glyph, light, x + u, y + v)
                        for v in range(2)
                        for u in range(2)
                    ) / 4
                    for y in range(0, 12, 2)
                    for x in range(0, 12, 2)
                ]
                energy = sum(s * s for s in samples)
                best, confidence = _blurred_glyph(samples, energy, templates)
                self.assertEqual(best, glyph)
                self.assertGreater(confidence, 0.0)

    def test_blurred_glyph_score_gap_handles_ties_and_flat_tiles(self) -> None:
        templates = [[0.0] * 36 for _ in range(16)]
        samples = [1.0, -1.0] + [0.0] * 34
        templates[3] = samples
        self.assertEqual(_blurred_glyph(samples, 2.0, templates), (3, 4 / (4 + 2 / 4096)))
        bias = [0.0] * 16
        bias[3] = 1.0
        self.assertEqual(_blurred_glyph(samples, 2.0, templates, bias), (3, 1 / (1 + 2 / 16384)))
        templates[7] = samples
        self.assertEqual(_blurred_glyph(samples, 2.0, templates), (3, 0.0))
        self.assertEqual(_blurred_glyph([0.0] * 36, 0.0, templates), (0, 0.0))

    def test_bands_are_skipped_and_neighbouring_frames_matched(self) -> None:
        results = read_kana(self.image, self.frame, self.header, (True, False))
        self.assertEqual([r is not None for r in results], [False, False, True, True])
        self.assertEqual(read_kana(self.image, self.frame, self.header, (True, True)), (None,) * 4)
        # a rolling shutter shows the bands of the frame after or before the square's: the
        # check tries the square's frame, the one after it and the one before it
        for shown, expected in ((6, 6), (4, 4), (7, None)):
            mixed = replace(self.cells, kana=self.encoder.cells(shown).kana)
            image = card(mixed)
            frame = decode_frame(image)
            results = read_kana(image, frame, self.header)
            for lane, result in zip(KANA_LANES, results):
                if expected is None:
                    self.assertIsNone(result, (shown, lane))
                else:
                    self.assertEqual(result.header, LaneHeader(self.header.tag, expected))
                    truth = self.encoder.lane_data(expected).kana[KANA_LANES.index(lane)]
                    self.assertEqual(result.result.data, truth)
        # another stream's tag never matches
        self.assertEqual(
            read_kana(self.image, self.frame, LaneHeader(self.header.tag ^ 1, 5)), (None,) * 4
        )
        with self.assertRaises(ValueError):
            read_kana(self.image, self.frame, self.header, (False,))
        with self.assertRaises(IndexError):
            observe_band(self.image, self.frame, 2)

    def test_bands_out_of_view_read_nothing(self) -> None:
        # the bare square: no pilot in view
        square = render_square(self.cells, RenderOptions(size=512, supersample=2)).to_luma()
        frame = decode_frame(square)
        self.assertEqual(frame.lanes, "D0123")
        self.assertEqual(read_kana(square, frame, self.header), (None,) * 4)
        self.assertIsNone(observe_band(square, frame, 0))
        # an image the pose places no tile in reads nothing either, nor does a plane whose
        # buffer does not match its size
        blank = DecodedFrame(self.frame.pose, 0, False, None)
        self.assertEqual(read_kana(Luma(8, 8), blank, self.header), (None,) * 4)
        self.assertEqual(read_kana(Luma(0, 0), blank, self.header), (None,) * 4)
        broken = Luma(self.image.width, self.image.height, self.image.data)
        broken.data = bytes(5)
        self.assertEqual(read_kana(broken, self.frame, self.header), (None,) * 4)


class CardRenderTest(unittest.TestCase):
    def test_katakana_tiles_show_their_polarity_and_glyph(self) -> None:
        base = StreamEncoder(payload(200, 4), 1).cells(2)
        symbols = tuple(KanaSymbol(i % 16, i % 3 != 0) for i in range(KANA_TILE_COUNT))
        frame = replace(base, kana=symbols)
        image = render_frame(frame, RenderOptions(size=1024, supersample=1))
        self.assertEqual((image.width, image.height), (1024, 1668))
        palette = Palette()
        for index, tile in enumerate(kana_tiles()):
            glyph, light = symbols[index]
            # the pixel centres of the tile's square, against the definition
            x0 = math.ceil(tile.x)
            y0 = math.ceil(tile.y + SQUARE_TOP)
            for dx, dy in ((3, 3), (12, 12), (8, 17), (20, 6)):
                px, py = x0 + dx, y0 + dy
                u = px + 0.5 - tile.x
                v = py + 0.5 - SQUARE_TOP - tile.y
                inked = kana_inked(glyph, u, v)
                if inked:
                    step = 9 - tile.row if tile.band == 0 else tile.row
                    dark_glyph = tuple(
                        round(p + (palette.ice[k] - p) * step / 9)
                        for k, p in enumerate(palette.pink)
                    )
                    expected = palette.ink if light else dark_glyph
                else:
                    expected = palette.light if light else palette.background
                at = (py * 1024 + px) * 3
                self.assertEqual(
                    tuple(image.data[at : at + 3]), expected, f"tile {index} at ({dx}, {dy})"
                )

    def test_the_card_is_the_square_with_a_band_above_and_below(self) -> None:
        self.assertEqual(
            [card_height_px(size) for size in (512, 300, 777, 1024, 1)], [834, 489, 1266, 1668, 2]
        )


def costed(costs: Callable[[Work], float]) -> ScanSession:
    """A session whose work costs what ``costs`` says, however long it took."""
    return ScanSession(work_cost=lambda work, _measured_ms: costs(work))


#: A Pixel 6 held to its Cortex-A55 cores (the reference simulator's model).
A55 = {
    WorkKind.SEARCH: 105.0,
    WorkKind.TRACK: 14.5,
    WorkKind.MERGE: 10.0,
    WorkKind.BANDS: 15.0,
    WorkKind.TURNS: 75.0,
}


class UprightSessionTest(unittest.TestCase):
    def setUp(self) -> None:
        self.data = payload(3000, 3)
        # a phone held upright delivers landscape frames with the card turned a quarter
        self.forward = camera_homography(640, 480, 0.79, 92.0, tilt=0.15)

    def shoot(self, frame: int, seed: int) -> Luma:
        card = rendered(self.data, 2, frame, 512, 2).to_luma()
        return capture(card, self.forward, 640, 480, seed)

    def test_an_upright_camera_reads_both_bands_once_per_shown_frame(self) -> None:
        # a fast decoder: every capture has time to spare for the turn lanes too
        session = costed(lambda _work: 0.0)
        first = session.push(self.shoot(1, 1), 0)
        self.assertEqual((first.lanes, first.kana, first.turned), ("D0123", "P0K0P1K1", "0123"))
        # a second capture of the same shown frame tries no band and no turn lane again
        again = session.push(self.shoot(1, 2), 33)
        self.assertEqual((again.kana, again.turned), ("", ""))
        following = session.push(self.shoot(2, 3), 83)
        self.assertEqual((following.kana, following.turned), ("P0K0P1K1", "0123"))
        stats = session.stats()
        self.assertEqual((stats.kana_tries, stats.kana_lanes), (4, 8))
        self.assertEqual((stats.turn_tries, stats.turn_lanes, stats.spare_turns), (8, 8, 2))
        tag = StreamEncoder(self.data, 2).meta.tag
        self.assertEqual(
            list(session._kana_tried)[-2:], [(LaneHeader(tag, 2), 0), (LaneHeader(tag, 2), 1)]
        )
        # the session remembers the last KANA_MEMORY bands it tried, the two of each of the
        # last six shown frames
        self.assertEqual((KANA_MEMORY, KANA_BACKOFF), (12, 8))
        session._kana_tried.clear()
        session._kana_tried.extend((LaneHeader(0, frame), 0) for frame in range(KANA_MEMORY))
        self.assertEqual(session.push(self.shoot(3, 4), 166).kana, "P0K0P1K1")
        self.assertEqual(len(session._kana_tried), KANA_MEMORY)
        self.assertEqual(session._kana_tried[0], (LaneHeader(0, 2), 0))
        self.assertEqual(session._kana_tried[-1], (LaneHeader(tag, 3), 1))
        # a reset forgets the bands tried and the back-off
        session._kana_misses, session._kana_wait = 3, 3
        session.reset()
        self.assertEqual(
            (len(session._kana_tried), session._kana_misses, session._kana_wait), (0, 0, 0)
        )

    def test_a_slow_decoder_leaves_the_turn_lanes_to_the_next_capture(self) -> None:
        # a slow phone core: the bands take the first capture's spare time
        session = costed(lambda work: A55[work.kind] * work.count)
        first = session.push(self.shoot(1, 1), 0)
        self.assertEqual((first.kana, first.turned), ("P0K0P1K1", ""))
        again = session.push(self.shoot(1, 2), 33)
        self.assertEqual((again.kana, again.turned), ("", "0123"))
        following = session.push(self.shoot(2, 3), 83)
        self.assertEqual((following.kana, following.turned), ("P0K0P1K1", ""))
        self.assertEqual(session.stats().spare_turns, 0)

    def test_extra_parity_budget_requires_three_steady_intervals(self) -> None:
        session = ScanSession()
        budget = session._capture_budget
        self.assertEqual(
            [budget(t) for t in (0, 100, 200, 300, 403, 503, 650)],
            [CAPTURE_BUDGET_MS, CAPTURE_BUDGET_MS, 90, 95, 92, 92, 90],
        )
        for t in (850, 1050, 1250, 1650):
            self.assertLessEqual(budget(t), 180.0)
        self.assertEqual(budget(1650), CAPTURE_BUDGET_MS)
        session.reset()
        self.assertEqual([budget(t) for t in (0, 100, 200)], [CAPTURE_BUDGET_MS] * 2 + [90])

    def test_slow_capture_intervals_allow_more_turns_without_borrowing_twice(self) -> None:
        self.data = payload(12_182, 3)
        session = costed(lambda work: A55[work.kind] * work.count)
        times = [0, 100, 200, 300, 400, 433, 633, 833, 1033]
        for i, timestamp in enumerate(times):
            result = session.push(self.shoot(i, i + 1), timestamp)
            self.assertEqual(result.kana, "P0K0P1K1")
            self.assertEqual(result.turned, "0123" if i in (2, 4, 7, 8) else "", i)
        self.assertEqual(session.stats().spare_turns, 4)
        session.reset()
        self.assertIsNone(session._last_capture_ms)
        self.assertFalse(session._tried_turns)

    def test_verified_payload_skips_remaining_repair_lanes(self) -> None:
        for size, bands in ((200, 0), (432, 2)):
            self.data = payload(size, 3)
            session = costed(lambda _work: 0.0)
            result = session.push(self.shoot(0, 1), 0)
            self.assertEqual(result.completed.payload, self.data)
            self.assertEqual(session.stats().kana_tries, bands)
            self.assertEqual(session.stats().turn_tries, 0)

    def test_the_last_turn_try_tells_whether_a_capture_has_time_to_spare(self) -> None:
        costs = {
            WorkKind.SEARCH: 4.0,
            WorkKind.TRACK: 4.0,
            WorkKind.MERGE: 0.0,
            WorkKind.BANDS: 3.0,
            WorkKind.TURNS: 30.0,
        }
        seen: List[Work] = []

        def cost(work: Work) -> float:
            seen.append(work)
            return costs[work.kind] * work.count

        session = costed(cost)
        # 10 ms of work, and twice that for the turn lanes before any try: they fit
        first = session.push(self.shoot(1, 1), 0)
        self.assertEqual((first.kana, first.turned), ("P0K0P1K1", "0123"))
        self.assertEqual(
            seen, [Work(WorkKind.SEARCH), Work(WorkKind.BANDS, 2), Work(WorkKind.TURNS)]
        )
        # the try took 30 ms, which with the next capture's 10 ms does not fit
        following = session.push(self.shoot(2, 2), 83)
        self.assertEqual((following.kana, following.turned), ("P0K0P1K1", ""))
        again = session.push(self.shoot(2, 3), 116)
        self.assertEqual((again.kana, again.turned), ("", "0123"))
        self.assertEqual(session.stats().spare_turns, 1)
        self.assertAlmostEqual(CAPTURE_BUDGET_MS, 1000 / 30)


if __name__ == "__main__":
    unittest.main()
