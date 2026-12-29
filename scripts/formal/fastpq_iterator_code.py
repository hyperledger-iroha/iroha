#!/usr/bin/env python3
"""Check the arm64 definitions of the three iterator and slice operations.

Read members of the Rust 1.99.1 development libraries by full symbol.
Link a separate provider for the two external names used by the FASTPQ
capture and the inner slice step. No provider code is loaded or executed.
"""

from __future__ import annotations

import argparse
from pathlib import Path
import struct
import subprocess
import tempfile

import fastpq_bundle_load as bundle
import fastpq_link as link
import fastpq_native as native

TARGET = bundle.TARGET.with_name("FastpqIteratorImage.lean")
INNER = "__RNvXs2J_NtNtCs3bJEMBXHbwl_4core5slice4iterINtB6_4IterINtNtCs8Hh7wWMBHrQ_5alloc3vec3VechEENtNtNtNtBa_4iter6traits8iterator8Iterator4nextCs2jGxQmq4UoL_12aho_corasick"
PANIC = "__RNvNtNtCs3bJEMBXHbwl_4core9panicking11panic_const24panic_const_add_overflow"
NAMES = (INNER, bundle.LABELS[0x3BD558], bundle.LABELS[0x3BD0C0])
WINDOWS = (("slice", 868, 1456, 26), ("next", 1528, 1560, 42), ("deref", 5660, 1728, 4))
RELOCS = ((6080, 1692, 0x2D000024), (6088, 1688, 0x4C000001),
          (6096, 1684, 0x3D000001), (6104, 1544, 0x2D00002B))


def members(path: Path, wanted: tuple[str, ...]) -> list[bytes]:
    """Reject a missing or multiply defined symbol even in different objects."""
    names = subprocess.check_output(["ar", "-t", str(path)], text=True).splitlines()
    if len(names) != len(set(names)):
        raise ValueError("duplicate archive member")
    result = {}
    for name in names:
        if not name.endswith(".o"):
            continue
        obj = subprocess.check_output(["ar", "-p", str(path), name])
        if not any(s.encode() in obj for s in wanted):
            continue
        _, symbols, _ = native.text_section(obj)
        for symbol in wanted:
            if symbol in symbols:
                if symbol in result:
                    raise ValueError("duplicate provider definition")
                result[symbol] = obj
    if len(result) != len(wanted):
        raise ValueError("missing provider definition")
    return [result[s] for s in wanted]


def build(objects: list[bytes], directory: Path) -> bytes:
    """Retain all three functions as exports at deterministic file offsets."""
    out = directory / "providers"
    command = ["xcrun", "ld", "-arch", "arm64", "-bundle", "-undefined", "dynamic_lookup",
               "-platform_version", "macos", "14.0", "14.0", "-no_uuid", "-no_adhoc_codesign",
               "-dead_strip", "-no_fixup_chains", "-o", str(out)]
    for i, (obj, name) in enumerate(zip(objects, NAMES, strict=True)):
        path = directory / str(i)
        path.write_bytes(obj)
        command += ["-exported_symbol", name, str(path)]
    sdk = subprocess.check_output(["xcrun", "--show-sdk-path"], text=True).strip()
    subprocess.run([*command, "-syslibroot", sdk, "-lSystem"], check=True)
    return out.read_bytes()


def capture(objects: list[bytes], linked: bytes) -> str:
    """Check every text byte, both BL targets, and the two panic-location fixups."""
    live = link.linked(linked)
    if (live.base != 1456 or len(live.text) != 288 or live.stubs != {PANIC: 1744} or
            struct.unpack_from("<QQI", linked, 136) != (1456, 288, 1456) or
            struct.unpack_from("<QQI", linked, 688) != (16384, 24, 16384) or
            linked[656:672].rstrip(b"\0") != b"__const"):
        raise ValueError("unexpected provider sections")
    lines = []
    for obj, name, (label, base, pc, count) in zip(objects, NAMES, WINDOWS, strict=True):
        code, symbols, calls = native.text_section(obj)
        end = min([x for x in symbols.values() if x > base] + [len(code)])
        if symbols.get(name) != base or live.target(name) != pc or end != base + 4 * count:
            raise ValueError("provider symbol or extent mismatch")
        off, size = struct.unpack_from("<II", obj, 160)
        rows = tuple((off+8*j, at, flags) for j, (at, flags) in enumerate(
            struct.iter_unpack("<II", link.region(obj, off, 8*size)))
            if base-7 <= at < end and (at >= base or at+2**((flags >> 25) & 3) > base))
        if rows != (RELOCS if label == "next" else ()):
            raise ValueError("unexpected provider relocation")
        words = list(struct.unpack_from(f"<{count}I", code, base))
        final = list(struct.unpack_from(f"<{count}I", live.text, pc-live.base))
        patched = words.copy()
        if label == "next":
            if (calls.get(base+16) != INNER or calls.get(base+164) != PANIC or
                    words[4] != 0x94000000 or words[39:] != [0x90000000, 0x91000000, 0x94000000]):
                raise ValueError("wrong branch or page relocation source")
            # Both PAGE relocations refer to the same local panic site.
            loc = struct.unpack_from("<I", obj, 20)[0]
            cursor = 32
            while cursor < 32 + loc:
                cmd, n = struct.unpack_from("<II", obj, cursor)
                if cmd == 2:
                    table, _, strings, _ = struct.unpack_from("<4I", obj, cursor+8)
                    tag, ty, sec, _, target = struct.unpack_from("<IBBHQ", obj, table+16)
                    key = obj[strings+tag:obj.index(b"\0", strings+tag)]
                    if (ty, sec, target, key) != (14, 3, 3224, b"l_anon.5622217134a49713548a5e8594062582.1"):
                        raise ValueError("wrong panic location")
                    break
                cursor += n
            else:
                raise ValueError("missing location symbol")
            patched[4] |= ((live.target(INNER)-pc-16)//4) % (1 << 26)
            patched[39] |= (16384 // 16384) << 5
            patched[41] |= (live.target(PANIC)-pc-164)//4
        if final != patched:
            raise ValueError(f"changed provider code at {label}")
        for suffix, xs in [("Object", words), ("Text", final)]:
            lines.append(f"def {label}{suffix} : List Nat := [" + ",".join(map(hex, xs)) + "]")
    return "\n".join(lines)


def check(objects: list[bytes], linked: bytes, source: str) -> None:
    """Require the exact quoted code and symbol identities used by Lean."""
    text = capture(objects, linked)
    if source.count(text) != 1 or any(source.count(f'"{s}"') != 1 for s in (*NAMES, PANIC)):
        raise ValueError("stale Lean provider image")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", required=True)
    parser.add_argument("aho", type=Path)
    parser.add_argument("bigint", type=Path)
    args = parser.parse_args()
    objects = members(args.aho, NAMES[:2]) + members(args.bigint, NAMES[2:])
    with tempfile.TemporaryDirectory() as directory:
        check(objects, build(objects, Path(directory)), TARGET.read_text())
    print("Matched three Rust definitions, 72 arm64 words and four relocations.")


if __name__ == "__main__":
    main()
