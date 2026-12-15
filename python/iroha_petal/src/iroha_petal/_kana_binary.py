# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""Bounded binary recovery of a glyph word using the first 32 Reed-Solomon syndromes."""

from __future__ import annotations

from functools import cache
from typing import Sequence

from .rs import gf_exp, gf_mul

_PIVOTS = 224
_MOVES = 384
_GAP_LIMIT = 3072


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


def _moves(scores: Sequence[Sequence[int]], word: bytearray) -> list[tuple[int, int]]:
    """Rank alternatives by gap, tile and glyph. Keep only independent changes per tile."""
    ranked = []
    for i, row in enumerate(scores):
        best = max(row)
        glyph = row.index(best)
        word[i >> 1] |= glyph if i & 1 else glyph << 4
        for g, score in enumerate(row):
            gap = best - score
            if g != glyph and gap < _GAP_LIMIT:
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


def _solve(target: int, moves: Sequence[tuple[int, int]], columns: Sequence[int]) -> int | None:
    """Return a bit set of selected moves, stopping at the first exact syndrome match."""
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
            return None  # Dependent columns would make the solution ambiguous.

    def reduce_row(value: int) -> int:
        row = value << _PIVOTS
        while active := row & occupied:
            row ^= basis[active.bit_length() - 1]
        return row

    wanted = reduce_row(target)
    residual = wanted >> _PIVOTS
    if not residual:
        return wanted
    # At most two extra moves, trying each single before pairs in ascending order.
    seen: dict[int, tuple[int, int]] = {}
    for j in range(_PIVOTS, len(moves)):
        row = reduce_row(_syndrome(columns, *moves[j]))
        key = row >> _PIVOTS
        if key == residual:
            return (wanted ^ row) | (1 << j)
        pair = seen.get(key ^ residual)
        if pair is not None:
            i, other = pair
            return (wanted ^ row ^ other) | (1 << i) | (1 << j)
        seen.setdefault(key, (j, row))
    return None


def solve_glyph_word(
    scores: Sequence[Sequence[int]], whitening: bytes,
) -> tuple[bytes, int] | None:
    """Propose a word. The caller must verify all parity bytes and the exact frame check."""
    hard = bytearray(len(whitening))
    moves = _moves(scores, hard)
    columns = _columns(len(hard))
    target = 0
    for i, byte in enumerate(hard):
        target ^= _syndrome(columns, i, byte ^ whitening[i])
    selected = _solve(target, moves, columns)
    if selected is None:
        return None
    word = hard.copy()
    while selected:
        bit = selected.bit_length() - 1
        i, delta = moves[bit]
        word[i] ^= delta
        selected ^= 1 << bit
    return bytes(word), sum(a != b for a, b in zip(word, hard, strict=True))
