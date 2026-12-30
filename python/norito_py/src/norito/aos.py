# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""Array-of-Struct helpers for Norito adaptive columnar layouts.

Enum rows begin with the count alone. Other shapes follow it with AOS_VERSION.
"""

from __future__ import annotations

import struct
from collections.abc import Callable, Sequence
from typing import TypeVar

from .varint import append_varint, decode_varint

AOS_VERSION: int = 0x1
EnumMarker = tuple[str, int | str]
_T = TypeVar("_T")
_Writer = Callable[[bytearray, _T], None]
_Reader = Callable[[bytes, int], tuple[_T, int]]


def _encode_rows(
    rows: Sequence[tuple[int, _T, bool]], write_value: _Writer[_T], *, enum: bool = False
) -> bytes:
    buf = bytearray()
    append_varint(buf, len(rows))
    if not enum:
        buf.append(AOS_VERSION)
    for row_id, value, flag in rows:
        buf.extend(int(row_id).to_bytes(8, "little"))
        write_value(buf, value)
        buf.append(1 if flag else 0)
    return bytes(buf)


def _decode_rows(
    data: bytes, read_value: _Reader[_T], *, enum: bool = False
) -> list[tuple[int, _T, bool]]:
    count, offset = decode_varint(data)
    if not enum:
        if offset == len(data):
            raise ValueError("missing AoS version byte")
        if data[offset] != AOS_VERSION:
            raise ValueError(f"Unsupported AoS version byte {data[offset]:#04x}")
        offset += 1
    # ID + length or tag + flag. Enum tags always have at least one payload byte.
    min_size = 11 if enum else 10
    if count > (len(data) - offset) // min_size:
        raise ValueError("AoS row count exceeds payload")
    rows = []
    try:
        for _ in range(count):
            row_id = struct.unpack_from("<Q", data, offset)[0]
            value, offset = read_value(data, offset + 8)
            rows.append((row_id, value, data[offset] != 0))
            offset += 1
    except (IndexError, struct.error) as exc:
        raise ValueError("Truncated AoS payload") from exc
    if offset != len(data):
        raise ValueError("Trailing bytes after AoS decode")
    return rows


def _write_blob(buf: bytearray, value: bytes) -> None:
    append_varint(buf, len(value))
    buf.extend(value)


def _read_blob(data: bytes, offset: int) -> tuple[bytes, int]:
    size, offset = decode_varint(data, offset)
    end = offset + size
    if end > len(data):
        raise ValueError("Truncated AoS field")
    return bytes(data[offset:end]), end


def _write_text(buf: bytearray, value: str) -> None:
    _write_blob(buf, value.encode("utf-8"))


def _read_text(data: bytes, offset: int) -> tuple[str, int]:
    value, end = _read_blob(data, offset)
    return value.decode("utf-8"), end


def _write_u32(buf: bytearray, value: int | str) -> None:
    buf.extend(int(value).to_bytes(4, "little"))


def _read_u32(data: bytes, offset: int) -> tuple[int, int]:
    return struct.unpack_from("<I", data, offset)[0], offset + 4


def _tag(value: int) -> int:
    if value not in (0, 1):
        raise ValueError(f"invalid AoS tag {value}")
    return value


def _optional(
    write: _Writer[_T], read: _Reader[_T]
) -> tuple[_Writer[_T | None], _Reader[_T | None]]:
    def write_optional(buf: bytearray, value: _T | None) -> None:
        buf.append(value is not None)
        if value is not None:
            write(buf, value)

    def read_optional(data: bytes, offset: int) -> tuple[_T | None, int]:
        if _tag(data[offset]):
            return read(data, offset + 1)
        return None, offset + 1

    return write_optional, read_optional


_write_optstr, _read_optstr = _optional(_write_text, _read_text)
_write_optu32, _read_optu32 = _optional(_write_u32, _read_u32)


def _write_marker(buf: bytearray, value: EnumMarker) -> None:
    tag, payload = value
    if tag == "name":
        buf.append(0)
        _write_text(buf, str(payload))
    elif tag == "code":
        buf.append(1)
        _write_u32(buf, payload)
    else:
        raise ValueError(f"unknown enum marker tag {tag!r}")


def _read_marker(data: bytes, offset: int) -> tuple[EnumMarker, int]:
    if _tag(data[offset]):
        code, end = _read_u32(data, offset + 1)
        return ("code", code), end
    name, end = _read_text(data, offset + 1)
    return ("name", name), end


def encode_rows_u64_str_bool(rows: Sequence[tuple[int, str, bool]]) -> bytes:
    return _encode_rows(rows, _write_text)


def decode_rows_u64_str_bool(data: bytes) -> list[tuple[int, str, bool]]:
    return _decode_rows(data, _read_text)


def encode_rows_u64_bytes_bool(rows: Sequence[tuple[int, bytes, bool]]) -> bytes:
    return _encode_rows(rows, _write_blob)


def decode_rows_u64_bytes_bool(data: bytes) -> list[tuple[int, bytes, bool]]:
    return _decode_rows(data, _read_blob)


def encode_rows_u64_optstr_bool(rows: Sequence[tuple[int, str | None, bool]]) -> bytes:
    return _encode_rows(rows, _write_optstr)


def decode_rows_u64_optstr_bool(data: bytes) -> list[tuple[int, str | None, bool]]:
    return _decode_rows(data, _read_optstr)


def encode_rows_u64_optu32_bool(rows: Sequence[tuple[int, int | None, bool]]) -> bytes:
    return _encode_rows(rows, _write_optu32)


def decode_rows_u64_optu32_bool(data: bytes) -> list[tuple[int, int | None, bool]]:
    return _decode_rows(data, _read_optu32)


def encode_rows_u64_enum_bool(rows: Sequence[tuple[int, EnumMarker, bool]]) -> bytes:
    return _encode_rows(rows, _write_marker, enum=True)


def decode_rows_u64_enum_bool(data: bytes) -> list[tuple[int, EnumMarker, bool]]:
    return _decode_rows(data, _read_marker, enum=True)


__all__ = [
    "decode_rows_u64_bytes_bool",
    "decode_rows_u64_enum_bool",
    "decode_rows_u64_optstr_bool",
    "decode_rows_u64_optu32_bool",
    "decode_rows_u64_str_bool",
    "encode_rows_u64_bytes_bool",
    "encode_rows_u64_enum_bool",
    "encode_rows_u64_optstr_bool",
    "encode_rows_u64_optu32_bool",
    "encode_rows_u64_str_bool",
]
