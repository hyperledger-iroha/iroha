#!/usr/bin/env python3
"""Compare the Core arm64 permit object files, linked instructions and Lean.

--check replays the retained sparse capture. Add --target-dir DIR for the
exact Core Cargo build. This checks the full files' SHA-256 digests, their
Mach-O records and all instructions of the three retained functions. The
test executable and both incremental objects are private build artifacts.
"""

from __future__ import annotations

import argparse
from ast import literal_eval
from dataclasses import dataclass
import hashlib
from mmap import ACCESS_READ, mmap
from pathlib import Path
import re
import struct

TOOLS = Path(__file__).resolve().parents[2] / "formal/lean/tools"
LINK = TOOLS / "FastpqPermitNativeLink.lean"
LOAD = TOOLS / "FastpqPermitNativeLoad.lean"
SOURCE = b"crates/iroha_core/src/state/fastpq_quantity_write_plan.rs"
FILES = {
    "2eu4b1rk1jnjc1ol2x49vuj60.o": "fff5c9f86c9f2cef2238be21f495acb48ad087cf4a6886afe314a068d2fa4bb0",
    "7i0cq50ve01wbeohyi9kn88u7.o": "71e4c7bb5425fad587fb9b71bf85b8a27a3b155cd6bb97616b1c6c549f8b72bd",
    "iroha_core-447cce8495c5c5ff": "7af9afc17205abe90f657ffcbb1b2eb3e5fda77c9df2d665b792daee9207e020",
}
SPARSE = "bd2d26e96e2818e68cf0061885092e9367461dbe7e6cc3085247d493b5cebf67"
CORE = "Cs3bJEMBXHbwl_4core"
PLAN = "NtNtCse5jIApup2Dl_10iroha_core5state26fastpq_quantity_write_plan"
Q = "NtNtCs4Q8Swo20lIO_16iroha_primitives7numeric8Quantity"
APPLY = f"__RNvMs_{PLAN}INtB4_19QuantityWritePermitNtB4_16QuantityWriteKey{Q}E7appliedB8_"
GLUE = f"__RINvNt{CORE}3ptr9drop_glueINt{PLAN}19QuantityWritePermitNtBE_16QuantityWriteKey{Q}EEBI_"
DROP = f"__RNvXs0_{PLAN}INtB5_19QuantityWritePermitNtB5_16QuantityWriteKey{Q}ENtNtNt{CORE}3ops4drop4Drop4dropB9_"
PANIC = f"__RNvNtNt{CORE}9panicking11panic_const24panic_const_add_overflow"
CLEAN = f"__RNvNt{CORE}9panicking16panic_in_cleanup"
RESUME = "__Unwind_Resume"
SITE = "l_anon.4ad2f9739fa71c67ebd38c680151e520.963"
# Body, object nlist index, linked nlist index, exact symbol, words.
BODIES = (
    ("apply", 4866, 137292, APPLY, 36),
    ("glue", 165200, 1054622, GLUE, 5),
    ("destroy", 61257, 1116085, DROP, 12),
)
# Relocation symbol, first island and its three successors, destination and final index.
ROUTES = (
    (7089, PANIC, (888992, 1944559, 2551893, 2649892), 0x125AD8DC4, 4028363),
    (8066, RESUME, (889020, 1944629, 2551975, 2649976), 0x125AD9138, 4328130),
    (7064, CLEAN, (888975, 1944541, 2551875, 2649873), 0x125AD8A20, 4026534),
)


def require(test: bool, reason: str) -> None:
    if not test:
        raise ValueError(reason)


@dataclass(frozen=True)
class Capture:
    source: dict[str, int]
    entry: dict[str, int]
    original: dict[str, list[int]]
    linked: dict[str, list[int]]
    records: dict[str, list[tuple[int, int]]]
    islands: list[tuple[int, int]]
    command: bytes
    location: int

    def sparse(self) -> bytes:
        """Record all retained words in little-endian order independently of whitespace."""
        raw = bytearray(self.command)
        raw.extend(struct.pack("<Q", self.location))
        for b, _, _, _, n in BODIES:
            raw.extend(struct.pack("<QQ", self.source[b], self.entry[b]))
            for words in self.original[b], self.linked[b]:
                require(len(words) == n, f"{b} extent")
                raw.extend(struct.pack(f"<{n}I", *words))
            raw.extend(struct.pack("<I", len(self.records[b])))
            for pc, flags in self.records[b]:
                raw.extend(struct.pack("<II", pc, flags))
        for pc, word in self.islands:
            raw.extend(struct.pack("<QI", pc, word))
        return bytes(raw)


def capture(link: str, load: str) -> Capture:
    """Read literal tables only. Reject partial, duplicate and out-of-order definitions."""
    def expression(text, name):
        matches = re.findall(rf"^def {name} [^\n]*?(?::=|\n +(?=\|))\s*(.+?)(?=\n\n)", text, re.M | re.S)
        require(len(matches) == 1, f"expected a single {name} declaration")
        return matches[0]

    def rows(name):
        parts = re.split(r"\| \.(\w+) => ", expression(link, name))
        require(parts[0] == "" and parts[1::2] == [b[0] for b in BODIES], f"wrong {name} arms")
        return dict(zip(parts[1::2], (literal_eval(part.strip()) for part in parts[2::2]), strict=True))

    locs = re.findall(r"^def location := (0x[0-9a-f]+)$", link, re.M)
    require(len(locs) == 1, "expected one location")
    return Capture(rows("source"), rows("entry"), rows("object"), rows("linked"), rows("records"),
                   literal_eval(expression(link, "islands")), bytes(literal_eval(expression(load, "command"))),
                   int(locs[0], 16))


def check(data: Capture) -> None:
    """Recompute all BRANCH26, PAGE21 and PAGEOFF12 patches and island landings."""
    require(len(data.islands) == 12, "wrong island count")
    targets = {5886: data.entry["glue"], 61257: data.entry["destroy"]}
    for j, (index, _, _, final, _) in enumerate(ROUTES):
        chain = data.islands[j * 4:j * 4 + 4]
        targets[index] = chain[0][0]
        for (pc, word), dest in zip(chain, [p for p, _ in chain[1:]] + [final], strict=True):
            delta = ((word + 2**25) % 2**26 - 2**25) * 4
            require(word >> 26 == 5 and pc + delta == dest, "incorrect island route")
    for b, _, _, _, n in BODIES:
        words = data.original[b].copy()
        require(len(words) == n, f"{b} extent")
        seen = set()
        for pos, flags in data.records[b]:
            off = pos - data.source[b]
            require(0 <= off < 4*n and off % 4 == 0 and off not in seen, f"{b} relocation offset")
            seen.add(off)
            index, kind = flags % 2**24, flags >> 24
            pc = data.entry[b] + off
            i = off // 4
            if kind == 0x2D:
                require(index in targets and words[i] == 0x94000000, f"{b} BRANCH26")
                delta = targets[index] - pc
                require(delta % 4 == 0 and -2**27 <= delta < 2**27, f"{b} branch range")
                words[i] |= (delta // 4) % 2**26
            elif kind == 0x3D and index == 1338:
                pages = data.location // 4096 - pc // 4096
                require(words[i] == 0x90000000 and 0 <= pages < 2**20, "wrong page")
                words[i] |= (pages % 4) << 29 | (pages >> 2) << 5
            elif kind == 0x4C and index == 1338:
                require(words[i] == 0x91000000, "wrong page offset")
                words[i] |= (data.location % 4096) << 10
            else:
                raise ValueError(f"unrecognized {b} relocation")
        require(words == data.linked[b], f"{b} linked words")
    require(hashlib.sha256(data.sparse()).hexdigest() == SPARSE, "changed sparse capture")


class Mach:
    """Bounded reads of the arm64 files used by this comparison."""

    def __init__(self, data, kind):
        self.data = data
        magic, cpu, _, file_type, count, size, _, _ = struct.unpack_from("<8I", data)
        require((magic, cpu, file_type) == (0xFEEDFACF, 0x100000C, kind), "wrong Mach-O type")
        end = 32 + size
        require(end <= len(data), "truncated commands")
        pos = 32
        self.sections = {}
        self.text_command = None
        self.indirect = None
        self.syms = None
        for _ in range(count):
            command, length = struct.unpack_from("<II", data, pos)
            require(length >= 8 and pos + length <= end, "invalid load command size")
            if command == 25:
                require(length >= 72, "truncated segment")
                sections = struct.unpack_from("<I", data, pos+64)[0]
                require(72 + sections * 80 == length, "invalid section count")
                if data[pos+8:pos+24] == b"__TEXT".ljust(16, b"\0"):
                    require(self.text_command is None, "duplicate text segment")
                    self.text_command = data[pos:pos+72]
                for j in range(sections):
                    offset = pos + 72 + 80*j
                    name = data[offset:offset+16].rstrip(b"\0")
                    seg = data[offset+16:offset+32].rstrip(b"\0")
                    require((seg, name) not in self.sections, "duplicate section")
                    self.sections[seg, name] = struct.unpack_from("<QQIIIIIII", data, offset+32)
            elif command == 2:
                require(length == 24 and self.syms is None, "bad symbol command")
                self.syms, self.count, self.strings, self.size = struct.unpack_from("<IIII", data, pos+8)
                require(self.syms + 16*self.count <= len(data) and self.strings+self.size <= len(data),
                        "truncated symbol table")
            elif command == 11:
                require(length == 80 and self.indirect is None, "bad indirect symbols")
                self.indirect, self.nindirect = struct.unpack_from("<II", data, pos+56)
            pos += length
        require(pos == end and self.syms is not None, "incomplete load commands")

    def symbol(self, index, name, address, section=1):
        require(0 <= index < self.count, "invalid symbol index")
        string, ty, sec, _, addr = struct.unpack_from("<IBBHQ", self.data, self.syms+16*index)
        expected = name.encode("ascii") + b"\0"
        start = self.strings + string
        require(string + len(expected) <= self.size and self.data[start:start+len(expected)] == expected,
                f"wrong symbol name at {index}")
        require((ty in (14, 15, 30, 31) if section else ty == 1) and sec == section and addr == address,
                f"wrong symbol definition at {index}")

    def read(self, section, pc, n):
        addr, size, start = self.sections[section][:3]
        require(addr <= pc and pc+n <= addr+size and start+size <= len(self.data), "read outside section")
        offset = start + pc - addr
        return self.data[offset:offset+n]

    def text(self, pc, n):
        return list(struct.unpack(f"<{n}I", self.read((b"__TEXT", b"__text"), pc, n*4)))

    def relocations(self, pc, n):
        base, _, _, _, start, count = self.sections[b"__TEXT", b"__text"][:6]
        require(start+count*8 <= len(self.data), "truncated relocation table")
        out = []
        for offset, flags in struct.iter_unpack("<II", self.data[start:start+count*8]):
            addr = base + offset
            if addr < pc+4*n and pc < addr + (1 << ((flags >> 25) & 3)):
                out.append((addr, flags))
        return out

    def stub(self, pc, expected):
        base, size, _, _, _, _, _, first, stride = self.sections[b"__TEXT", b"__stubs"]
        require(stride == 12 and 0 <= pc-base < size and (pc-base) % stride == 0, "wrong stub")
        slot = first+(pc-base)//stride
        require(self.indirect is not None and slot < self.nindirect, "invalid stub index")
        require(struct.unpack_from("<I", self.data, self.indirect + 4*slot)[0] == expected,
                "incorrect indirect symbol")


def compare(mach: Mach, role: int, data: Capture) -> None:
    for b, old, new, name, n in BODIES:
        if role == 2:
            pc = data.entry[b]
            mach.symbol(new, name, pc)
            require(mach.text(pc, n) == data.linked[b], f"{b} executable text")
        elif role == int(b != "apply"):
            pc = data.source[b]
            mach.symbol(old, name, pc)
            require(mach.text(pc, n) == data.original[b], f"{b} object text")
            require(mach.relocations(pc, n) == data.records[b], f"{b} relocation table")
    if role == 0:
        mach.symbol(5886, GLUE, 0, 0)
        for index, name, *_ in ROUTES:
            mach.symbol(index, name, 0, 0)
        mach.symbol(1338, SITE, 0xE1240, 5)
    if role != 2:
        return
    require(mach.text_command == data.command, "wrong executable mapping")
    for j, (_, name, ids, target, index) in enumerate(ROUTES):
        for k, idx in enumerate(ids):
            pc, word = data.islands[j*4+k]
            mach.symbol(idx, name + ".island" + (str(k+1) if k else ""), pc)
            require(mach.text(pc, 1) == [word], "wrong island word")
        if name == RESUME:
            mach.symbol(index, name, 0, 0)
            mach.stub(target, index)
        else:
            mach.symbol(index, name, target)
    record = mach.read((b"__DATA_CONST", b"__const"), data.location, 24)
    filename, length, line, column = struct.unpack("<QQII", record)
    require((length, line, column) == (len(SOURCE), 168, 9), "overflow check location")
    require(mach.read((b"__TEXT", b"__cstring"), filename, length) == SOURCE, "overflow source path")


def verify(target: Path, data: Capture) -> None:
    for role, (name, digest) in enumerate(FILES.items()):
        if role == 2:
            path = target / "debug" / "deps" / name
        else:
            hits = list((target/"debug"/"incremental").glob("iroha_core-*/*/" + name))
            require(len(hits) == 1, f"expected one {name}")
            path = hits[0]
        with path.open("rb") as f, mmap(f.fileno(), 0, access=ACCESS_READ) as blob:
            require(hashlib.sha256(blob).hexdigest() == digest, f"unreviewed {name}")
            compare(Mach(blob, 2 if role == 2 else 1), role, data)
        print(digest, name)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", required=True)
    parser.add_argument("--target-dir", type=Path)
    args = parser.parse_args()
    try:
        data = capture(LINK.read_text(encoding="utf-8"), LOAD.read_text(encoding="utf-8"))
        check(data)
        if args.target_dir is not None:
            verify(args.target_dir, data)
    except (ValueError, KeyError, SyntaxError, OSError, struct.error) as exc:
        parser.error(str(exc))
    scope = "two incremental objects and Core executable" if args.target_dir else "retained capture only"
    print(f"FASTPQ arm64 permit checked ({scope}, 53 function words, 8 relocations, 12 island words)")


if __name__ == "__main__":
    main()
