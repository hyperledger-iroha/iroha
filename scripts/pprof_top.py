#!/usr/bin/env python3
"""
Minimal pprof (profile.proto) decoder to extract flat/cumulative hotspots.

Run with Python 3.11+ and a plain or gzipped pprof-rs CPU profile. Only the
standard library is needed. No environment variables are required. The command
reads the supplied file and prints its report to stdout.
"""

from __future__ import annotations

import argparse
import gzip
import sys
from collections import Counter
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path


class ProtoError(RuntimeError):
    pass


def read_varint(buf: bytes, off: int) -> tuple[int, int]:
    """Return (value, new_off)."""
    shift = 0
    value = 0
    while True:
        if off >= len(buf):
            raise ProtoError("unexpected EOF while reading varint")
        b = buf[off]
        off += 1
        value |= (b & 0x7F) << shift
        if (b & 0x80) == 0:
            return value, off
        shift += 7
        if shift > 70:
            raise ProtoError("varint too long")


def _fields(buf: bytes) -> Iterator[tuple[int, int | bytes]]:
    """Yield varints and length-delimited fields, skipping unused fixed-width data."""
    off = 0
    while off < len(buf):
        key, off = read_varint(buf, off)
        field, wire = key >> 3, key & 7
        if field == 0:
            raise ProtoError("invalid field number 0")
        if wire == 0:
            value, off = read_varint(buf, off)
            yield field, value
        elif wire == 2:
            size, off = read_varint(buf, off)
            end = off + size
            if end > len(buf):
                raise ProtoError("unexpected EOF while reading length-delimited field")
            yield field, buf[off:end]
            off = end
        elif wire in (1, 5):
            width = 8 if wire == 1 else 4
            off += width
            if off > len(buf):
                raise ProtoError(f"unexpected EOF while skipping {8 * width}-bit field")
        else:
            raise ProtoError(f"unsupported wire type: {wire}")


def _scalar_fields(buf: bytes) -> dict[int, int]:
    """Singular numeric fields take the last varint for each field number."""
    return {field: value for field, value in _fields(buf) if isinstance(value, int)}


def _packed_varints(payload: bytes) -> Iterator[int]:
    off = 0
    while off < len(payload):
        value, off = read_varint(payload, off)
        yield value


@dataclass
class ValueType:
    type_str_idx: int
    unit_str_idx: int


@dataclass
class Function:
    id: int
    name_str_idx: int


@dataclass
class Line:
    function_id: int


@dataclass
class Location:
    id: int
    lines: list[Line]


@dataclass
class Sample:
    location_ids: list[int]
    values: list[int]


@dataclass
class Profile:
    sample_types: list[ValueType]
    samples: list[Sample]
    locations: dict[int, Location]
    functions: dict[int, Function]
    strings: list[str]


def parse_value_type(buf: bytes) -> ValueType:
    fields = _scalar_fields(buf)
    return ValueType(type_str_idx=fields.get(1, 0), unit_str_idx=fields.get(2, 0))


def parse_function(buf: bytes) -> Function:
    fields = _scalar_fields(buf)
    return Function(id=fields.get(1, 0), name_str_idx=fields.get(2, 0))


def parse_line(buf: bytes) -> Line:
    return Line(function_id=_scalar_fields(buf).get(1, 0))


def parse_location(buf: bytes) -> Location:
    location = Location(id=0, lines=[])
    for field, value in _fields(buf):
        if field == 1 and isinstance(value, int):
            location.id = value
        elif field == 4 and isinstance(value, bytes):
            location.lines.append(parse_line(value))
    return location


def parse_sample(buf: bytes) -> Sample:
    sample = Sample(location_ids=[], values=[])
    for field, payload in _fields(buf):
        if not isinstance(payload, bytes):
            continue
        if field == 1:
            sample.location_ids.extend(_packed_varints(payload))
        elif field == 2:
            # CPU profiles use non-negative int64 values, encoded as plain varints.
            sample.values.extend(_packed_varints(payload))
    return sample


def parse_profile(buf: bytes) -> Profile:
    profile = Profile(sample_types=[], samples=[], locations={}, functions={}, strings=[])
    for field, payload in _fields(buf):
        if not isinstance(payload, bytes):
            continue
        if field == 1:
            profile.sample_types.append(parse_value_type(payload))
        elif field == 2:
            profile.samples.append(parse_sample(payload))
        elif field == 4:
            loc = parse_location(payload)
            if loc.id:
                profile.locations[loc.id] = loc
        elif field == 5:
            fn = parse_function(payload)
            if fn.id:
                profile.functions[fn.id] = fn
        elif field == 6:
            profile.strings.append(payload.decode("utf-8", errors="replace"))
    if not profile.strings:
        profile.strings.append("")
    return profile


def _sample_labels(profile: Profile, index: int) -> tuple[str, str]:
    sample_type = profile.sample_types[index]
    strings = profile.strings
    typ = sample_type.type_str_idx
    unit = sample_type.unit_str_idx
    return strings[typ] if typ < len(strings) else "", strings[unit] if unit < len(strings) else ""


def choose_value_index(profile: Profile) -> int:
    # Prefer a time-based sample type if present.
    for index in range(len(profile.sample_types)):
        typ, unit = _sample_labels(profile, index)
        if "cpu" in typ.lower() or "time" in typ.lower():
            return index
        if unit.lower() in ("nanoseconds", "ns", "microseconds", "us", "milliseconds", "ms", "seconds", "s"):
            return index
    return 0


def function_name(profile: Profile, fn_id: int) -> str:
    fn = profile.functions.get(fn_id)
    if fn is None:
        return f"<fn:{fn_id}>"
    idx = fn.name_str_idx
    if 0 <= idx < len(profile.strings):
        return profile.strings[idx]
    return f"<fn:{fn_id}>"


@dataclass
class Hotspots:
    value_index: int
    total: int
    flat: list[tuple[str, int]]
    cumulative: list[tuple[str, int]]


def compute_hotspots(profile: Profile, top_n: int) -> Hotspots:
    """Count each positive sample once overall and once per function in its stack."""
    value_index = choose_value_index(profile)
    flat: Counter[int] = Counter()
    cumulative: Counter[int] = Counter()
    total = 0

    for sample in profile.samples:
        if value_index >= len(sample.values):
            continue
        value = sample.values[value_index]
        if value <= 0:
            continue
        total += value

        seen: set[int] = set()
        for depth, loc_id in enumerate(sample.location_ids):
            location = profile.locations.get(loc_id)
            if not location or not location.lines:
                continue
            # Only the first line at the first location counts as a leaf.
            if depth == 0:
                flat[location.lines[0].function_id] += value
            for line in location.lines:
                fid = line.function_id
                if fid and fid not in seen:
                    cumulative[fid] += value
                    seen.add(fid)

    def ranked(counts: Counter[int]) -> list[tuple[str, int]]:
        return [(function_name(profile, fid), value) for fid, value in counts.most_common()[:top_n]]

    return Hotspots(value_index, total, ranked(flat), ranked(cumulative))


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description="Extract top pprof hotspots from a pprof profile.pb")
    ap.add_argument("profile", type=Path, help="Path to pprof profile (protobuf; .gz supported)")
    ap.add_argument("--top", type=int, default=20)
    args = ap.parse_args(argv)

    data = args.profile.read_bytes()
    if data.startswith(b"\x1f\x8b"):
        data = gzip.decompress(data)
    profile = parse_profile(data)

    report = compute_hotspots(profile, args.top)
    if profile.sample_types:
        typ, unit = _sample_labels(profile, report.value_index)
        print(f"Value: idx={report.value_index} type={typ!r} unit={unit!r}")
    else:
        print(f"Value: idx={report.value_index}")
    print(f"Total: {report.total} ({report.total/1e9:.3f}s)")

    for label, rows in (("flat", report.flat), ("cumulative", report.cumulative)):
        print(f"\nTop {args.top} {label}")
        for name, value in rows:
            pct = 100.0 * value / report.total
            print(f"{value:>12}  {pct:6.2f}%  {name}")

    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
