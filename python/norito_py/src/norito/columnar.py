"""Columnar helpers for Norito adaptive layouts (subset of Rust implementation)."""

from __future__ import annotations

from dataclasses import dataclass
from itertools import pairwise
from typing import Callable, Dict, Iterable, List, Optional, Sequence, Tuple, TypeVar, Union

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


EnumValue = Union[EnumName, EnumCode, str, int, Tuple[str, Union[str, int]]]
DESC_U64_DICT_STR_BOOL = 0x93

ADAPTIVE_TAG_AOS = 0x00
ADAPTIVE_TAG_NCB = 0x01


def encode_ncb_u64_str_bool(rows: Sequence[Tuple[int, str, bool]]) -> bytes:
    dictionary = None
    if COMBO_ENABLE_NAME_DICT:
        dictionary = _name_dictionary(name for _, name, _ in rows)
    # The string dictionary descriptor always uses fixed-width IDs.
    if dictionary is not None:
        buf = _start_block(rows, DESC_U64_DICT_STR_BOOL, False)
    else:
        delta = _field_id_delta(rows)
        buf = _start_block(rows, DESC_U64_DELTA_STR_BOOL if delta else DESC_U64_STR_BOOL, delta)
    _write_names(buf, len(rows), (name for _, name, _ in rows), dictionary)
    return _finish_block(buf, rows)


def encode_rows_u64_str_bool_adaptive(rows: Sequence[Tuple[int, str, bool]]) -> bytes:
    return _encode_adaptive(rows, aos.encode_rows_u64_str_bool, encode_ncb_u64_str_bool)


def decode_rows_u64_str_bool_adaptive(payload: bytes) -> List[Tuple[int, str, bool]]:
    return _decode_adaptive(payload, aos.decode_rows_u64_str_bool, decode_ncb_u64_str_bool)


def encode_ncb_u64_optstr_bool(
    rows: Sequence[Tuple[int, Optional[str], bool]],
) -> bytes:
    buf, count = _start_optional_block(rows, DESC_U64_OPTSTR_BOOL, DESC_U64_DELTA_OPTSTR_BOOL)
    fields = (value.encode("utf-8") for _, value, _ in rows if value is not None)
    _write_offset_fields(buf, count, fields)
    return _finish_block(buf, rows)


def encode_rows_u64_optstr_bool_adaptive(
    rows: Sequence[Tuple[int, Optional[str], bool]],
) -> bytes:
    return _encode_adaptive(rows, aos.encode_rows_u64_optstr_bool, encode_ncb_u64_optstr_bool)


def decode_rows_u64_optstr_bool_adaptive(
    payload: bytes,
) -> List[Tuple[int, Optional[str], bool]]:
    return _decode_adaptive(payload, aos.decode_rows_u64_optstr_bool, decode_ncb_u64_optstr_bool)


def decode_ncb_u64_optstr_bool(
    data: bytes,
) -> List[Tuple[int, Optional[str], bool]]:
    if len(data) < 5:
        raise ValueError("NCB optstr payload too short")
    n = int.from_bytes(data[:4], "little")
    desc = data[4]
    if desc not in (DESC_U64_OPTSTR_BOOL, DESC_U64_DELTA_OPTSTR_BOOL):
        raise ValueError(f"Unsupported optstr descriptor 0x{desc:02x}")
    ids, offset = _decode_ids(data, n, desc == DESC_U64_DELTA_OPTSTR_BOOL)
    values, offset = _decode_opt_str_column(data, offset, n)
    flags = _decode_flags(data, offset, n)
    return list(zip(ids, values, flags, strict=True))


def encode_ncb_u64_optu32_bool(
    rows: Sequence[Tuple[int, Optional[int], bool]],
) -> bytes:
    buf, _ = _start_optional_block(rows, DESC_U64_OPTU32_BOOL, DESC_U64_DELTA_OPTU32_BOOL)
    for _, value, _ in rows:
        if value is not None:
            _write_u32(buf, value)
    return _finish_block(buf, rows)


def encode_rows_u64_optu32_bool_adaptive(
    rows: Sequence[Tuple[int, Optional[int], bool]],
) -> bytes:
    return _encode_adaptive(rows, aos.encode_rows_u64_optu32_bool, encode_ncb_u64_optu32_bool)


def decode_rows_u64_optu32_bool_adaptive(
    payload: bytes,
) -> List[Tuple[int, Optional[int], bool]]:
    return _decode_adaptive(payload, aos.decode_rows_u64_optu32_bool, decode_ncb_u64_optu32_bool)


def decode_ncb_u64_optu32_bool(
    data: bytes,
) -> List[Tuple[int, Optional[int], bool]]:
    if len(data) < 5:
        raise ValueError("NCB optu32 payload too short")
    n = int.from_bytes(data[:4], "little")
    desc = data[4]
    if desc not in (DESC_U64_OPTU32_BOOL, DESC_U64_DELTA_OPTU32_BOOL):
        raise ValueError(f"Unsupported optu32 descriptor 0x{desc:02x}")
    ids, offset = _decode_ids(data, n, desc == DESC_U64_DELTA_OPTU32_BOOL)
    values, offset = _decode_opt_u32_column(data, offset, n)
    flags = _decode_flags(data, offset, n)
    return list(zip(ids, values, flags, strict=True))


def encode_ncb_u64_bytes_bool(rows: Sequence[Tuple[int, bytes, bool]]) -> bytes:
    delta = _field_id_delta(rows)
    buf = _start_block(rows, DESC_U64_DELTA_BYTES_BOOL if delta else DESC_U64_BYTES_BOOL, delta)
    _pad_to(buf, 4)
    _write_offset_fields(buf, len(rows), (value for _, value, _ in rows))
    return _finish_block(buf, rows)


def encode_rows_u64_bytes_bool_adaptive(
    rows: Sequence[Tuple[int, bytes, bool]],
) -> bytes:
    return _encode_adaptive(rows, aos.encode_rows_u64_bytes_bool, encode_ncb_u64_bytes_bool)


def decode_rows_u64_bytes_bool_adaptive(
    payload: bytes,
) -> List[Tuple[int, bytes, bool]]:
    return _decode_adaptive(payload, aos.decode_rows_u64_bytes_bool, decode_ncb_u64_bytes_bool)


def decode_ncb_u64_bytes_bool(data: bytes) -> List[Tuple[int, bytes, bool]]:
    if len(data) < 5:
        raise ValueError("NCB bytes payload too short")
    n = int.from_bytes(data[:4], "little")
    desc = data[4]
    if desc not in (DESC_U64_BYTES_BOOL, DESC_U64_DELTA_BYTES_BOOL):
        raise ValueError(f"Unsupported bytes descriptor 0x{desc:02x}")
    ids, offset = _decode_ids(data, n, desc == DESC_U64_DELTA_BYTES_BOOL)
    offset = _align_column(data, offset, 4)
    fields, offset = _decode_offset_fields(data, offset, n, bytes)
    flags = _decode_flags(data, offset, n)
    return list(zip(ids, fields, flags, strict=True))


def encode_ncb_u64_enum_bool(
    rows: Sequence[Tuple[int, EnumValue, bool]],
    *,
    use_delta_ids: Optional[bool] = None,
    use_name_dict: Optional[bool] = None,
    use_code_delta: Optional[bool] = None,
) -> bytes:
    normalised = [_normalise_enum_row(row) for row in rows]
    return _encode_ncb_u64_enum_bool(normalised, use_delta_ids, use_name_dict, use_code_delta)


def encode_rows_u64_enum_bool_adaptive(
    rows: Sequence[Tuple[int, EnumValue, bool]],
) -> bytes:
    normalised = [_normalise_enum_row(row) for row in rows]
    return _encode_adaptive(normalised, aos.encode_rows_u64_enum_bool, _encode_ncb_u64_enum_bool)


def decode_rows_u64_enum_bool_adaptive(
    payload: bytes,
) -> List[Tuple[int, Union[EnumName, EnumCode], bool]]:
    def decode_aos(body: bytes) -> List[Tuple[int, Union[EnumName, EnumCode], bool]]:
        return [
            (row_id, _marker_to_enum_value(marker), flag)
            for row_id, marker, flag in aos.decode_rows_u64_enum_bool(body)
        ]

    return _decode_adaptive(payload, decode_aos, decode_ncb_u64_enum_bool)


def decode_ncb_u64_enum_bool(
    data: bytes,
) -> List[Tuple[int, Union[EnumName, EnumCode], bool]]:
    if len(data) < 5:
        raise ValueError("NCB enum payload too short")
    n = int.from_bytes(data[:4], "little")
    desc = data[4]
    use_delta_ids, use_name_dict, use_code_delta = _parse_enum_descriptor(desc)
    ids, offset = _decode_ids(data, n, use_delta_ids)
    tags = data[offset : offset + n]
    if len(tags) != n:
        raise ValueError("NCB enum payload truncated (tags)")
    offset += n
    name_count = sum(1 for tag in tags if tag == TAG_ENUM_NAME)
    code_count = n - name_count
    names, offset = _decode_names(data, offset, name_count, use_name_dict)
    # The code column is aligned even when every row contains a name.
    offset = _align_column(data, offset, 4)
    codes, offset = _decode_integers(data, offset, code_count, 4, use_code_delta, "codes")
    flags = _decode_flags(data, offset, n)
    rows: List[Tuple[int, Union[EnumName, EnumCode], bool]] = []
    name_idx = 0
    code_idx = 0
    for idx in range(n):
        tag = tags[idx]
        if tag == TAG_ENUM_NAME:
            value = EnumName(names[name_idx])
            name_idx += 1
        elif tag == TAG_ENUM_CODE:
            value = EnumCode(codes[code_idx])
            code_idx += 1
        else:
            raise ValueError(f"invalid enum tag {tag}")
        rows.append((ids[idx], value, flags[idx]))
    return rows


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
    decode_aos: Callable[[bytes], List[_Row]],
    decode_ncb: Callable[[bytes], List[_Row]],
) -> List[_Row]:
    if not payload:
        raise ValueError("adaptive payload is empty")
    tag = payload[0]
    if tag == ADAPTIVE_TAG_AOS:
        return decode_aos(payload[1:])
    if tag == ADAPTIVE_TAG_NCB:
        return decode_ncb(payload[1:])
    raise ValueError(f"unknown adaptive tag {tag}")


def decode_ncb_u64_str_bool(data: bytes) -> List[Tuple[int, str, bool]]:
    if len(data) < 5:
        raise ValueError("NCB payload too short")
    n = int.from_bytes(data[:4], "little")
    desc = data[4]
    if desc not in (DESC_U64_STR_BOOL, DESC_U64_DELTA_STR_BOOL, DESC_U64_DICT_STR_BOOL):
        raise ValueError(f"Unsupported str/bool descriptor 0x{desc:02x}")
    ids, offset = _decode_ids(data, n, desc == DESC_U64_DELTA_STR_BOOL)
    names, offset = _decode_names(data, offset, n, desc == DESC_U64_DICT_STR_BOOL)
    flags = _decode_flags(data, offset, n)
    return list(zip(ids, names, flags, strict=True))


def _align_column(data: bytes, offset: int, align: int, *, base: int = 0) -> int:
    """Consume only zero padding up to the next column boundary."""
    aligned = base + _align(offset - base, align)
    if aligned > len(data) or any(data[offset:aligned]):
        raise ValueError("Invalid NCB column padding")
    return aligned


_Field = TypeVar("_Field", str, bytes)


def _decode_offset_fields(
    data: bytes, offset: int, count: int, decode: Callable[[bytes], _Field]
) -> Tuple[List[_Field], int]:
    """Read each field between adjacent offsets without copying the whole blob."""
    blob_start = offset + 4 * (count + 1)
    if blob_start > len(data):
        raise ValueError("NCB payload truncated (offsets)")
    if int.from_bytes(data[offset : offset + 4], "little") != 0:
        raise ValueError("NCB offsets must start at zero")

    fields = []
    start = blob_start
    for pos in range(offset + 4, blob_start, 4):
        end = blob_start + int.from_bytes(data[pos : pos + 4], "little")
        if end < start or end > len(data):
            raise ValueError("Invalid NCB field offset")
        # Decoding names individually rejects splits inside a UTF-8 character.
        fields.append(decode(data[start:end]))
        start = end
    return fields, start


def _utf8(field: bytes) -> str:
    return field.decode("utf-8")


def _decode_names(
    data: bytes, offset: int, count: int, use_dict: bool
) -> Tuple[List[str], int]:
    offset = _align_column(data, offset, 4)
    if not use_dict:
        return _decode_offset_fields(data, offset, count, _utf8)

    if offset + 4 > len(data):
        raise ValueError("NCB payload truncated (dictionary length)")
    size = int.from_bytes(data[offset : offset + 4], "little")
    dictionary, offset = _decode_offset_fields(data, offset + 4, size, _utf8)
    offset = _align_column(data, offset, 4)
    end = offset + 4 * count
    if end > len(data):
        raise ValueError("NCB payload truncated (dictionary codes)")
    names = []
    for pos in range(offset, end, 4):
        code = int.from_bytes(data[pos : pos + 4], "little")
        if code >= size:
            raise ValueError("Invalid NCB name dictionary code")
        names.append(dictionary[code])
    return names, end


_Rows = Sequence[Tuple[int, object, bool]]


def _use_delta(
    values: Iterable[int], count: int, width: int, force: Optional[bool] = None
) -> bool:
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


def _id_delta(rows: _Rows, force: Optional[bool] = None) -> bool:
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


def _start_block(rows: _Rows, descriptor: int, delta: bool) -> bytearray:
    buf = bytearray()
    _write_u32(buf, len(rows))
    buf.append(descriptor)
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


def _start_optional_block(rows: _Rows, fixed_desc: int, delta_desc: int) -> Tuple[bytearray, int]:
    delta = _id_delta(rows)
    buf = _start_block(rows, delta_desc if delta else fixed_desc, delta)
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
        buf[pos : pos + 4] = (len(buf) - start).to_bytes(4, "little")


def _name_dictionary(
    names: Iterable[str], force: Optional[bool] = None
) -> Optional[Dict[str, int]]:
    if force is False:
        return None
    dictionary: Dict[str, int] = {}
    count = total_len = 0
    for name in names:
        # Insertion order is the wire order. The heuristic counts Unicode characters.
        dictionary.setdefault(name, len(dictionary))
        count += 1
        total_len += len(name)
    if force or (
        count
        and len(dictionary) / count <= COMBO_DICT_RATIO_MAX
        and total_len / count >= COMBO_DICT_AVG_LEN_MIN
    ):
        return dictionary
    return None


def _write_names(
    buf: bytearray, count: int, names: Iterable[str], dictionary: Optional[Dict[str, int]]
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


def _decode_presence(data: bytes, offset: int, n: int) -> Tuple[bytes, int, int]:
    bits = _read_bitmap(data, offset, n, "presence")
    # Optional columns align values relative to their own presence bitset.
    start = _align_column(data, offset + len(bits), 4, base=offset)
    return bits, sum(byte.bit_count() for byte in bits), start


def _decode_opt_str_column(
    data: bytes, offset: int, n: int
) -> Tuple[List[Optional[str]], int]:
    bits, present, offset = _decode_presence(data, offset, n)
    names, offset = _decode_offset_fields(data, offset, present, _utf8)
    values = iter(names)
    return [next(values) if bit else None for bit in _iter_bits(bits, n)], offset


def _decode_opt_u32_column(data: bytes, offset: int, n: int) -> Tuple[List[Optional[int]], int]:
    bits, present, offset = _decode_presence(data, offset, n)
    end = offset + 4 * present
    if end > len(data):
        raise ValueError("NCB optu32 payload truncated (values)")
    values = (int.from_bytes(data[i : i + 4], "little") for i in range(offset, end, 4))
    return [next(values) if bit else None for bit in _iter_bits(bits, n)], end


def _decode_ids(data: bytes, n: int, use_delta: bool) -> Tuple[List[int], int]:
    # The ID column always follows the four-byte count and one-byte descriptor.
    offset = _align_column(data, 5, 8)
    return _decode_integers(data, offset, n, 8, use_delta, "IDs")


def _decode_integers(
    data: bytes, offset: int, count: int, width: int, delta: bool, field: str
) -> Tuple[List[int], int]:
    # A delta column needs a full base and at least one byte per subsequent value.
    minimum = width + (count - 1) if delta and count else width * count
    if minimum > len(data) - offset:
        raise ValueError(f"NCB payload truncated ({field})")
    if not delta or not count:
        end = offset + minimum
        values = [int.from_bytes(data[i : i + width], "little") for i in range(offset, end, width)]
        return values, end

    values = [int.from_bytes(data[offset : offset + width], "little")]
    offset += width
    limit = 1 << (8 * width)
    while len(values) < count:
        encoded, offset = decode_varint(data, offset)
        value = values[-1] + _zigzag_decode(encoded)
        if not 0 <= value < limit:
            raise ValueError(f"NCB {field} delta out of range")
        values.append(value)
    return values, offset


def _read_bitmap(data: bytes, offset: int, n: int, field: str) -> bytes:
    size = (n + 7) // 8
    bits = data[offset : offset + size]
    if len(bits) != size:
        raise ValueError(f"NCB payload truncated ({field} bits)")
    used = n % 8
    if used and bits[-1] >> used:
        raise ValueError(f"Invalid NCB {field} padding")
    return bits


def _decode_flags(data: bytes, offset: int, n: int) -> List[bool]:
    bits = _read_bitmap(data, offset, n, "flag")
    if offset + len(bits) != len(data):
        raise ValueError("Trailing bytes after NCB flags")
    return list(_iter_bits(bits, n))


def _iter_bits(bits: bytes, total: int) -> Iterable[bool]:
    for idx in range(total):
        byte = bits[idx // 8]
        yield ((byte >> (idx % 8)) & 1) == 1


def _normalise_enum_row(
    row: Tuple[int, EnumValue, bool]
) -> Tuple[int, aos.EnumMarker, bool]:
    row_id, value, flag = row
    marker = _enum_value_to_marker(value)
    return int(row_id), marker, bool(flag)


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


def _marker_to_enum_value(marker: aos.EnumMarker) -> Union[EnumName, EnumCode]:
    tag, value = marker
    if tag == "name":
        return EnumName(str(value))
    if tag == "code":
        return EnumCode(int(value))
    raise ValueError(f"Invalid enum marker tag {tag!r}")


def _encode_ncb_u64_enum_bool(
    rows: Sequence[Tuple[int, aos.EnumMarker, bool]],
    use_delta_ids: Optional[bool] = None,
    use_name_dict: Optional[bool] = None,
    use_code_delta: Optional[bool] = None,
) -> bytes:
    names: List[str] = []
    codes: List[int] = []
    for _, (tag, value), _ in rows:
        if tag == "name":
            names.append(str(value))
        elif tag == "code":
            codes.append(int(value))
        else:
            raise ValueError(f"Invalid enum marker tag {tag}")

    dictionary = _name_dictionary(names, use_name_dict)
    id_delta = _id_delta(rows, use_delta_ids)
    code_delta = _use_delta(codes, len(codes), 4, use_code_delta)
    desc = (
        (DESC_U64_ENUM_BOOL_DICT if dictionary is not None else DESC_U64_ENUM_BOOL)
        | (0x02 if id_delta else 0)
        | (0x04 if code_delta else 0)
    )
    buf = _start_block(rows, desc, id_delta)
    buf.extend(TAG_ENUM_NAME if tag == "name" else TAG_ENUM_CODE for _, (tag, _), _ in rows)
    _write_names(buf, len(names), names, dictionary)
    _pad_to(buf, 4)
    _write_integers(buf, codes, 4, code_delta)
    return _finish_block(buf, rows)


def _parse_enum_descriptor(desc: int) -> Tuple[bool, bool, bool]:
    mapping = {
        DESC_U64_ENUM_BOOL: (False, False, False),
        DESC_U64_DELTA_ENUM_BOOL: (True, False, False),
        DESC_U64_ENUM_BOOL_CODEDELTA: (False, False, True),
        DESC_U64_DELTA_ENUM_BOOL_CODEDELTA: (True, False, True),
        DESC_U64_ENUM_BOOL_DICT: (False, True, False),
        DESC_U64_DELTA_ENUM_BOOL_DICT: (True, True, False),
        DESC_U64_ENUM_BOOL_DICT_CODEDELTA: (False, True, True),
        DESC_U64_DELTA_ENUM_BOOL_DICT_CODEDELTA: (True, True, True),
    }
    try:
        return mapping[desc]
    except KeyError as exc:
        raise ValueError(f"Unsupported enum descriptor 0x{desc:02x}") from exc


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


def _align(offset: int, align: int) -> int:
    mis = offset % align
    if mis:
        return offset + (align - mis)
    return offset


__all__ = [
    "EnumName",
    "EnumCode",
    "encode_ncb_u64_str_bool",
    "encode_rows_u64_str_bool_adaptive",
    "decode_rows_u64_str_bool_adaptive",
    "decode_ncb_u64_str_bool",
    "encode_ncb_u64_optstr_bool",
    "encode_rows_u64_optstr_bool_adaptive",
    "decode_rows_u64_optstr_bool_adaptive",
    "decode_ncb_u64_optstr_bool",
    "encode_ncb_u64_optu32_bool",
    "encode_rows_u64_optu32_bool_adaptive",
    "decode_rows_u64_optu32_bool_adaptive",
    "decode_ncb_u64_optu32_bool",
    "encode_ncb_u64_bytes_bool",
    "encode_rows_u64_bytes_bool_adaptive",
    "decode_rows_u64_bytes_bool_adaptive",
    "decode_ncb_u64_bytes_bool",
    "encode_ncb_u64_enum_bool",
    "encode_rows_u64_enum_bool_adaptive",
    "decode_rows_u64_enum_bool_adaptive",
    "decode_ncb_u64_enum_bool",
]
