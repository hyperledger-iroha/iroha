# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""Bounded binary recovery of a glyph word using the first 32 Reed-Solomon syndromes."""

from __future__ import annotations

from bisect import bisect_right
from functools import cache
from itertools import islice
from typing import Callable, Iterator, Sequence

from .rs import gf_exp, gf_mul

_PIVOTS = 230
_MOVES = _PIVOTS + 512
_MATCH_LIMIT = 32
_TRIPLE_LIMIT = 320
_QUAD_K = 384
_GAP_LIMIT = 6144
_TileContext = Callable[[int], tuple[bool, int] | None]


class _DependentColumns(Exception):
    """An ambiguous basis stops all further rankings."""


@cache
def _columns(length: int) -> tuple[int, ...]:
    """Each column is the 256-bit syndrome of one bit in an unwhitened word."""
    return tuple(
        int.from_bytes(bytes(gf_mul(1 << bit, gf_exp(power * j)) for j in range(32)), "little")
        for power in reversed(range(length))
        for bit in range(8)
    )


def _syndrome(columns: Sequence[int], position: int, delta: int) -> int:
    value = 0
    while delta:
        bit = delta.bit_length() - 1
        value ^= columns[8 * position + bit]
        delta ^= 1 << bit
    return value


def _spatial_gap(row: Sequence[int], best: int, glyph: int) -> int:
    """Rank a positive gap by how the same XOR move pairs other likely glyphs."""
    score = row[glyph]
    peak = row[best]
    delta = best ^ glyph
    gain = 0
    for k, other in enumerate(row):
        if other < score or k == best or k == glyph:
            continue
        mate = row[delta ^ k]
        if mate <= score:
            support = max(0, 320 - (score - mate)) - max(0, 320 - (peak - other))
            # Use the strongest pair, keeping the first glyph on an absolute tie.
            if abs(support) > abs(gain):
                gain = support
    return max(1, min(_GAP_LIMIT - 1, peak - score - int(gain / 4)))


def _moves(
    scores: Sequence[Sequence[int]], word: bytearray, ranking: int, context: _TileContext | None,
) -> list[tuple[int, int]]:
    """Rank alternatives by gap, tile and glyph. Keep only independent changes per tile."""
    ranked = []
    for i, row in enumerate(scores):
        best = max(row)
        glyph = row.index(best)
        # In the optical ranking, only weak first choices need a polarity
        # adjustment. Both spill rules change the sort key only.
        scale = 64
        if context is not None and ranking == 0:
            margin = best - max(value for j, value in enumerate(row) if j != glyph)
            if 0 < margin < 1024 and (tile := context(i)) is not None:
                scale = 61 if tile[0] else 67
        elif context is not None and ranking == 3 and best < 6144:
            tile = context(i)
            if tile is not None:
                light, mask = tile
                if best < 4096 and mask == (15 if light else 0) and sum(v > 0 for v in row) >= 12:
                    scale = 40
                elif mask & 3 == 3:
                    # Between two light tiles, a weak peak can hide two nearly tied alternatives.
                    runner = max(value for j, value in enumerate(row) if j != glyph)
                    if 1024 <= best - runner < 1536 and sum(v > runner - 32 for v in row) >= 3:
                        scale = 48
        word[i >> 1] |= glyph if i & 1 else glyph << 4
        for g, score in enumerate(row):
            gap = best - score
            if g != glyph and gap < _GAP_LIMIT:
                # Preserve exact ties and eligibility. Only the sort key changes.
                if ranking == 2 and gap:
                    gap = _spatial_gap(row, glyph, g)
                elif scale != 64:
                    gap = min(_GAP_LIMIT - 1, (gap * scale + 32) >> 6)
                ranked.append((gap << 13) | (i << 4) | g)
    ranked.sort()
    span = [1] * len(scores)  # Bit d means the previous moves already span XOR delta d.
    moves = []
    for item in ranked:
        i = (item & 8191) >> 4
        shift = 0 if i & 1 else 4
        delta = ((word[i >> 1] >> shift) ^ item) & 15
        previous = span[i]
        if previous & (1 << delta):
            continue
        while previous:
            bit = previous.bit_length() - 1
            span[i] |= 1 << (bit ^ delta)
            previous ^= 1 << bit
        moves.append((i >> 1, delta << shift))
        if len(moves) == _MOVES:
            break
    return moves


def _solve(
    target: int, moves: Sequence[tuple[int, int]], columns: Sequence[int], ranking: int,
) -> Iterator[int]:
    """Yield the first short match alone, or exact triples then quadruples in rank order."""
    # Pack the syndrome above the move bits. Row XOR then records the solution as we go.
    basis = [0] * (_PIVOTS + 256)
    occupied = 0
    for i, (position, delta) in enumerate(moves[:_PIVOTS]):
        row = (_syndrome(columns, position, delta) << _PIVOTS) | (1 << i)
        while row >> _PIVOTS:
            pivot = row.bit_length() - 1
            if not basis[pivot]:
                basis[pivot] = row
                occupied |= 1 << pivot
                break
            row ^= basis[pivot]
        else:
            raise _DependentColumns

    def reduce_row(value: int) -> int:
        row = value << _PIVOTS
        while active := row & occupied:
            row ^= basis[active.bit_length() - 1]
        return row

    wanted = reduce_row(target)
    residual = wanted >> _PIVOTS
    if not residual:
        yield wanted
        return
    # Keep every reduced column. Try each single before pairs with earlier moves.
    seen: dict[int, list[int]] = {}
    extras: list[int] = []
    keys: list[int] = []
    for j, move in enumerate(moves[_PIVOTS:]):
        row = reduce_row(_syndrome(columns, *move))
        key = row >> _PIVOTS
        if key == residual:
            yield (wanted ^ row) | (1 << (_PIVOTS + j))
            return
        pair = seen.get(key ^ residual)
        if pair is not None:
            i = pair[0]
            yield (wanted ^ row ^ extras[i]) | (((1 << i) | (1 << j)) << _PIVOTS)
            return
        seen.setdefault(key, []).append(j)
        extras.append(row)
        keys.append(key)

    # The lists already order all matching k > j by increasing rank.
    for j in range(1, min(len(extras), _TRIPLE_LIMIT)):
        need = residual ^ keys[j]
        for i in range(j):
            indices = seen.get(need ^ keys[i])
            if indices is not None:
                for k in indices[bisect_right(indices, j):]:
                    selected = (1 << i) | (1 << j) | (1 << k)
                    yield (wanted ^ extras[i] ^ extras[j] ^ extras[k]) | (selected << _PIVOTS)

    # Add each pair once when j first becomes eligible. Visit ties newest
    # first to give descending (j, i) for fixed (k, last).
    pairs: dict[int, list[int]] = {}
    for k in range(2, min(len(extras) - 1, _QUAD_K)):
        j = k - 1
        # All indices are zero-based among the non-pivot moves. The spatial
        # ranking also joins pairs within a separate late window.
        start = end = 0
        if ranking == 0:
            if j < 192:
                end = min(j, 96)
        elif ranking == 2:
            if j < 160:
                end = min(j, 104)
            elif j < 192:
                end = 16
            elif j < 256:
                start, end = 192, j
        elif ranking == 3:
            if j < 152:
                end = min(j, 128)
            elif j < 176:
                end = 80
            elif j < 192:
                end = 40
        elif j < 192:
            end = min(j, 128) if j < 160 else 48
        base = j << 8
        for i in range(start, end):
            pairs.setdefault(keys[i] ^ keys[j], []).append(base | i)
        need = residual ^ keys[k]
        for last in range(k + 1, len(extras)):
            matches = pairs.get(need ^ keys[last])
            if matches is None:
                continue
            for packed in reversed(matches):
                i, j = packed & 255, packed >> 8
                selected = (1 << i) | (1 << j) | (1 << k) | (1 << last)
                yield (
                    wanted ^ extras[i] ^ extras[j] ^ extras[k] ^ extras[last]
                ) | (selected << _PIVOTS)


def _candidate(
    scores: Sequence[Sequence[int]], hard: bytearray, moves: Sequence[tuple[int, int]], selected: int,
) -> tuple[bytes, int, int]:
    """Count changed bytes and score final nibbles after combining every selected delta."""
    word = hard.copy()
    while selected:
        bit = selected.bit_length() - 1
        i, delta = moves[bit]
        word[i] ^= delta
        selected ^= 1 << bit
    changed = penalty = 0
    for i, (a, b) in enumerate(zip(hard, word, strict=True)):
        if a != b:
            changed += 1
            high, low = scores[2 * i], scores[2 * i + 1]
            penalty += high[a >> 4] - high[b >> 4] + low[a & 15] - low[b & 15]
    return bytes(word), changed, penalty


def solve_glyph_word(
    scores: Sequence[Sequence[int]], whitening: bytes,
    recalibrate: Callable[[], Sequence[Sequence[int]]] | None = None,
    adjust: Callable[[], Sequence[Sequence[int]]] | None = None,
    neighbours: Callable[[], Sequence[Sequence[int]]] | None = None,
    context: _TileContext | None = None,
) -> tuple[bytes, int] | None:
    """Select one word before the caller checks all parity bytes and the exact frame."""
    columns = _columns(len(whitening))
    saved = None
    for index, retry in enumerate((None, recalibrate, adjust, neighbours)):
        if index:
            if retry is None:
                break
            scores = retry()
        hard = bytearray(len(whitening))
        moves = _moves(scores, hard, index, context)
        target = 0
        for i, byte in enumerate(hard):
            target ^= _syndrome(columns, i, byte ^ whitening[i])
        try:
            for selected in islice(_solve(target, moves, columns, index), _MATCH_LIMIT):
                word, changed, penalty = _candidate(scores, hard, moves, selected)
                if penalty < 65536:
                    return word, changed
                if saved is None:
                    saved = word, changed
        except _DependentColumns:
            break
    return saved
