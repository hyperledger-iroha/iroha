#!/usr/bin/env python3
"""Check the export trie and executable bytes in the arm64 iterator provider.

Read the separate development bundle or rebuild it in a temporary
directory. Neither path installs or executes the provider.
"""
from __future__ import annotations

import argparse
from pathlib import Path
import struct
import tempfile

import fastpq_iterator_code as provider
from fastpq_iterator_link import uleb
from fastpq_link import linked, region

TARGET = provider.TARGET.with_name("FastpqIteratorExports.lean")
SEGMENT = 0x19
INFO = 0x80000022


def exports(blob: bytes) -> dict[str, int]:
    """Read regular address terminals, traversing all edges in the trie."""
    pending = [(0, b"")]
    visited = set()
    result = {}
    while pending:
        start, stem = pending.pop()
        if start in visited or start >= len(blob):
            raise ValueError("invalid provider trie offset")
        visited.add(start)
        size, i = uleb(blob, start)
        if size:
            payload = region(blob, i, size)
            flags, j = uleb(payload, 0)
            value, j = uleb(payload, j)
            if flags or j != size or not stem:
                raise ValueError("invalid regular terminal")
            name = stem.decode("ascii")
            if name in result:
                raise ValueError("duplicate export")
            result[name] = value
            i += size
        if i >= len(blob):
            raise ValueError("missing child count")
        count, i = blob[i], i + 1
        branches = set()
        for _ in range(count):
            end = blob.index(0, i)
            edge = blob[i:end]
            if not edge or edge[0] in branches or not edge.isascii():
                raise ValueError("ambiguous or invalid edge")
            branches.add(edge[0])
            child, i = uleb(blob, end + 1)
            pending.append((child, stem + edge))
    return result


def capture(data: bytes) -> str:
    """Recover all command prefixes, selected sections and complete table."""
    header = region(data, 0, 32)
    magic, arch, _, kind, ncmds, size, _, _ = struct.unpack("<8I", header)
    if (magic, arch, kind) != (0xFEEDFACF, 0x100000C, 8):
        raise ValueError("expected an arm64 Mach-O bundle")
    rows = [(0, header)]
    cursor, end = 32, 32 + size
    text = linkedit = trie = None
    for _ in range(ncmds):
        cmd, length = struct.unpack("<II", region(data, cursor, 8))
        if length < 8 or length % 8 or cursor + length > end:
            raise ValueError("invalid command extent")
        payload = region(data, cursor, length)
        if cmd == SEGMENT:
            name = payload[8:24].rstrip(b"\0")
            segment = region(payload, 0, 72)
            vm, vmsize, off, span = struct.unpack_from("<4Q", segment, 24)
            nsects = struct.unpack_from("<I", segment, 64)[0]
            if length != 72 + nsects * 80 or vm != off or span > vmsize or off + span > len(data):
                raise ValueError("unsupported segment layout")
            rows.append((cursor, segment))
            if name == b"__TEXT":
                if text is not None or off or struct.unpack_from("<I", segment, 60)[0] != 5:
                    raise ValueError("invalid executable mapping")
                section = region(payload, 72, 80)
                rows.append((cursor + 72, section))
                addr, count, pos = struct.unpack_from("<QQI", section, 32)
                if (section[:16].rstrip(b"\0") != b"__text" or section[16:32].rstrip(b"\0") != name
                        or addr != pos or pos < end or pos + count > span):
                    raise ValueError("invalid text section")
                text = pos, count
            if name == b"__LINKEDIT":
                if linkedit is not None or struct.unpack_from("<I", segment, 60)[0] != 1:
                    raise ValueError("invalid link edit mapping")
                linkedit = off, off + span
        elif cmd == INFO:
            if length != 48 or trie is not None:
                raise ValueError("missing or duplicate export metadata")
            rows.append((cursor, payload))
            trie = struct.unpack_from("<II", payload, 40)
        else:
            rows.append((cursor, payload[:8]))
        cursor += length
    if cursor != end or not linkedit or not trie or not text:
        raise ValueError("incomplete provider load commands")
    if not linkedit[0] <= trie[0] < sum(trie) <= linkedit[1]:
        raise ValueError("trie lies outside the read-only segment")
    raw = region(data, *trie)
    expected = {k: p for k, (_, _, p, _) in zip(provider.NAMES, provider.WINDOWS, strict=True)}
    if exports(raw) != expected:
        raise ValueError("unexpected symbol-to-address table")
    image = linked(data)
    if text != (image.base, len(image.text)) or any(image.target(k) != p for k, p in expected.items()):
        raise ValueError("provider symbol table disagrees with exports")
    rows.extend([(text[0], region(data, *text)), (trie[0], raw)])

    def octets(xs: bytes) -> str:
        return "[" + ",".join(map(str, xs)) + "]"

    values = ",\n   ".join(f"({p},{octets(bs)})" for p, bs in rows[:-2])
    return (f"def headers : Records :=\n  [{values}]\n\n"
            f"def textBytes : Bytes := {octets(rows[-2][1])}\n\n"
            f"def trieBytes : Bytes := {octets(rows[-1][1])}\n\n"
            f"def file : Records := headers ++ [({text[0]},textBytes),({trie[0]},trieBytes)]")


def check(data: bytes, source: str) -> None:
    """Require byte agreement with the sparse inputs replayed by Lean."""
    if source.count(capture(data)) != 1:
        raise ValueError("stale Lean export capture")


def rebuild(aho: Path, bigint: Path) -> bytes:
    """Check relocations, the instruction image and export trie on the same build."""
    objects = provider.members(aho, provider.NAMES[:2]) + provider.members(bigint, provider.NAMES[2:])
    with tempfile.TemporaryDirectory() as tmp:
        data = provider.build(objects, Path(tmp))
    provider.check(objects, data, provider.TARGET.read_text())
    return data


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    inputs = parser.add_mutually_exclusive_group(required=True)
    inputs.add_argument("--check", type=Path, metavar="PROVIDER")
    inputs.add_argument("--rlibs", nargs=2, type=Path, metavar=("AHO", "BIGINT"))
    args = parser.parse_args()
    data = args.check.read_bytes() if args.check else rebuild(*args.rlibs)
    check(data, TARGET.read_text())
    print("Matched 12 load commands, 72 code words and all three exports in the 512-byte trie.")


if __name__ == "__main__":
    main()
