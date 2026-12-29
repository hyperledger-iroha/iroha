#!/usr/bin/env python3
"""Bind the metered lifecycle's catch callbacks and closure shim to arm64 Core.

Run --check on the retained records with Python 3.11+. Supply --rlib FILE
to repeat the extraction with ar on the pinned single-CGU Core archive.
The PCs are unlinked text offsets. Both callback addresses and the local
___rust_try routine come from this object. Exception delivery to its
landing pad and imported routines remain external to this check.
"""

from __future__ import annotations

import argparse
from bisect import bisect_right
from dataclasses import dataclass
import hashlib
from pathlib import Path
import re
import struct

import fastpq_dispatch_caller as caller
from fastpq_dispatch_caller import lean_region, require
from fastpq_native import object_bytes

LEAN = caller.CAPTURE.with_name("FastpqDispatchUnwind.lean")
# High byte of Mach-O relocation_info, including extern, width and pcrel.
BR26, PAGE21, PAGEOFF12 = 0x2D, 0x3D, 0x4C

SYMBOLS = {
    "catchUnwind": caller.SYMBOLS["catch"],
    "thunk": caller.SYMBOLS["thunk"],
    "rustTry": (0xa810314, 92, "___rust_try"),
    "doCall": (0x4d0c4d8, 140,
        "__RINvNvNtCsdnanKjkF2cC_3std9panicking12catch_unwind7do_callINtNtNtCs3bJEMBXHbwl_4core5panic11"
        "unwind_safe16AssertUnwindSafeNCINvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB2"
        "3_16StateTransaction29with_trigger_lifecycle_originINtNtB11_6result6ResultuNtNtNtCsdi6w82ZXvHL"
        "_16iroha_data_model8executor5model14ValidationFailENCNvMsi_NtB25_8executorNtB5r_8Executor28exe"
        "cute_metered_instructionss0_0E0EB3N_EB25_"),
    "doCatch": (0x4d14fcc, 72,
        "__RINvNvNtCsdnanKjkF2cC_3std9panicking12catch_unwind8do_catchINtNtNtCs3bJEMBXHbwl_4core5panic1"
        "1unwind_safe16AssertUnwindSafeNCINvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB"
        "24_16StateTransaction29with_trigger_lifecycle_originINtNtB12_6result6ResultuNtNtNtCsdi6w82ZXvH"
        "L_16iroha_data_model8executor5model14ValidationFailENCNvMsi_NtB26_8executorNtB5s_8Executor28ex"
        "ecute_metered_instructionss0_0E0EB3O_EB26_"),
    "shim": (0xa2d2cb8, 64,
        "__RNvXsn_NtNtCs3bJEMBXHbwl_4core5panic11unwind_safeINtB5_16AssertUnwindSafeNCINvMNtNtCsb32dOSu"
        "atMk_10iroha_core5state17trigger_lifecycleNtB1h_16StateTransaction29with_trigger_lifecycle_ori"
        "ginINtNtB9_6result6ResultuNtNtNtCsdi6w82ZXvHL_16iroha_data_model8executor5model14ValidationFai"
        "lENCNvMsi_NtB1j_8executorNtB4E_8Executor28execute_metered_instructionss0_0E0EINtNtNtB9_3ops8fu"
        "nction6FnOnceuE9call_onceB1j_"),
}
EXTERNAL = {
    "memcpy": caller.EXTERNAL["memcpy"],
    "cleanup": "__RNvNvNtCsdnanKjkF2cC_3std9panicking12catch_unwind7cleanup",
    "cannotUnwind": "__RNvNtCs3bJEMBXHbwl_4core9panicking19panic_cannot_unwind",
}


@dataclass(frozen=True)
class Region(caller.Region):
    """Complete routine with word-indexed BR26 and ADRP/ADD relocations."""

    pages: tuple[tuple[int, int, str], ...] = ()


RETAINED = {
    "catching": Region("catchUnwind", 0x2d42f3c, (
        0xa9be6ffc, 0xa9017bfd, 0x910043fd, 0xd10883ff, 0xf90013e8, 0xaa0003e1, 0xd10103a0,
        0xf90017e0, 0x52800608, 0xaa0803e2, 0xf9001fe2, 0x94000000, 0xf94017e1, 0xf9401fe2,
        0x910303e0, 0xf9001be0, 0x94000000, 0xf9401be1, 0xf9401fe2, 0x910123e0, 0xf90023e0,
        0x94000000, 0xf94023e1, 0x90000000, 0x91000000, 0x90000002, 0x91000042, 0x94000000,
        0x37000260, 0x14000001, 0x910123e1, 0xd102e3a0, 0xf90007e0, 0x52800f08, 0xaa0803e2,
        0xf9000fe2, 0x94000000, 0xf94007e1, 0xf9400fe2, 0x910403e0, 0xf9000be0, 0x94000000,
        0xf94013e0, 0xf9400be1, 0xf9400fe2, 0x94000000, 0x1400000d, 0xf94013e9, 0xf94027ea,
        0xf9402be8, 0xf9007bea, 0xf9007fe8, 0xf9407bea, 0xf9407fe8, 0xf900052a, 0xf9000928,
        0x92800028, 0xf9000128, 0x14000001, 0x910883ff, 0xa9417bfd, 0xa8c26ffc, 0xd65f03c0,
    ), ((11, "memcpy"), (16, "memcpy"), (21, "memcpy"), (27, "rustTry"),
        (36, "memcpy"), (41, "memcpy"), (45, "memcpy")),
        ((23, PAGE21, "doCall"), (24, PAGEOFF12, "doCall"),
         (25, PAGE21, "doCatch"), (26, PAGEOFF12, "doCatch"))),
    "rustTry": Region("rustTry", 0xa810314, (
        0xd10083ff, 0xa9017bfd, 0x910043fd, 0xaa0003e8, 0xaa0103e0, 0xf90003e0, 0xf90007e2,
        0xd63f0100, 0x14000001, 0x52800008, 0x12000100, 0xa9417bfd, 0x910083ff, 0xd65f03c0,
        0xf94007e8, 0xaa0003e1, 0xf94003e0, 0xd63f0100, 0x52800028, 0x12000100, 0xa9417bfd,
        0x910083ff, 0xd65f03c0,
    )),
    "doCall": Region("doCall", 0x4d0c4d8, (
        0xd107c3ff, 0xa91d6ffc, 0xa91e7bfd, 0x910783fd, 0xaa0003e1, 0xf90013e1, 0x9100e3e0,
        0xf90007e0, 0x52800608, 0xaa0803e2, 0x94000000, 0xf94007e0, 0x910383e8, 0xf9000be8,
        0x94000000, 0xf9400be1, 0xd10223a0, 0xf9000fe0, 0x52800f08, 0xaa0803e2, 0xf9001be2,
        0x94000000, 0xf9400fe1, 0xf9401be2, 0x9101a3e0, 0xf90017e0, 0x94000000, 0xf94013e0,
        0xf94017e1, 0xf9401be2, 0x94000000, 0xa95e7bfd, 0xa95d6ffc, 0x9107c3ff, 0xd65f03c0,
    ), ((10, "memcpy"), (14, "shim"), (21, "memcpy"), (26, "memcpy"), (30, "memcpy"))),
    "doCatch": Region("doCatch", 0x4d14fcc, (
        0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xf90007e0, 0xaa0103e0, 0x94000000, 0xf9000be0,
        0xf81f83a1, 0x14000002, 0x94000000, 0xf94007e9, 0xf85f83a8, 0xf9400bea, 0xf900012a,
        0xf9000528, 0xa9427bfd, 0x9100c3ff, 0xd65f03c0,
    ), ((5, "cleanup"), (9, "cannotUnwind"))),
    "shim": Region("shim", 0xa2d2cb8, (
        0xd10183ff, 0xa9057bfd, 0x910143fd, 0xf9000be8, 0xaa0003e1, 0x910083e0, 0xf90007e0,
        0x52800608, 0xaa0803e2, 0x94000000, 0xf94007e0, 0xf9400be8, 0x94000000, 0xa9457bfd,
        0x910183ff, 0xd65f03c0,
    ), ((9, "memcpy"), (12, "thunk"))),
}


def tables(data: bytes):
    """Retain the non-Rust ___rust_try symbol and all text relocation types."""
    magic, cpu, _, kind, count, size, _, _ = struct.unpack_from("<8I", data)
    require((magic, cpu, kind) == (0xfeedfacf, 0x100000c, 1), "expected arm64 Mach-O object")
    pos, text, symbols = 32, None, None
    for _ in range(count):
        cmd, n = struct.unpack_from("<II", data, pos)
        require(n >= 8 and pos + n <= 32 + size <= len(data), "invalid load command")
        if cmd == 2:
            require(symbols is None and n == 24, "unexpected symbol table")
            symbols = struct.unpack_from("<4I", data, pos + 8)
        if cmd == 0x19:
            sections, = struct.unpack_from("<I", data, pos + 64)
            require(text is None and n == 72 + 80 * sections and sections, "unexpected segment")
            name, seg, base, length, raw, _, rel, nrel = struct.unpack_from("<16s16sQQ4I", data, pos + 72)
            require((name.rstrip(b"\0"), seg.rstrip(b"\0"), base) == (b"__text", b"__TEXT", 0),
                    "unexpected first section")
            text = raw, length, rel, nrel
        pos += n
    require(pos == 32 + size and text and symbols, "missing text or symbol table")
    raw, length, rel, nrel = text
    sym, count, start, size = symbols
    require(max(raw + length, rel + 8*nrel, sym + 16*count, start + size) <= len(data),
            "truncated object table")
    view = memoryview(data)
    return (view[raw:raw+length], view[rel:rel+8*nrel], view[sym:sym+16*count], start, start+size)


def extract(data: bytes) -> dict[str, Region]:
    """Resolve every relocation by its actual nlist index, including both callback pairs."""
    code, relocations, nlist, start, end = tables(data)
    defined = {**SYMBOLS, "life": caller.SYMBOLS["life"], "caller": caller.SYMBOLS["caller"]}
    expected = {name.encode(): key for key, (_, _, name) in defined.items()}
    expected.update({name.encode(): key for key, name in EXTERNAL.items()})
    starts = {len(code)}
    names = {}
    for i, (offset, ty, section, _, pc) in enumerate(struct.iter_unpack("<IBBHQ", nlist)):
        if section == 1 and ty & 14 == 14:
            starts.add(pc)
        require(start + offset < end, "invalid string index")
        stop = data.find(b"\0", start+offset, end)
        require(stop >= 0, "unterminated symbol name")
        key = expected.get(data[start+offset:stop])
        if key is None:
            continue
        require(key not in names.values(), f"duplicate {key} symbol")
        if key in EXTERNAL:
            require((ty, section, pc) == (1, 0, 0), f"expected imported {key}")
        else:
            require(ty in (14, 15) and section == 1 and pc == defined[key][0], f"wrong {key} symbol")
        names[i] = key
    require(set(names.values()) == set(expected.values()), "missing unwind symbol")
    starts = sorted(starts)
    for key, (pc, size, _) in defined.items():
        require(pc + size <= len(code) and starts[bisect_right(starts, pc)] == pc + size,
                f"{key} symbol extent differs")

    # Also check the entering lifecycle BL and the thunk's BL into the retained closure.
    windows = {**RETAINED, "lifeCatch": caller.RETAINED["lifeCatch"], "thunk": caller.RETAINED["thunk"]}
    slots = {r.pc+4*i for r in windows.values() for i in range(len(r.words))}
    sites = {}
    for pc, info in struct.iter_unpack("<II", relocations):
        if (pc & ~3) not in slots:
            continue
        require(pc % 4 == 0 and pc not in sites, "unaligned or duplicate relocation")
        flag, idx = info >> 24, info & 0xffffff
        require(flag in (BR26, PAGE21, PAGEOFF12) and idx in names, "unexpected unwind relocation")
        sites[pc] = (flag, names[idx])
    regions = {}
    for key, r in windows.items():
        calls, pages = [], []
        words = struct.unpack_from(f"<{len(r.words)}I", code, r.pc)
        for i in range(len(words)):
            site = sites.get(r.pc + i*4)
            if site is None:
                continue
            flag, target = site
            if flag == BR26:
                calls.append((i, target))
            else:
                pages.append((i, flag, target))
        if key in RETAINED:
            regions[key] = Region(r.owner, r.pc, words, tuple(calls), tuple(pages))
        else:
            expected_calls = tuple((i, "catchUnwind" if name == "catch" else name) for i, name in r.calls)
            require(words == r.words and tuple(calls) == expected_calls and not pages,
                    f"Core {key} handoff differs")
    return regions


def archive(path: Path) -> dict[str, Region]:
    require(path.suffix == ".rlib", "expected a Core .rlib")
    with path.open("rb") as f:
        require(hashlib.file_digest(f, "sha256").hexdigest() == caller.native.ARCHIVE_SHA,
                "Core archive SHA-256 differs")
    data = object_bytes(path)
    require(hashlib.sha256(data).hexdigest() == caller.native.OBJECT_SHA, "Core object SHA-256 differs")
    return extract(data)


def materialize(pc: int, target: int, reg: int, adrp: int, add: int) -> tuple[int, int]:
    """Patch an unadjusted ADRP/ADD pair at the object offsets, in 4 KiB units."""
    require(adrp == (0x90000000 | reg) and add == (0x91000000 | reg << 5 | reg),
            "wrong callback register or addend")
    pages = (target >> 12) - (pc >> 12)
    require(-(1 << 20) <= pages < (1 << 20), "PAGE21 out of range")
    return (adrp | (pages & 3) << 29 | ((pages >> 2) & 0x7ffff) << 5,
            add | (target & 0xfff) << 10)


def check(source: str, capture: str, records: dict[str, Region]) -> dict[tuple[str, int], int]:
    """Compare the five complete routines, both existing boundaries and all relocations."""
    for key in ("lifeCatch", "thunk"):
        lean_region(capture, key, caller.RETAINED[key])
    require(records.keys() == RETAINED.keys(), "wrong set of unwind regions")
    patches = {}
    for key, expected in RETAINED.items():
        r = records[key]
        require(r.owner == expected.owner and SYMBOLS[r.owner][:2] == (r.pc, 4*len(r.words)),
                f"{key} owner or extent differs")
        require(r.words == expected.words, f"{key} words differ")
        require(r.calls == expected.calls, f"{key} BR26 relocations differ")
        require(r.pages == expected.pages, f"{key} callback relocations differ")
        lean_region(source, key, r)
        require([i for i, w in enumerate(r.words) if w >> 26 == 37] == [i for i, _ in r.calls],
                f"unaccounted BL in {key}")
        for i, target in r.calls:
            require(r.words[i] == 0x94000000, "unexpected BR26 addend")
            if target in EXTERNAL:
                continue
            delta = SYMBOLS[target][0] - (r.pc + 4*i)
            require(delta % 4 == 0 and -(1 << 27) <= delta < (1 << 27), "BR26 out of range")
            patches[key, i] = 0x94000000 | ((delta // 4) & 0x3ffffff)
    imports = re.findall(r"^def imports : List Nat :=\s*\[([^\]]*)\]$", source, re.M)
    memcpy = [f"{key}PC+{4*i}" for key, r in RETAINED.items() for i, name in r.calls if name == "memcpy"]
    require(len(imports) == 1 and re.sub(r"\s", "", imports[0]).split(",") == memcpy,
            "Lean memcpy imports differ")
    catching = records["catching"]
    require(caller.RETAINED["lifeCatch"].calls[-1] == (17, "catch") and
            caller.RETAINED["thunk"].pc == SYMBOLS["thunk"][0], "wrong lifecycle boundary")
    for i, reg, name in ((23, 0, "doCall"), (25, 2, "doCatch")):
        require((i, PAGE21, name) in catching.pages and (i+1, PAGEOFF12, name) in catching.pages,
                f"unpaired {name} address")
        pair = materialize(catching.pc+4*i, records[name].pc, reg, *catching.words[i:i+2])
        patches["catching", i], patches["catching", i+1] = pair
    return patches


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare retained records to Lean")
    parser.add_argument("--rlib", type=Path, help="extract the pinned Core library again")
    parser.add_argument("--lean", type=Path, default=LEAN, help="FastpqDispatchUnwind.lean path")
    parser.add_argument("--capture", type=Path, default=caller.CAPTURE, help="FastpqDispatchCapture.lean path")
    args = parser.parse_args()
    if not args.check and not args.rlib:
        parser.error("select --check or supply --rlib FILE")
    records = archive(args.rlib) if args.rlib else RETAINED
    patched = check(args.lean.read_text(encoding="utf-8"), args.capture.read_text(encoding="utf-8"), records)
    if args.rlib:
        print("Archive SHA-256", caller.native.ARCHIVE_SHA)
        print("Object SHA-256", caller.native.OBJECT_SHA)
    words = sum(len(r.words) for r in records.values())
    sites = sum(len(r.calls) for r in records.values())
    pages = sum(len(r.pages) for r in records.values())
    print(f"Matched {words} arm64 words in {len(records)} Lean regions. Checked {sites} BR26 sites "
          f"and {pages} PAGE21/PAGEOFF12 relocations.")
    print("Local BL words", *(f"{patched[k, i]:#x}" for k, i in (("catching", 27), ("doCall", 14), ("shim", 12))))
    print("Callback address words", *(f"{patched['catching', i]:#x}" for i in range(23, 27)))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, struct.error) as error:
        raise SystemExit(error) from error
