#!/usr/bin/env python3
"""Check actual arm64 linker output against the reviewed FASTPQ object.

The fixture is an unexecuted Mach-O bundle. Undefined imports are allowed,
but a branch to a stub must have the right indirect symbol. The selected
routines use direct branches or plain arm64 stubs, without branch islands.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from pathlib import Path
import struct
import subprocess
import tempfile

import fastpq_native as native

TARGET = native.TARGET.with_name("LinkImage.lean")


@dataclass
class Linked:
    """Addresses are byte addresses before the loader's common slide."""

    base: int
    text: bytes
    local: dict[str, int]
    stubs: dict[str, int]

    def target(self, symbol: str) -> int:
        """A call must resolve uniquely, including the symbol's full Rust disambiguator."""
        if (symbol in self.local) == (symbol in self.stubs):
            raise ValueError(f"ambiguous or missing target: {symbol}")
        return self.local[symbol] if symbol in self.local else self.stubs[symbol]


def region(data: bytes, start: int, size: int) -> bytes:
    """Require a complete, in-bounds file region."""
    if start < 0 or size < 0 or start + size > len(data):
        raise ValueError("truncated Mach-O region")
    return data[start:start + size]


def linked(data: bytes) -> Linked:
    """Read LC_SYMTAB, LC_DYSYMTAB, the text section and symbol stubs."""
    magic, cpu, _, kind, count, size, _, _ = struct.unpack("<8I", region(data, 0, 32))
    if (magic, cpu, kind) != (0xFEEDFACF, 0x100000C, 8):
        raise ValueError("expected an arm64 Mach-O bundle")
    offset, table, indirect, sections = 32, None, None, {}
    for _ in range(count):
        cmd, length = struct.unpack("<II", region(data, offset, 8))
        if length < 8 or offset + length > 32 + size:
            raise ValueError("invalid load command length")
        load = region(data, offset, length)
        if cmd == 2:
            if table is not None or length != 24:
                raise ValueError("bad symbol table")
            table = struct.unpack_from("<4I", load, 8)
        if cmd == 11:
            if indirect is not None or length != 80:
                raise ValueError("bad dynamic symbol table")
            indirect = struct.unpack_from("<II", load, 56)
        if cmd == 0x19:
            num, = struct.unpack("<I", region(load, 64, 4))
            if length != 72 + 80 * num:
                raise ValueError("bad section count")
            for j in range(num):
                section = region(load, 72 + 80 * j, 80)
                name, segment, addr, n, raw = struct.unpack_from("<16s16sQQI", section)
                key = name.rstrip(b"\0")
                if segment.rstrip(b"\0") != b"__TEXT" or key not in (b"__text", b"__stubs"):
                    continue
                if key in sections or addr % 4 or n % 4:
                    raise ValueError("duplicate or unaligned section")
                flags, first, width = struct.unpack_from("<3I", section, 64)
                sections[key] = addr, region(data, raw, n), flags, first, width
        offset += length
    if offset != 32 + size or not table or not indirect or len(sections) != 2:
        raise ValueError("incomplete linked image")
    base, text, *_ = sections[b"__text"]
    stubs, slots, flags, first, width = sections[b"__stubs"]
    if flags & 255 != 8 or width != 12 or len(slots) % width:
        raise ValueError("unexpected stub layout")
    sym, num, start, length = table
    strings = region(data, start, length)
    names, local, external = [], {}, {}
    for pos in range(num):
        name, ty, _, _, addr = struct.unpack("<IBBHQ", region(data, sym + 16 * pos, 16))
        label = strings[name:strings.index(b"\0", name)].decode("utf-8")
        names.append(label)
        if ty & 0xEE == 14 and base <= addr < base + len(text) and label.startswith("__R"):
            if label in local:
                raise ValueError("duplicate Rust text symbol")
            local[label] = addr
    ref, entries = indirect
    refs = region(data, ref, entries * 4)
    for i in range(len(slots) // width):
        index, = struct.unpack("<I", region(refs, (first+i)*4, 4))
        if index >= num or names[index] in external:
            raise ValueError("bad indirect symbol")
        external[names[index]] = stubs + width*i
    return Linked(base, text, local, external)


def resolve(image: Linked, rows):
    """Compare every noncall and check the signed target of every BL."""
    for owner, symbol, words, calls in rows:
        if symbol not in image.local:
            raise ValueError(f"missing definition for {owner}")
        base = image.local[symbol]
        if base % 4:
            raise ValueError("unaligned definition")
        actual = struct.unpack(f"<{len(words)}I", region(image.text, base-image.base, 4*len(words)))
        labels = {i: (tag, name) for i, tag, name in calls}
        if len(labels) != len(calls) or any(i < 0 or i >= len(words) for i in labels):
            raise ValueError("bad relocation slot")
        destinations = []
        for i, (before, after) in enumerate(zip(words, actual, strict=True)):
            if i not in labels:
                if before != after or after >> 26 == 0x25:
                    raise ValueError(f"unaccounted instruction change at {owner}+{i}")
                continue
            if before != 0x94000000 or after >> 26 != 0x25:
                raise ValueError(f"wrong BL opcode at {owner}+{i}")
            tag, callee = labels[i]
            displacement = ((after & 0x3ffffff) ^ 0x2000000) - 0x2000000
            dest = image.target(callee)
            if base + 4*(i+displacement) != dest:
                raise ValueError(f"wrong branch destination at {owner}+{i}")
            destinations.append((i, tag, callee, dest, callee in image.stubs))
        yield owner, base, list(actual), destinations


def link(obj: bytes, work: Path) -> Path:
    """Run the Apple linker in a private directory without loading the result."""
    work.mkdir(exist_ok=True, parents=True)
    source, target = work / "fastpq.o", work / "fastpq.bundle"
    source.write_bytes(obj)
    sdk = subprocess.check_output(["xcrun", "--sdk", "macosx", "--show-sdk-path"], text=True).strip()
    subprocess.run(["xcrun", "ld", "-arch", "arm64", "-bundle", "-undefined", "dynamic_lookup",
                    "-platform_version", "macos", "14.0", "14.0", "-syslibroot", sdk, "-lSystem",
                    "-o", str(target), str(source)], check=True)
    return target


def render(obj: bytes, data: bytes) -> str:
    """Emit separate linked words, symbol addresses and object relocation identities."""
    import fastpq_codegen as helpers

    primary = list(native.extract(obj))
    library = list(helpers.extract(obj))
    if native.render(primary) != native.TARGET.read_text(encoding="utf-8"):
        raise ValueError("object differs from NativeImage")
    if helpers.render(library) != helpers.TARGET.read_text(encoding="utf-8"):
        raise ValueError("object differs from CodegenImage")
    rows = primary + library
    bundle = linked(data)
    checked = list(resolve(bundle, rows))
    lines = [
        "import Fastpq.Security.CodegenImage", "",
        "/-! Generated by scripts/formal/fastpq_link.py from a Darwin arm64 bundle.",
        "The linker supplies the addresses and words. Fixups come from the object. -/", "",
        "-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(",
        "-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(",
        "-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn verification_payload_bytes(",
        "-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(", "",
        "namespace Fastpq.Security.Link", "open Native", "",
        "inductive Slot where",
        "  | " + " | ".join(name for name, *_ in rows),
        "  deriving DecidableEq, Repr", "",
        "def original : Slot → Image",
    ]
    for name, *_ in rows:
        ns = "Native" if name in native.OWNERS else "Codegen"
        lines.append(f"  | .{name} => {ns}.{name}")
    lines += ["", "def address : Slot → Nat"]
    for name, base, _, _ in checked:
        lines.append(f"  | .{name} => {base}")
    labels = {}
    for _, _, _, calls in rows:
        for _, tag, name in calls:
            if labels.setdefault(name, tag) != tag:
                raise ValueError("conflicting operation tags")
    ids = {sym: i for i, sym in enumerate(sorted(labels))}
    if len({bundle.target(name) for name in labels}) != len(labels):
        raise ValueError("alias in selected destinations")
    slots = {sym: name for name, sym, _, _ in rows}
    lines += ["", "/-- Byte address, unique symbol index, operation tag. -/",
              "def symbols : List (Nat × Nat × Call) := ["]
    entries = []
    for sym, code in ids.items():
        ref = f"address .{slots[sym]}" if sym in slots else str(bundle.target(sym))
        kind = "stub" if sym in bundle.stubs else "text"
        entries.append(f"  -- {kind} {sym}\n  ({ref}, {code}, .{labels[sym]})")
    lines += [",\n".join(entries) + "]", "", "def fixups : Slot → List (Nat × Nat)"]
    for name, _, _, calls in rows:
        items = ", ".join(f"({i},{ids[sym]})" for i, _, sym in calls)
        lines.append(f"  | .{name} => [{items}]")
    lines += ["", "def words : Slot → List Nat"]
    for name, _, code, _ in checked:
        parts = [", ".join(hex(w) for w in code[i:i+6]) for i in range(0,len(code),6)]
        lines.append(f"  | .{name} => [\n    " + ",\n    ".join(parts) + "]")
    lines += ["", "end Fastpq.Security.Link", ""]
    return "\n".join(lines)


def check(obj: bytes, data: bytes, output: Path | None) -> None:
    """Compare both halves of the machine witness before reporting success."""
    result = render(obj, data)
    if output is None:
        if result != TARGET.read_text(encoding="utf-8"):
            raise ValueError("linked words, addresses or symbols differ from the Lean capture")
        print("Matched 16 arm64 routines, 460 words and 37 relocated calls.")
    else:
        output.write_text(result, encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("object", type=Path)
    parser.add_argument("--bundle", type=Path, help="check an existing bundle instead of invoking ld")
    parser.add_argument("--emit", type=Path, help="write a candidate capture for review")
    args = parser.parse_args()
    obj = native.object_bytes(args.object.resolve())
    if args.bundle:
        check(obj, args.bundle.read_bytes(), args.emit)
    else:
        with tempfile.TemporaryDirectory(prefix="q77-link-") as tmp:
            check(obj, link(obj, Path(tmp)).read_bytes(), args.emit)


if __name__ == "__main__":
    main()
