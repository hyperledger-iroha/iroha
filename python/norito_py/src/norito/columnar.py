"""Columnar helpers for Norito adaptive layouts (subset of Rust implementation)."""

from __future__ import annotations

from collections.abc import Callable, Iterable, Iterator, Sequence
from dataclasses import dataclass
from itertools import pairwise
from struct import Struct
from typing import TypeVar

from . import aos
from .heuristics import (
    AOS_NCB_SMALL_N,
    COMBO_DICT_AVG_LEN_MIN,
    COMBO_DICT_RATIO_MAX,
    COMBO_ENABLE_ID_DELTA,
    COMBO_ENABLE_NAME_DICT,
    COMBO_ID_DELTA_MIN_ROWS,
    COMBO_NO_DELTA_SMALL_N_IF_EMPTY,
)
from .varint import append_varint, decode_varint

DESC_U64_STR_BOOL = 0x13
DESC_U64_DELTA_STR_BOOL = 0x53
DESC_U64_DICT_STR_BOOL = 0x93
# Optional column descriptors.
DESC_U64_OPTSTR_BOOL = 0x1B
DESC_U64_DELTA_OPTSTR_BOOL = 0x5B
DESC_U64_OPTU32_BOOL = 0x1C
DESC_U64_DELTA_OPTU32_BOOL = 0x5C
# Raw bytes descriptors.
DESC_U64_BYTES_BOOL = 0x14
DESC_U64_DELTA_BYTES_BOOL = 0x54
# Enum descriptors.
DESC_U64_ENUM_BOOL = 0x61
DESC_U64_DELTA_ENUM_BOOL = 0x63
DESC_U64_ENUM_BOOL_CODEDELTA = 0x65
DESC_U64_DELTA_ENUM_BOOL_CODEDELTA = 0x67
DESC_U64_ENUM_BOOL_DICT = 0xE1
DESC_U64_DELTA_ENUM_BOOL_DICT = 0xE3
DESC_U64_ENUM_BOOL_DICT_CODEDELTA = 0xE5
DESC_U64_DELTA_ENUM_BOOL_DICT_CODEDELTA = 0xE7

# Enum descriptors use a separate ID delta bit.
_ID_DELTA = 0x40
_NAME_DICTIONARY = 0x80
_ENUM_ID_DELTA = 0x02
_ENUM_CODE_DELTA = 0x04
_ENUM_DESCRIPTORS = (
    DESC_U64_ENUM_BOOL,
    DESC_U64_DELTA_ENUM_BOOL,
    DESC_U64_ENUM_BOOL_CODEDELTA,
    DESC_U64_DELTA_ENUM_BOOL_CODEDELTA,
    DESC_U64_ENUM_BOOL_DICT,
    DESC_U64_DELTA_ENUM_BOOL_DICT,
    DESC_U64_ENUM_BOOL_DICT_CODEDELTA,
    DESC_U64_DELTA_ENUM_BOOL_DICT_CODEDELTA,
)

TAG_ENUM_NAME = 0
TAG_ENUM_CODE = 1


@dataclass(frozen=True)
class EnumName:
    """Enumeration value represented by a human-readable name."""

    value: str


@dataclass(frozen=True)
class EnumCode:
    """Enumeration value represented by an explicit numeric code."""

    value: int


EnumValue = EnumName | EnumCode | str | int | tuple[str, str | int]

ADAPTIVE_TAG_AOS = 0x00
ADAPTIVE_TAG_NCB = 0x01


def encode_ncb_u64_str_bool(rows: Sequence[tuple[int, str, bool]]) -> bytes:
    dictionary = None
    if COMBO_ENABLE_NAME_DICT:
        dictionary = _name_dictionary((name for _, name, _ in rows), len(rows))
    # The string dictionary descriptor always uses fixed-width IDs.
    if dictionary is not None:
        buf = _start_block(rows, DESC_U64_DICT_STR_BOOL, False)
    else:
        buf = _start_block(rows, DESC_U64_STR_BOOL, _field_id_delta(rows))
    _write_names(buf, len(rows), (name for _, name, _ in rows), dictionary)
    return _finish_block(buf, rows)


def encode_rows_u64_str_bool_adaptive(rows: Sequence[tuple[int, str, bool]]) -> bytes:
    return _encode_adaptive(rows, aos.encode_rows_u64_str_bool, encode_ncb_u64_str_bool)


def decode_rows_u64_str_bool_adaptive(payload: bytes) -> list[tuple[int, str, bool]]:
    return _decode_adaptive(payload, aos.decode_rows_u64_str_bool, decode_ncb_u64_str_bool)


def decode_ncb_u64_str_bool(data: bytes) -> list[tuple[int, str, bool]]:
    block = _BlockReader(data, DESC_U64_STR_BOOL, DESC_U64_DELTA_STR_BOOL, DESC_U64_DICT_STR_BOOL)
    return block.rows(block.names(block.count))


def encode_ncb_u64_optstr_bool(rows: Sequence[tuple[int, str | None, bool]]) -> bytes:
    buf, count = _start_optional_block(rows, DESC_U64_OPTSTR_BOOL)
    fields = (value.encode("utf-8") for _, value, _ in rows if value is not None)
    _write_offset_fields(buf, count, fields)
    return _finish_block(buf, rows)


def encode_rows_u64_optstr_bool_adaptive(rows: Sequence[tuple[int, str | None, bool]]) -> bytes:
    return _encode_adaptive(rows, aos.encode_rows_u64_optstr_bool, encode_ncb_u64_optstr_bool)


def decode_rows_u64_optstr_bool_adaptive(payload: bytes) -> list[tuple[int, str | None, bool]]:
    return _decode_adaptive(payload, aos.decode_rows_u64_optstr_bool, decode_ncb_u64_optstr_bool)


def decode_ncb_u64_optstr_bool(data: bytes) -> list[tuple[int, str | None, bool]]:
    block = _BlockReader(data, DESC_U64_OPTSTR_BOOL, DESC_U64_DELTA_OPTSTR_BOOL)
    return block.optional_rows(lambda n: block.fields(n, _utf8))


def encode_ncb_u64_optu32_bool(rows: Sequence[tuple[int, int | None, bool]]) -> bytes:
    buf, _ = _start_optional_block(rows, DESC_U64_OPTU32_BOOL)
    for _, value, _ in rows:
        if value is not None:
            _write_u32(buf, value)
    return _finish_block(buf, rows)


def encode_rows_u64_optu32_bool_adaptive(rows: Sequence[tuple[int, int | None, bool]]) -> bytes:
    return _encode_adaptive(rows, aos.encode_rows_u64_optu32_bool, encode_ncb_u64_optu32_bool)


def decode_rows_u64_optu32_bool_adaptive(payload: bytes) -> list[tuple[int, int | None, bool]]:
    return _decode_adaptive(payload, aos.decode_rows_u64_optu32_bool, decode_ncb_u64_optu32_bool)


def decode_ncb_u64_optu32_bool(data: bytes) -> list[tuple[int, int | None, bool]]:
    block = _BlockReader(data, DESC_U64_OPTU32_BOOL, DESC_U64_DELTA_OPTU32_BOOL)
    return block.optional_rows(lambda n: block.integers(n, _U32, "values"))


def encode_ncb_u64_bytes_bool(rows: Sequence[tuple[int, bytes, bool]]) -> bytes:
    buf = _start_block(rows, DESC_U64_BYTES_BOOL, _field_id_delta(rows))
    _pad_to(buf, 4)
    _write_offset_fields(buf, len(rows), (value for _, value, _ in rows))
    return _finish_block(buf, rows)


def encode_rows_u64_bytes_bool_adaptive(rows: Sequence[tuple[int, bytes, bool]]) -> bytes:
    return _encode_adaptive(rows, aos.encode_rows_u64_bytes_bool, encode_ncb_u64_bytes_bool)


def decode_rows_u64_bytes_bool_adaptive(payload: bytes) -> list[tuple[int, bytes, bool]]:
    return _decode_adaptive(payload, aos.decode_rows_u64_bytes_bool, decode_ncb_u64_bytes_bool)


def decode_ncb_u64_bytes_bool(data: bytes) -> list[tuple[int, bytes, bool]]:
    block = _BlockReader(data, DESC_U64_BYTES_BOOL, DESC_U64_DELTA_BYTES_BOOL)
    block.align(4)
    return block.rows(block.fields(block.count, bytes))


def encode_ncb_u64_enum_bool(
    rows: Sequence[tuple[int, EnumValue, bool]],
    *,
    use_delta_ids: bool | None = None,
    use_name_dict: bool | None = None,
    use_code_delta: bool | None = None,
) -> bytes:
    rows = _enum_rows(rows)
    names: list[str] = []
    codes: list[int] = []
    tags = bytearray()
    for _, value, _ in rows:
        tag, payload = _enum_value_to_marker(value)
        if tag == "name":
            tags.append(TAG_ENUM_NAME)
            names.append(str(payload))
        else:
            tags.append(TAG_ENUM_CODE)
            codes.append(int(payload))

    dictionary = _name_dictionary(names, len(names), use_name_dict)
    code_delta = _use_delta(codes, len(codes), 4, use_code_delta)
    descriptor = DESC_U64_ENUM_BOOL_DICT if dictionary is not None else DESC_U64_ENUM_BOOL
    if code_delta:
        descriptor |= _ENUM_CODE_DELTA
    buf = _start_block(
        rows, descriptor, _id_delta(rows, use_delta_ids), id_delta_bit=_ENUM_ID_DELTA
    )
    buf.extend(tags)
    _write_names(buf, len(names), names, dictionary)
    _pad_to(buf, 4)
    _write_integers(buf, codes, 4, code_delta)
    return _finish_block(buf, rows)


def encode_rows_u64_enum_bool_adaptive(rows: Sequence[tuple[int, EnumValue, bool]]) -> bytes:
    def encode_aos(block: Sequence[tuple[int, EnumValue, bool]]) -> bytes:
        # Materialize full marker rows only for the small-block comparison.
        return aos.encode_rows_u64_enum_bool(
            [(row_id, _enum_value_to_marker(value), flag) for row_id, value, flag in block]
        )

    return _encode_adaptive(_enum_rows(rows), encode_aos, encode_ncb_u64_enum_bool)


def decode_rows_u64_enum_bool_adaptive(
    payload: bytes,
) -> list[tuple[int, EnumName | EnumCode, bool]]:
    def decode_aos(body: bytes) -> list[tuple[int, EnumName | EnumCode, bool]]:
        return [
            (row_id, _marker_to_enum_value(marker), flag)
            for row_id, marker, flag in aos.decode_rows_u64_enum_bool(body)
        ]

    return _decode_adaptive(payload, decode_aos, decode_ncb_u64_enum_bool)


def decode_ncb_u64_enum_bool(data: bytes) -> list[tuple[int, EnumName | EnumCode, bool]]:
    block = _BlockReader(data, *_ENUM_DESCRIPTORS, id_delta_bit=_ENUM_ID_DELTA)
    tags = block.take(block.count, "tags")
    name_count = sum(tag == TAG_ENUM_NAME for tag in tags)
    names = iter(block.names(name_count))
    # The code column is aligned even when every row contains a name.
    block.align(4)
    codes = block.integers(
        block.count - name_count, _U32, "codes", delta=bool(block.desc & _ENUM_CODE_DELTA)
    )

    def values() -> Iterator[EnumName | EnumCode]:
        for tag in tags:
            if tag == TAG_ENUM_NAME:
                yield EnumName(next(names))
            elif tag == TAG_ENUM_CODE:
                yield EnumCode(next(codes))
            else:
                raise ValueError(f"invalid enum tag {tag}")

    return block.rows(values())


_Row = TypeVar("_Row")


def _encode_adaptive(
    rows: Sequence[_Row],
    encode_aos: Callable[[Sequence[_Row]], bytes],
    encode_ncb: Callable[[Sequence[_Row]], bytes],
) -> bytes:
    """Compare small blocks, preferring AoS on ties. Larger blocks always use NCB."""
    ncb_body = encode_ncb(rows)
    if len(rows) <= AOS_NCB_SMALL_N:
        aos_body = encode_aos(rows)
        if len(aos_body) <= len(ncb_body):
            return bytes([ADAPTIVE_TAG_AOS]) + aos_body
    return bytes([ADAPTIVE_TAG_NCB]) + ncb_body


def _decode_adaptive(
    payload: bytes,
    decode_aos: Callable[[bytes], list[_Row]],
    decode_ncb: Callable[[bytes], list[_Row]],
) -> list[_Row]:
    if not payload:
        raise ValueError("adaptive payload is empty")
    tag = payload[0]
    if tag == ADAPTIVE_TAG_AOS:
        return decode_aos(payload[1:])
    if tag == ADAPTIVE_TAG_NCB:
        return decode_ncb(payload[1:])
    raise ValueError(f"unknown adaptive tag {tag}")


_HEADER = Struct("<IB")
_U32 = Struct("<I")
_U64 = Struct("<Q")
_Value = TypeVar("_Value")


def _utf8(field: memoryview) -> str:
    return str(field, "utf-8")


class _BlockReader:
    """Read the NCB columns once in wire order, then assemble owned rows."""

    def __init__(self, data: bytes, *descriptors: int, id_delta_bit: int = _ID_DELTA) -> None:
        if len(data) < _HEADER.size:
            raise ValueError("NCB payload too short")
        self.count, self.desc = _HEADER.unpack_from(data)
        if self.desc not in descriptors:
            raise ValueError(f"Unsupported NCB descriptor 0x{self.desc:02x}")
        self.data = data
        self.offset = _HEADER.size
        self.align(8)
        self.ids = self.integers(self.count, _U64, "IDs", delta=bool(self.desc & id_delta_bit))

    def take(self, size: int, field: str) -> memoryview:
        start = self.offset
        self.offset += size
        if self.offset > len(self.data):
            raise ValueError(f"NCB payload truncated ({field})")
        return memoryview(self.data)[start : self.offset]

    def align(self, width: int, *, base: int = 0) -> None:
        size = (base - self.offset) % width
        if size and any(self.take(size, "column padding")):
            raise ValueError("Invalid NCB column padding")

    def integers(
        self, count: int, fmt: Struct, field: str, *, delta: bool = False
    ) -> Iterator[int]:
        if not delta or not count:
            column = self.take(count * fmt.size, field)
            return (value for (value,) in fmt.iter_unpack(column))

        # The base and at least one byte per delta must fit before expanding the column.
        if fmt.size + count - 1 > len(self.data) - self.offset:
            raise ValueError(f"NCB payload truncated ({field})")
        values = [fmt.unpack(self.take(fmt.size, field))[0]]
        limit = 1 << (8 * fmt.size)
        for _ in range(1, count):
            encoded, self.offset = decode_varint(self.data, self.offset)
            value = values[-1] + _zigzag_decode(encoded)
            if not 0 <= value < limit:
                raise ValueError(f"NCB {field} delta out of range")
            values.append(value)
        return iter(values)

    def fields(self, count: int, decode: Callable[[memoryview], _Value]) -> list[_Value]:
        table = self.take((count + 1) * 4, "offsets")
        if _U32.unpack_from(table)[0]:
            raise ValueError("NCB offsets must start at zero")
        blob = memoryview(self.data)[self.offset :]
        fields = []
        start = 0
        for (end,) in _U32.iter_unpack(table[4:]):
            if not start <= end <= len(blob):
                raise ValueError("Invalid NCB field offset")
            # Validate each field before proceeding. Offsets cannot split UTF-8 characters.
            fields.append(decode(blob[start:end]))
            start = end
        self.offset += start
        return fields

    def names(self, count: int) -> list[str]:
        self.align(4)
        if not self.desc & _NAME_DICTIONARY:
            return self.fields(count, _utf8)

        size = _U32.unpack(self.take(4, "dictionary length"))[0]
        names = self.fields(size, _utf8)
        self.align(4)
        codes = self.integers(count, _U32, "dictionary codes")

        result = []
        for code in codes:
            if code >= size:
                raise ValueError("Invalid NCB name dictionary code")
            result.append(names[code])
        return result

    def bitmap(self, field: str) -> memoryview:
        bits = self.take((self.count + 7) // 8, f"{field} bits")
        used = self.count % 8
        if used and bits[-1] >> used:
            raise ValueError(f"Invalid NCB {field} padding")
        return bits

    def optional_rows(
        self, read: Callable[[int], Iterable[_Value]]
    ) -> list[tuple[int, _Value | None, bool]]:
        # Values align relative to the start of the presence bitmap, not the block.
        start = self.offset
        bits = self.bitmap("presence")
        self.align(4, base=start)
        values = iter(read(sum(byte.bit_count() for byte in bits)))
        return self.rows(next(values) if bit else None for bit in _iter_bits(bits, self.count))

    def rows(self, values: Iterable[_Value]) -> list[tuple[int, _Value, bool]]:
        flags = self.bitmap("flag")
        if self.offset != len(self.data):
            raise ValueError("Trailing bytes after NCB flags")
        return list(zip(self.ids, values, _iter_bits(flags, self.count), strict=True))


def _iter_bits(bits: memoryview, count: int) -> Iterator[bool]:
    for i in range(count):
        yield bool(bits[i // 8] & (1 << (i % 8)))


_Rows = Sequence[tuple[int, object, bool]]


def _use_delta(values: Iterable[int], count: int, width: int, force: bool | None = None) -> bool:
    """The first value stays fixed. Each subsequent gap must fit a signed 64-bit delta."""
    if force is False or (force is None and count < 2):
        return False
    budget = width * (count - 1)
    for previous, current in pairwise(values):
        delta = current - previous
        if not -(1 << 63) <= delta < 1 << 63:
            return False
        if force is None:
            budget -= _varint_len(_zigzag_encode(delta))
            if budget <= 0:
                return False
    return True


def _id_delta(rows: _Rows, force: bool | None = None) -> bool:
    return _use_delta((int(row_id) for row_id, _, _ in rows), len(rows), 8, force)


def _field_id_delta(rows: _Rows) -> bool:
    # Only plain string and byte fields use the small-block empty-field rule.
    if not COMBO_ENABLE_ID_DELTA or len(rows) < COMBO_ID_DELTA_MIN_ROWS:
        return False
    if len(rows) <= COMBO_NO_DELTA_SMALL_N_IF_EMPTY and any(not value for _, value, _ in rows):
        return False
    return _id_delta(rows)


def _write_integers(buf: bytearray, values: Iterable[int], width: int, delta: bool) -> None:
    previous = None
    limit = 1 << (8 * width)
    for value in values:
        if delta and previous is not None:
            if not 0 <= value < limit:
                raise OverflowError(f"NCB value outside u{8 * width} range")
            append_varint(buf, _zigzag_encode(value - previous))
        else:
            buf.extend(value.to_bytes(width, "little"))
        previous = value


def _start_block(
    rows: _Rows, descriptor: int, delta: bool, *, id_delta_bit: int = _ID_DELTA
) -> bytearray:
    buf = bytearray()
    _write_u32(buf, len(rows))
    buf.append(descriptor | (id_delta_bit if delta else 0))
    _pad_to(buf, 8)
    _write_integers(buf, (int(row_id) for row_id, _, _ in rows), 8, delta)
    return buf


def _write_bitmap(buf: bytearray, bits: Iterable[bool]) -> int:
    """Append little-endian bits and return the number set."""
    count = 0
    for i, bit in enumerate(bits):
        if i % 8 == 0:
            buf.append(0)
        if bit:
            buf[-1] |= 1 << (i % 8)
            count += 1
    return count


def _start_optional_block(rows: _Rows, descriptor: int) -> tuple[bytearray, int]:
    buf = _start_block(rows, descriptor, _id_delta(rows))
    start = len(buf)
    present = _write_bitmap(buf, (value is not None for _, value, _ in rows))
    # The optional column starts at its presence bits, even after unaligned deltas.
    _pad_to(buf, 4, base=start)
    return buf, present


def _finish_block(buf: bytearray, rows: _Rows) -> bytes:
    _write_bitmap(buf, (flag for _, _, flag in rows))
    return bytes(buf)


def _write_offset_fields(buf: bytearray, count: int, fields: Iterable[bytes]) -> None:
    """Reserve the offsets and fill them as each field is appended to the final blob."""
    pos = len(buf)
    buf.extend(bytes(4 * (count + 1)))
    start = len(buf)
    for field in fields:
        buf.extend(field)
        pos += 4
        offset = len(buf) - start
        if offset >= 1 << 32:
            raise OverflowError("NCB field offset exceeds u32")
        _U32.pack_into(buf, pos, offset)


def _name_dictionary(
    names: Iterable[str], count: int, force: bool | None = None
) -> dict[str, int] | None:
    if force is False:
        return None
    dictionary: dict[str, int] | None = {}
    total_len = 0
    limit = count if force else count * COMBO_DICT_RATIO_MAX
    for name in names:
        if dictionary is None:
            # Keep the same hashability and length checks for the remaining names.
            hash(name)
        else:
            dictionary.setdefault(name, len(dictionary))
            # Distinct names can only increase. Drop the table once no suffix can meet the ratio.
            if len(dictionary) > limit:
                dictionary = None
        total_len += len(name)
    # The heuristic counts characters, while wire offsets count UTF-8 bytes.
    if force or (count and total_len / count >= COMBO_DICT_AVG_LEN_MIN):
        return dictionary
    return None


def _write_names(
    buf: bytearray, count: int, names: Iterable[str], dictionary: dict[str, int] | None
) -> None:
    _pad_to(buf, 4)
    if dictionary is None:
        _write_offset_fields(buf, count, (name.encode("utf-8") for name in names))
        return
    _write_u32(buf, len(dictionary))
    _write_offset_fields(buf, len(dictionary), (name.encode("utf-8") for name in dictionary))
    _pad_to(buf, 4)
    for name in names:
        _write_u32(buf, dictionary[name])


def _enum_rows(rows: Iterable[_Row]) -> Sequence[_Row]:
    """Keep sequences in place and only buffer single-pass inputs."""
    return rows if isinstance(rows, Sequence) else tuple(rows)


def _enum_value_to_marker(value: EnumValue) -> aos.EnumMarker:
    if isinstance(value, EnumName):
        return ("name", value.value)
    if isinstance(value, EnumCode):
        return ("code", int(value.value))
    if isinstance(value, str):
        return ("name", value)
    if isinstance(value, int):
        return ("code", value)
    if isinstance(value, tuple) and len(value) == 2:
        tag, inner = value
        if tag == "name":
            return ("name", str(inner))
        if tag == "code":
            return ("code", int(inner))
    raise TypeError(f"Unsupported enum value representation: {value!r}")


def _marker_to_enum_value(marker: aos.EnumMarker) -> EnumName | EnumCode:
    tag, value = marker
    if tag == "name":
        return EnumName(str(value))
    if tag == "code":
        return EnumCode(int(value))
    raise ValueError(f"Invalid enum marker tag {tag!r}")


def _zigzag_encode(value: int) -> int:
    return ((value << 1) ^ (value >> 63)) & 0xFFFFFFFFFFFFFFFF


def _zigzag_decode(value: int) -> int:
    return (value >> 1) ^ -(value & 1)


def _varint_len(value: int) -> int:
    return max(1, (value.bit_length() + 6) // 7)


def _write_u32(buf: bytearray, value: int) -> None:
    buf.extend(int(value).to_bytes(4, "little", signed=False))


def _pad_to(buf: bytearray, align: int, *, base: int = 0) -> None:
    mis = (len(buf) - base) % align
    if mis:
        buf.extend(b"\x00" * (align - mis))


__all__ = [
    "EnumCode",
    "EnumName",
    "decode_ncb_u64_bytes_bool",
    "decode_ncb_u64_enum_bool",
    "decode_ncb_u64_optstr_bool",
    "decode_ncb_u64_optu32_bool",
    "decode_ncb_u64_str_bool",
    "decode_rows_u64_bytes_bool_adaptive",
    "decode_rows_u64_enum_bool_adaptive",
    "decode_rows_u64_optstr_bool_adaptive",
    "decode_rows_u64_optu32_bool_adaptive",
    "decode_rows_u64_str_bool_adaptive",
    "encode_ncb_u64_bytes_bool",
    "encode_ncb_u64_enum_bool",
    "encode_ncb_u64_optstr_bool",
    "encode_ncb_u64_optu32_bool",
    "encode_ncb_u64_str_bool",
    "encode_rows_u64_bytes_bool_adaptive",
    "encode_rows_u64_enum_bool_adaptive",
    "encode_rows_u64_optstr_bool_adaptive",
    "encode_rows_u64_optu32_bool_adaptive",
    "encode_rows_u64_str_bool_adaptive",
]
