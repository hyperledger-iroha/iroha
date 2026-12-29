#!/usr/bin/env python3
"""Check the pinned arm64 Rust Once routines used by the entrypoint memo.

Use --check for the retained records. Add --stdlib DIR with the result of
rustc +1.99.1 --print target-libdir on aarch64-apple-darwin to extract
the same regions from libstd. PCs are offsets in a relocatable Mach-O
member. The checks cover call bindings and waiter thread setup relocations.
They do not execute Darwin semaphore or thread-local storage services.
"""
from __future__ import annotations

import argparse
import hashlib
from pathlib import Path
import struct
import subprocess

from fastpq_dispatch_caller import CAPTURE, Region, lean_region, require
from fastpq_dispatch_unwind import BR26, PAGE21, PAGEOFF12, tables

LEAN = CAPTURE.with_name("FastpqDispatchAtomicWords.lean")
ARCHIVE = "libstd-c8df3f17af30326b.rlib"
ARCHIVE_SHA = "7421245549290b5b40d81ebdd6dc294a2003b946bebb1ed16d614336226d1dca"
MEMBER = "std-c8df3f17af30326b.std.9bc579fd67db55b0-cgu.0.rcgu.o"
MEMBER_SHA = "1bbd3f918da86608d5159f7fd6ca71b19211f52de04184ac825747980a65c3c7"
SIZES = {"onceCall": 512, "onceWait": 388, "oncePoison": 220}
TLVP_PAGE21, TLVP_PAGEOFF12, ADDEND = 0x8D, 0x9C, 0xA4

# n_type, section, address and linker name. The local queue::wait has a
# different identity and ABI from the public Once::wait in this member.
SYMBOLS = {
    "onceWait": (14, 1, 0x3b63c,
        "__RNvNtNtNtNtCsdnanKjkF2cC_3std3sys4sync4once5queue4wait"),
    "signal": (1, 0, 0x0,
        "_dispatch_semaphore_signal"),
    "dropSlow": (15, 1, 0x2f4ec,
        "__RNvMsn_NtCs8Hh7wWMBHrQ_5alloc4syncINtB5_3ArcNtNtNtCsdnanKjkF2cC_3std6thread6thread5Inner"
        "NtNtBM_5alloc6SystemE9drop_slowBM_"),
    "oncePoison": (15, 1, 0x413e8,
        "__RNvXs0_NtNtNtNtCsdnanKjkF2cC_3std3sys4sync4once5queueNtB5_11WaiterQueueNtNtNtCs3bJEMBXHb"
        "wl_4core3ops4drop4Drop4drop"),
    "unwind": (1, 0, 0x0,
        "__Unwind_Resume"),
    "panic": (1, 0, 0x0,
        "__RNvNtCs3bJEMBXHbwl_4core9panicking16panic_in_cleanup"),
    "newThread": (15, 1, 0x23228,
        "__RNvMs_NtNtCsdnanKjkF2cC_3std6thread6threadNtB4_6Thread3new"),
    "park": (1, 0, 0x0,
        "_dispatch_semaphore_wait"),
    "exhausted": (14, 1, 0x3cb18,
        "__RNvNvMNtNtCsdnanKjkF2cC_3std6thread2idNtB4_8ThreadId3new9exhausted"),
    "initCurrent": (14, 1, 0x34d54,
        "__RNvNtNtCsdnanKjkF2cC_3std6thread7current12init_current"),
    "current": (15, 10, 0x5ac78,
        "__RNvNtNtCsdnanKjkF2cC_3std6thread7current7CURRENT"),
    "threadId": (15, 10, 0x5ac90,
        "__RNvNtNtNtCsdnanKjkF2cC_3std6thread7current2id2ID"),
    "globals": (14, 14, 0x8b90d0,
        "__MergedGlobals.1423"),
    "onceCall": (15, 1, 0x16ee4,
        "__RNvMNtNtNtNtCsdnanKjkF2cC_3std3sys4sync4once5queueNtB2_4Once4call"),
}

RETAINED = {
    "onceEntry": Region("onceCall", 0x16ee4, (
        0xd10143ff, 0xa90257f6, 0xa9034ff4, 0xa9047bfd, 0x910103fd, 0xaa0303f5,
        0xaa0203f4, 0xaa0003f3, 0xf8bfc008, 0x370003e1,)),
    "onceForce": Region("onceCall", 0x16f68, (
        0x927ef50a, 0xb240014a, 0xaa0803eb, 0xc8eb7e6a, 0xeb08017f, 0xaa0b03e8,
        0x54000220, 0x92400509, 0xd100092a, 0xf100095f, 0x54fffec3, 0xf100053f,
        0x54000741, 0xaa1303e0, 0xaa0803e1, 0x52800022, 0x94000000, 0xaa0003e8,
        0x92400409, 0xd100092a, 0xf100095f, 0x54fffd63, 0x17fffff5, 0xf100093f,
        0x1a9f17e9, 0x52800048, 0xa90023f3, 0xf9000bff, 0x390063e9, 0xf94012a8,
        0x910043e1, 0xaa1403e0, 0xd63f0100, 0xf9400be8, 0xf90007e8, 0xf8e88268,
        0x92400509, 0xf9000be9, 0xf100053f, 0x54000481, 0xf27ef508, 0x540003a0,), ((16, "onceWait"),)),
    "onceWake": Region("onceCall", 0x17010, (
        0x52800033, 0x92800014, 0x14000003, 0xaa1503e8, 0xb4000315, 0xa9405509,
        0xf8330129, 0xb7f80449, 0xf8410516, 0xf9000bf6, 0x089ffd13, 0x9100c2c8,
        0x38738108, 0x7103fd1f, 0x540000a0, 0xf87402c8, 0xf100051f, 0x54fffe41,
        0x14000006, 0xf94016c0, 0x94000000, 0xf87402c8, 0xf100051f, 0x54fffd81,
        0xd50339bf, 0x910043e0, 0x94000000, 0x17ffffe8,), ((20, "signal"), (26, "dropSlow"))),
    "onceReturn": Region("onceCall", 0x17080, (
        0xa9447bfd, 0xa9434ff4, 0xa94257f6, 0x910143ff, 0xd65f03c0,)),
    "onceUnwind": Region("onceCall", 0x170cc, (
        0xaa0003f3, 0x910003e0, 0x94000000, 0xaa1303e0, 0x94000000, 0x94000000,), ((2, "oncePoison"), (4, "unwind"), (5, "panic"))),
    "onceWait": Region("onceWait", 0x3b63c, (
        0xd10143ff, 0xa90257f6, 0xa9034ff4, 0xa9047bfd, 0x910103fd, 0xaa0203f5,
        0xaa0103f4, 0xaa0003f3, 0x90000000, 0xf9400000, 0xf9400008, 0xd63f0100,
        0xf9400000, 0xf100081f, 0x540000c9, 0xd1004000, 0x52800028, 0xf8280008,
        0xb6f80368, 0xd4200020, 0x54000961, 0x90000000, 0xf9400000, 0xf9400008,
        0xd63f0100, 0xf9400008, 0xb50001c8, 0x90000008, 0xf940010a, 0x90000009,
        0x91000129, 0xb100055f, 0x540007c0, 0x91000548, 0xaa0a03eb, 0xc8ab7d28,
        0xeb0a017f, 0xaa0b03ea, 0x54ffff21, 0xf9000008, 0x92800009, 0xf90007e9,
        0x910023e1, 0xaa0803e0, 0x94000000, 0x390063ff, 0x910023e8, 0xa900ffe0,
        0x92400689, 0xf100093f, 0x1a9513ea, 0xb40001a9, 0x3500018a, 0x927ef68a,
        0xf9000bea, 0xaa090109, 0xaa1403ea, 0xc8eafe69, 0xeb14015f, 0xaa0a03f4,
        0x54fffe81, 0x194183e8, 0x34000208, 0xf8bfc274, 0xf94007e8, 0x92800009,
        0xf8690108, 0xf100051f, 0x54000081, 0xd50339bf, 0x910023e0, 0x94000000,
        0xaa1403e0, 0xa9447bfd, 0xa9434ff4, 0xa94257f6, 0x910143ff, 0xd65f03c0,
        0x12800014, 0x14000003, 0x194183e8, 0x35fffdc8, 0xf94007f5, 0x9100c2a8,
        0x38b40108, 0x7100051f, 0x54ffff40, 0xf94016a0, 0x92800001, 0x94000000,
        0xb5ffffa0, 0x9100c2a8, 0x38bf8108, 0x17fffff3, 0x94000000, 0x94000000,
        0x17ffffcd,), ((44, "newThread"), (71, "dropSlow"), (89, "park"), (94, "exhausted"), (95, "initCurrent"))),
    "oncePoison": Region("oncePoison", 0x413e8, (
        0xd10103ff, 0xa90157f6, 0xa9024ff4, 0xa9037bfd, 0x9100c3fd, 0xa9402408,
        0xf8e98108, 0x92400509, 0xf90007e9, 0xf100053f, 0x54000481, 0xf27ef508,
        0x540003a0, 0x52800033, 0x92800014, 0x14000003, 0xaa1503e8, 0xb4000315,
        0xa9405509, 0xf8330129, 0xb7f80449, 0xf8410516, 0xf90007f6, 0x089ffd13,
        0x9100c2c8, 0x38738108, 0x7103fd1f, 0x540000a0, 0xf87402c8, 0xf100051f,
        0x54fffe41, 0x14000006, 0xf94016c0, 0x94000000, 0xf87402c8, 0xf100051f,
        0x54fffd81, 0xd50339bf, 0x910023e0, 0x94000000, 0x17ffffe8, 0xa9437bfd,
        0xa9424ff4, 0xa94157f6, 0x910103ff, 0xd65f03c0,), ((33, "signal"), (39, "dropSlow"))),
}


def relocation_plan() -> dict[int, list[tuple[int, str | int]]]:
    """Each ADDEND immediately precedes its page relocation at the same PC."""
    plan = {r.pc + 4*i: [(BR26, target)]
            for r in RETAINED.values() for i, target in r.calls}
    wait = RETAINED["onceWait"].pc
    for i, name in ((8, "current"), (21, "threadId")):
        plan[wait + 4*i] = [(TLVP_PAGE21, name)]
        plan[wait + 4*(i+1)] = [(TLVP_PAGEOFF12, name)]
    for i in (27, 29):
        plan[wait + 4*i] = [(ADDEND, 56), (PAGE21, "globals")]
        plan[wait + 4*(i+1)] = [(ADDEND, 56), (PAGEOFF12, "globals")]
    return plan


def check_member(data: bytes) -> None:
    """Match raw code and verify the symbol and relocation tables of libstd."""
    code, relocs, nlist, start, end = tables(data)
    wanted = {spec[3].encode(): key for key, spec in SYMBOLS.items()}
    names = {}
    starts = {len(code)}
    for i, (offset, ty, sec, _, addr) in enumerate(struct.iter_unpack("<IBBHQ", nlist)):
        if sec == 1 and ty & 14 == 14:
            starts.add(addr)
        stop = data.find(b"\0", start + offset, end)
        require(stop >= 0, "invalid Once string table index")
        key = wanted.get(data[start + offset:stop])
        if key is not None:
            require(SYMBOLS[key][:3] == (ty, sec, addr), f"wrong Once symbol {key}")
            names[i] = key
    require(len(names) == len(wanted) and set(names.values()) == SYMBOLS.keys(),
            "missing or duplicate Once symbol")
    for key, size in SIZES.items():
        base = SYMBOLS[key][2]
        require(base + size <= len(code) and min(v for v in starts if v > base) == base + size,
                f"wrong {key} extent")

    covered = set()
    for key, r in RETAINED.items():
        require(struct.unpack_from(f"<{len(r.words)}I", code, r.pc) == r.words, f"{key} words differ")
        covered.update(r.pc + 4*i for i in range(len(r.words)))
    found = {}
    for pc, info in struct.iter_unpack("<II", relocs):
        if pc & ~3 not in covered:
            continue
        kind, index = info >> 24, info & 0xffffff
        require(pc % 4 == 0, "unaligned Once relocation")
        if kind == ADDEND:
            item = index
        else:
            require(index in names, "unknown Once relocation target")
            item = names[index]
        found.setdefault(pc, []).append((kind, item))
    require(found == relocation_plan(), "Once relocation plan differs")


def archive(stdlib: Path) -> None:
    """Check the full archive, the unique member and its selected code."""
    path = stdlib / ARCHIVE
    with path.open("rb") as f:
        require(hashlib.file_digest(f, "sha256").hexdigest() == ARCHIVE_SHA,
                "libstd archive SHA-256 differs")
    members = subprocess.check_output(["ar", "-t", str(path)], text=True).splitlines()
    require(members.count(MEMBER) == 1, "expected one libstd code member")
    data = subprocess.check_output(["ar", "-p", str(path), MEMBER])
    require(hashlib.sha256(data).hexdigest() == MEMBER_SHA, "libstd member SHA-256 differs")
    check_member(data)
    print(ARCHIVE, "archive SHA-256", ARCHIVE_SHA)
    print(MEMBER, "member SHA-256", MEMBER_SHA)


def check(source: str) -> None:
    """Compare the Lean declarations with the exact call, wait and cleanup slices."""
    for key, r in RETAINED.items():
        base = SYMBOLS[r.owner][2]
        require(base <= r.pc and r.pc + 4*len(r.words) <= base + SIZES[r.owner],
                f"{key} outside its owner")
        require(tuple(i for i, w in enumerate(r.words) if w >> 26 == 37) == tuple(i for i, _ in r.calls)
                and all(r.words[i] == 0x94000000 for i, _ in r.calls), f"{key} BL slots differ")
        lean_region(source, key, r)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--stdlib", type=Path)
    parser.add_argument("--lean", type=Path, default=LEAN)
    args = parser.parse_args()
    if not args.check and not args.stdlib:
        parser.error("select --check or supply --stdlib DIR")
    check(args.lean.read_text(encoding="utf-8"))
    if args.stdlib:
        archive(args.stdlib)
    words = [w for r in RETAINED.values() for w in r.words]
    direct = sum(len(r.calls) for r in RETAINED.values())
    indirect = sum(w & 0xfffffc1f == 0xd63f0000 for w in words)
    setup = sum(map(len, relocation_plan().values())) - direct
    print(f"Matched {len(RETAINED)} Once windows, {len(words)} arm64 words, {direct} BR26 sites, "
          f"{indirect} indirect calls and {setup} thread setup relocations.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(error) from error
