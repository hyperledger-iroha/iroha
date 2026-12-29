#!/usr/bin/env python3
"""Verify the 32-byte digest comparison in the pinned arm64e platform library.

--check compares the Lean words, literal and placement to the retained capture.
--llvm also disassembles every word with llvm-mc. On the matching macOS host,
--live checks the provider of this process's memcmp and calls it on test vectors.
The link from a particular Rust executable to that provider is a separate claim.
"""
from __future__ import annotations

import argparse
import ctypes as c
import hashlib
import os
from pathlib import Path
import re
import struct
import subprocess
import sys

from fastpq_dispatch_native import LEAN as NATIVE, require

LEAN = NATIVE.with_name("FastpqDispatchMemcmpWords.lean")
LIBRARY = b"/usr/lib/system/libsystem_platform.dylib"
SYMBOL = b"_platform_memcmp"
UUID = bytes.fromhex("145f116b0c4333ec84b478d556d88b14")
TEXT_START, TEXT_END, ENTRY = 0x920, 0x86C8, 0x1170
TEXT_SHA = "aab7793feb03d2853d53d313a8ab58cf57f378b188630022e3a7d39f50581aae"
WINDOW_SHA = "a04b2f0f798426496eb3810f44e56de60964a7b86424b7d02eb2b60814b44dbd"
# Signed PC-relative offsets in instruction units. The literal is 16 bytes
# before the entry. The branch to word 35 handles lengths less than 16.
TARGETS = {1: 35, 2: 18, 13: 26, 15: 8, 23: 26, 26: -4}

# Apple assembly dialect. Check operands as well as the encoded words.
PAIR = (
    "ldr q0, [x0], #16", "ldr q1, [x1], #16", "cmeq.16b v1, v0, v1",
    "uminv.16b b0, v1", "fmov w3, s0",
)
INSTRUCTIONS = (
    "subs x2, x2, #16", "b.lo #136", "b.eq #64", "add x4, x0, x2",
    "add x5, x1, x2", "nop", "nop", "nop",
    *PAIR, "cbz w3, #52", "subs x2, x2, #16", "b.hi #-28", "mov x0, x4", "mov x1, x5",
    *PAIR, "cbz w3, #12", "eor x0, x0, x0", "ret",
    "ldr q0, #-120", "orr.16b v1, v1, v0", "uminv.16b b1, v1", "fmov w3, s1",
    "sub x3, x3, #16", "ldrb w0, [x0, x3]", "ldrb w1, [x1, x3]", "sub x0, x0, x1", "ret",
)


def check(source: str) -> bytes:
    """Read the complete Lean data block, rejecting missing or extra declarations."""
    namespace = r"Fastpq\.Security\.DispatchMemcmpWords"
    natural = r"(0x[0-9a-f]+|[0-9]+)"
    values = r"\[([0-9a-fx,\s]+)\]"
    block = re.fullmatch(
        rf"namespace {namespace}\s+"
        rf"def textStart : Nat := {natural}\s+def textEnd : Nat := {natural}\s+"
        rf"def offset : Nat := {natural}\s+def literal : List Nat :=\s*{values}\s+"
        rf"def code : List Nat :=\s*{values}\s+end {namespace}\s*",
        source[source.find("namespace "):],
    )
    require(block is not None, "unexpected Lean memcmp declarations")
    start, end, pc = (int(block[i], 0) for i in (1, 2, 3))
    require((start, end, pc) == (TEXT_START, TEXT_END, ENTRY), "Lean entry or text bounds differ")
    literal = bytes(int(x, 0) for x in block[4].split(","))
    words = [int(x, 0) for x in block[5].split(",")]
    require(literal == bytes(range(16)), "Lean index literal differs")
    require(len(words) == 35 and all(w < 2**32 for w in words), "expected 35 Lean arm64 words")
    for index, expected in TARGETS.items():
        imm = words[index] >> 5 & 0x7FFFF
        displacement = (imm ^ 0x40000) - 0x40000
        require(index + displacement == expected, f"Lean PC-relative target differs at {index}")
    data = literal + struct.pack("<35I", *words)
    require(start <= pc - 16 and pc + 4 * len(words) <= end, "memcmp outside executable text")
    require(hashlib.sha256(data).hexdigest() == WINDOW_SHA, "Lean memcmp word mismatch")
    return data


def disassemble(data: bytes, tool: str) -> None:
    """Require a one-to-one match between LLVM's listing and the captured instructions."""
    raw = data[16:]
    rows = [" ".join(hex(b) for b in raw[i:i+4]) for i in range(0, len(raw), 4)]
    proc = subprocess.run([tool, "--disassemble", "--triple=arm64-apple-darwin", "--show-encoding"],
                          text=True, input="\n".join(rows) + "\n", capture_output=True, check=True)
    lines = proc.stdout.splitlines()
    require(not proc.stderr and len(lines) == len(rows) == 35, "incomplete LLVM disassembly")
    for i, (line, expected) in enumerate(zip(lines, INSTRUCTIONS, strict=True)):
        match = re.fullmatch(r"\s*(.*?)\s*;\s*encoding:\s*\[(.*)\]\s*", line)
        require(match is not None, f"missing LLVM encoding at {i}")
        encoded = bytes(int(b, 0) for b in match[2].split(","))
        require(encoded == raw[i*4:i*4+4], f"LLVM encoding differs at {i}")
        operation = " ".join(match[1].split())
        require(operation == expected, f"LLVM operands differ at {i}: {operation}")
        print(f"{ENTRY+4*i:#06x} {int.from_bytes(encoded, 'little'):08x} {operation}")
    print("LLVM matched all 35 instructions including five branches, the literal load and both returns.")


class DlInfo(c.Structure):
    """Darwin dladdr result."""
    _fields_ = [("path", c.c_char_p), ("base", c.c_void_p),
                ("name", c.c_char_p), ("address", c.c_void_p)]


def check_image(image: bytes) -> None:
    """Check the Mach-O header and load commands before reading any code."""
    require(len(image) == TEXT_START, "short platform header")
    magic, cpu, sub, kind, count, size, _, _ = struct.unpack_from("<8I", image)
    require((magic, cpu, sub, kind) == (0xFEEDFACF, 0x100000C, 0x80000002, 6),
            "expected an arm64e Mach-O dylib")
    pos, limit = 32, 32 + size
    require(limit <= TEXT_START, "load commands overlap text")
    found = []
    for _ in range(count):
        require(pos + 8 <= limit, "short load command header")
        cmd, n = struct.unpack_from("<II", image, pos)
        require(8 <= n <= limit - pos and n % 8 == 0, "invalid load command size")
        if cmd == 0x1B:
            require(n == 24 and image[pos+8:pos+n] == UUID, "different platform UUID")
        elif cmd == 0xD:
            require(n >= 24 and struct.unpack_from("<I", image, pos+8)[0] == 24
                    and image[pos+24:pos+n].rstrip(b"\0") == LIBRARY, "wrong install name")
        elif cmd == 0x19:
            require(n >= 72, "short segment command")
            name, vm, span, off, length, _, prot, sections, _ = struct.unpack_from(
                "<16s4Q4I", image, pos+8)
            require(n == 72 + 80 * sections, "bad section count")
            if name.rstrip(b"\0") == b"__TEXT":
                require(prot == 5 and TEXT_END <= length <= span, "wrong text protections or size")
                for i in range(sections):
                    sec, owner, addr, extent, start = struct.unpack_from(
                        "<16s16sQQI", image, pos+72+80*i)
                    if sec.rstrip(b"\0") == b"__text":
                        require(owner == name and addr - vm == start - off == TEXT_START
                                and addr + extent - vm == TEXT_END, "wrong __text range")
                        found.append("text")
        if cmd in (0x1B, 0xD):
            found.append(cmd)
        pos += n
    require(pos == limit and len(found) == 3 and set(found) == {"text", 0x1B, 0xD},
            "missing or duplicate image identity or __text")

def check_text(text: bytes, window: bytes) -> None:
    """Match both the compared span and its containing section."""
    start = ENTRY - TEXT_START - 16
    require(text[start:start+156] == window, "loaded memcmp bytes differ")
    require(hashlib.sha256(text).hexdigest() == TEXT_SHA, "loaded __text differs")


def binding(address: int, info: DlInfo) -> None:
    """Reject a substituted provider, an interior address or an unexpected symbol."""
    require(info.path == LIBRARY and info.name == SYMBOL, "wrong memcmp provider")
    require(info.base and info.address == address and address - info.base == ENTRY,
            "wrong memcmp entry")


def calls(compare) -> None:
    """Check all pairs of input alignments and both signs at every first mismatch."""
    storage = (c.c_ubyte * 160)()
    base = c.addressof(storage)
    start = 16 + (-base % 16)
    seed = bytes((x * 73 + 19) % 256 for x in range(32))
    count = 0
    for a in range(16):
        for b in range(16):
            left, right = start + a, start + 64 + b
            storage[left:left+32] = storage[right:right+32] = seed
            saved = bytes(storage)
            require(compare(base+left, base+right, 32) == 0 and bytes(storage) == saved,
                    "memcmp failed on equal inputs")
            count += 1
            for index in range(31, -1, -1):
                # The next mismatch has the opposite sign, even across the vector boundary.
                lo, hi = (0, 255) if index % 2 else (255, 0)
                storage[left+index], storage[right+index] = lo, hi
                saved = bytes(storage)
                require(compare(base+left, base+right, 32) == lo-hi
                        and compare(base+right, base+left, 32) == hi-lo and bytes(storage) == saved,
                        f"memcmp differs at alignments {a},{b}, first mismatch {index}")
                count += 2
    print(f"Matched {count} memcmp calls across all alignment pairs modulo 16 and 32 first mismatches.")


def live(window: bytes) -> None:
    """Read only the symbol and checked image of this process's loaded system library."""
    require(sys.platform == "darwin" and os.uname().machine == "arm64", "requires arm64 macOS")
    api = c.CDLL(None)
    api.dladdr.argtypes = [c.c_void_p, c.POINTER(DlInfo)]
    api.dladdr.restype = c.c_int
    api.memcmp.argtypes = [c.c_void_p, c.c_void_p, c.c_size_t]
    api.memcmp.restype = c.c_int
    address = c.cast(api.memcmp, c.c_void_p).value
    info = DlInfo()
    require(api.dladdr(address, c.byref(info)) != 0, "dladdr failed for memcmp")
    binding(address, info)
    check_image(c.string_at(info.base, TEXT_START))
    check_text(c.string_at(info.base + TEXT_START, TEXT_END - TEXT_START), window)
    print(f"memcmp -> {SYMBOL.decode()} at {LIBRARY.decode()}+{ENTRY:#x}")
    print(f"UUID {UUID.hex()} __text SHA-256 {TEXT_SHA}")
    calls(api.memcmp)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--live", action="store_true")
    parser.add_argument("--llvm", action="store_true")
    parser.add_argument("--llvm-mc", default="llvm-mc")
    parser.add_argument("--lean", type=Path, default=LEAN)
    args = parser.parse_args()
    if not (args.check or args.live or args.llvm):
        parser.error("select --check, --live or --llvm")
    data = check(args.lean.read_text(encoding="utf-8"))
    print(f"Matched 35 arm64e memcmp words and 16 literal bytes. SHA-256 {WINDOW_SHA}")
    if args.live:
        live(data)
    if args.llvm:
        disassemble(data, args.llvm_mc)


if __name__ == "__main__":
    main()
