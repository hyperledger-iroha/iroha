# Copyright 2024 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""7-bit little-endian varint helpers."""

from __future__ import annotations

from typing import Iterator, Tuple


class VarintError(ValueError):
    """Raised when a value or its representation is not a canonical u64 varint."""


def append_varint(out: bytearray, value: int) -> None:
    """Append the shortest unsigned 64-bit encoding directly to a payload."""
    if not 0 <= value < 1 << 64:
        raise VarintError("varint must fit in u64")
    while value >= 0x80:
        out.append((value & 0x7F) | 0x80)
        value >>= 7
    out.append(value)


def encode_varint(value: int) -> bytes:
    """Encode an unsigned 64-bit integer as a shortest little-endian varint."""
    out = bytearray()
    append_varint(out, value)
    return bytes(out)


def decode_varint(data: bytes, offset: int = 0) -> Tuple[int, int]:
    """Return the canonical u64 at *offset* and the first unconsumed index."""
    result = 0
    for shift in range(0, 64, 7):
        if not 0 <= offset < len(data):
            raise VarintError("unexpected end of data while decoding varint")
        byte = data[offset]
        offset += 1
        payload = byte & 0x7F
        if shift == 63 and payload > 1:
            raise VarintError("varint exceeds 64 bits")
        result |= payload << shift
        if byte < 0x80:
            if shift and not byte:
                raise VarintError("non-canonical varint")
            return result, offset
    raise VarintError("varint exceeds 64 bits")


def iter_varints(data: bytes) -> Iterator[int]:
    """Yield successive varints from *data*."""

    offset = 0
    while offset < len(data):
        value, offset = decode_varint(data, offset)
        yield value


__all__ = ["encode_varint", "decode_varint", "iter_varints", "VarintError"]
