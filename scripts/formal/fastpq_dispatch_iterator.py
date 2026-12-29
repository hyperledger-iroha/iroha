#!/usr/bin/env python3
"""Check arm64 construction and iteration of the metered InstructionBox slice.

Python 3.11+ and --check compare the retained object records with Lean and
the Core meter calls. Supply --rlib FILE for iroha_data_model and --core-rlib
FILE for iroha_core to read both pinned archives with a BSD-compatible ar.
Each PC belongs to its own Mach-O member.
The BR26 checks match symbols across objects, without assuming final placement.
"""

from __future__ import annotations

import argparse
import hashlib
from pathlib import Path
import re
import struct
import subprocess

import fastpq_dispatch_caller as caller
from fastpq_dispatch_caller import Region, lean_region, require
from fastpq_native import object_bytes, text_section

LEAN = caller.CAPTURE.with_name("FastpqDispatchIterator.lean")
ARCHIVE_SHA = "c0f0679a76867bcc80555353bb13fffbeb4366691bc53c52e9ccd5771c4e8162"
MEMBER = "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.{}.rcgu.o"
OBJECTS = {
    3: ("186df98859a91945727eff85df315dab88851be1e500e7e442d077ab506f12d6", ("enumerateNext", "intoIter")),
    5: ("9a1cd7ec6b71b21747831c4e84402b5598cb11947877cbd86476098de59b34bf", ("sliceIter",)),
    7: ("84e8385b37f5840c37d06c5bbff13818808c9a988043761e4c7b872f01a9b0ca", ("sliceNext", "iterNew", "enumerateInit")),
}
CORE_KEYS = ("meterBuffer", "meterSlice", "meterEnumerate")
METER = caller.SYMBOLS["meter"][2]
SLICE = ("__RNvXs2J_NtNtCs3bJEMBXHbwl_4core5slice4iterINtB6_4IterNtNtCsdi6w82ZXvHL"
         "_16iroha_data_model3isi14InstructionBoxENtNtNtNtBa_4iter6traits8iterator8Iterator4nextBT_")
ITER = ("__RNvMNtCs3bJEMBXHbwl_4core5sliceSNtNtCsdi6w82ZXvHL_16iroha_data_model3isi14InstructionBox"
        "4iterBy_")
ENUMERATE = ("__RNvYINtNtNtCs3bJEMBXHbwl_4core5slice4iter4IterNtNtCsdi6w82ZXvHL_16iroha_data_model3isi14"
             "InstructionBoxENtNtNtNtB9_4iter6traits8iterator8Iterator9enumerateBM_")
INTO = ("__RNvXNtNtNtCs3bJEMBXHbwl_4core4iter6traits7collectINtNtNtB6_8adapters9enumerate9Enumerate"
        "INtNtNtB8_5slice4iter4IterNtNtCsdi6w82ZXvHL_16iroha_data_model3isi14InstructionBoxEENtB2_1"
        "2IntoIterator9into_iterB1S_")
NEW = ("__RNvMs4_NtNtCs3bJEMBXHbwl_4core5slice4iterINtB5_4IterNtNtCsdi6w82ZXvHL_16iroha_data_model"
       "3isi14InstructionBoxE3newBS_")
PANIC = "__RNvNtNtCs3bJEMBXHbwl_4core9panicking11panic_const24panic_const_add_overflow"

# Core contributes three disjoint samples. The data model members supply
# complete function windows, including the exhaustion and overflow exits.
RETAINED = {
    "meterBuffer": Region(METER, 0x86ac524, (
        0x912043ea, 0xf9016bea,
    )),
    "meterSlice": Region(METER, 0x86aca7c, (
        0xf9417fe1, 0xf9417be0, 0x94000000, 0xf900fbe0, 0xf900ffe1, 0x14000006,
    ), ((2, ITER),)),
    "meterEnumerate": Region(METER, 0x86acaa8, (
        0xf940ffe1, 0xf940fbe0, 0x913363e8, 0x94000000, 0x14000001, 0x913303e8, 0x913363e0,
        0x94000000, 0x14000001, 0xf9416be8, 0x3dc12d00, 0x3d813900, 0xf9466be8, 0xf90683e8,
        0x14000001,
    ), ((3, ENUMERATE), (7, INTO))),
    "sliceIter": Region(ITER, 0x59a210, (
        0xa9bf7bfd, 0x910003fd, 0x94000000, 0xa8c17bfd, 0xd65f03c0,
    ), ((2, NEW),)),
    "iterNew": Region(NEW, 0x7b6e58, (
        0xd10083ff, 0xf90007e0, 0xf9000be1, 0x14000001, 0xf94007e8, 0xf9400be9, 0x8b091108,
        0xf9000fe8, 0x14000001, 0xf94007e0, 0xf9400fe1, 0x910083ff, 0xd65f03c0,
    )),
    "enumerateInit": Region(ENUMERATE, 0x862af4, (
        0xf9000100, 0xf9000501, 0xf900091f, 0xd65f03c0,
    )),
    "intoIter": Region(INTO, 0x557740, (
        0xaa0803e9, 0x3dc00000, 0x3d800120, 0xf9400808, 0xf9000928, 0xd65f03c0,
    )),
    "enumerateNext": Region(caller.EXTERNAL["next"], 0x893a74, (
        0xd10143ff, 0xa9047bfd, 0x910103fd, 0xf9000fe0, 0x94000000, 0xf81f83a0,
        0xf85f83a8, 0xf1000108, 0x9a9f07e8, 0x37000048, 0x1400000e, 0xf9400fe8,
        0xf85f83a9, 0xf81f03a9, 0xf85f03a9, 0xf90003e9, 0xf9400909, 0xf90007e9,
        0xf9400909, 0x91000528, 0xf9000be8, 0xeb090108, 0x54000223, 0x14000008,
        0xf90017ff, 0x14000001, 0xf94013e0, 0xf94017e1, 0xa9447bfd, 0x910143ff,
        0xd65f03c0, 0xf94003e8, 0xf94007e9, 0xf9400bea, 0xf9400feb, 0xf900096a,
        0xf90013e9, 0xf90017e8, 0x17fffff4, 0x90000000, 0x91000000, 0x94000000,
    ), ((4, SLICE), (41, PANIC))),
    "sliceNext": Region(SLICE, 0x7e9f74, (
        0xd10083ff, 0xf90003e0, 0xf9400008, 0xf90007e8, 0xf9400408, 0xf9000be8,
        0x14000001, 0xf94007e8, 0xf9400be9, 0xeb090108, 0x540000e0, 0x14000001,
        0xf94003e9, 0xf94007e8, 0x91004108, 0xf9000128, 0x14000003, 0xf9000fff,
        0x14000007, 0xf94007e8, 0xf9000fe8, 0x14000001, 0xf9400fe0, 0x910083ff,
        0xd65f03c0, 0x17fffffd,
    )),
}


def extract(key: str, code: bytes, symbols: dict[str, int], calls: dict[int, str]) -> Region:
    """Resolve the exact owner in this member, retaining every BR26 relocation."""
    model = RETAINED[key]
    pc = model.pc
    start, size = caller.SYMBOLS["meter"][:2] if key in CORE_KEYS else (pc, 4 * len(model.words))
    require(symbols.get(model.owner) == start, f"{key} owner or PC differs")
    end = min((a for a in symbols.values() if a > start), default=len(code))
    require(end <= len(code) and end - start == size, f"{key} symbol extent differs")
    require(start <= pc and pc + 4 * len(model.words) <= end, f"{key} exceeds its owner")
    words = struct.unpack_from(f"<{len(model.words)}I", code, pc)
    sites = tuple((i, calls[pc + i * 4]) for i in range(len(words)) if pc + i * 4 in calls)
    require(all(name not in symbols for _, name in sites), f"{key} expected external calls")
    return Region(model.owner, pc, words, sites)


def archive(path: Path, core: Path) -> dict[str, Region]:
    for name, lib, sha in (("data model", path, ARCHIVE_SHA), ("Core", core, caller.native.ARCHIVE_SHA)):
        with lib.open("rb") as f:
            require(hashlib.file_digest(f, "sha256").hexdigest() == sha, f"{name} archive SHA-256 differs")
    members = subprocess.check_output(["ar", "-t", str(path)], text=True).splitlines()
    regions = {}
    for cgu, (digest, keys) in OBJECTS.items():
        name = MEMBER.format(cgu)
        require(members.count(name) == 1, f"expected one data model member {cgu}")
        data = subprocess.check_output(["ar", "-p", str(path), name])
        require(hashlib.sha256(data).hexdigest() == digest, f"object {cgu} SHA-256 differs")
        text = text_section(data)
        for key in keys:
            regions[key] = extract(key, *text)
        del text
    data = object_bytes(core)
    require(hashlib.sha256(data).hexdigest() == caller.native.OBJECT_SHA, "Core object SHA-256 differs")
    text = text_section(data)
    require(caller.extract(*text) == caller.RETAINED, "Core dispatch records differ")
    for key in CORE_KEYS:
        regions[key] = extract(key, *text)
    return regions


def check(source: str, capture: str, records: dict[str, Region]) -> None:
    """Bind both iterator symbols to the pre-existing meter call record."""
    call = caller.RETAINED["iterNext"]
    for name in ("meterOrigin", "meterSpill", "iterNext"):
        lean_region(capture, name, caller.RETAINED[name])
    require(records.keys() == RETAINED.keys(), "wrong set of iterator records")
    for key, expected in RETAINED.items():
        actual = records[key]
        require((actual.owner, actual.pc) == (expected.owner, expected.pc), f"{key} owner or PC differs")
        require(actual.words == expected.words, f"{key} instruction words differ")
        require(actual.calls == expected.calls, f"{key} BR26 relocations differ")
        lean_region(source, key, actual)
    first, second = records["meterSlice"], records["meterEnumerate"]
    require(first.calls == ((2, records["sliceIter"].owner),)
            and records["sliceIter"].calls == ((2, records["iterNew"].owner),)
            and second.calls == ((3, records["enumerateInit"].owner), (7, records["intoIter"].owner)),
            "iterator constructor destinations differ")
    # These two forward branches stay within Core's meter.
    require(first.pc + 4 * (5 + (first.words[5] & 0x3ffffff)) == second.pc
            and second.pc + 4 * (14 + (second.words[14] & 0x3ffffff)) == call.pc, "meter handoff differs")
    enum, inner = records["enumerateNext"], records["sliceNext"]
    require(call.calls == ((1, "next"),) and call.words[1] == 0x94000000
            and caller.EXTERNAL["next"] == enum.owner, "Core iterator relocation differs")
    require(enum.calls == ((4, inner.owner), (41, PANIC)) and enum.words[4] == enum.words[41] == 0x94000000,
            "enumerate iterator destinations differ")
    # Lean uses a test placement for the two unlinked archive members.
    slot = enum.calls[0][0]
    patch = rf"^ +if pc = enumerateNextPC\+{slot * 4} then DispatchNative.relocate w pc sliceNextPC else some w$"
    require(len(re.findall(patch, source, re.M)) == 1, "Lean iterator relocation differs")
    require((inner.words[14] >> 10 & 0xfff) == 16, "wrong instruction stride")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare the retained records to Lean")
    parser.add_argument("--rlib", type=Path, help="extract both objects from the pinned data model library")
    parser.add_argument("--core-rlib", type=Path, help="extract the three meter windows from iroha_core")
    parser.add_argument("--lean", type=Path, default=LEAN, help="FastpqDispatchIterator.lean path")
    parser.add_argument("--capture", type=Path, default=caller.CAPTURE, help="FastpqDispatchCapture.lean path")
    args = parser.parse_args()
    if not args.check and not args.rlib:
        parser.error("select --check or supply --rlib FILE")
    if bool(args.rlib) != bool(args.core_rlib):
        parser.error("archive replay requires both --rlib and --core-rlib")
    records = archive(args.rlib, args.core_rlib) if args.rlib else RETAINED
    check(args.lean.read_text(encoding="utf-8"), args.capture.read_text(encoding="utf-8"), records)
    if args.rlib:
        print("Data model archive SHA-256", ARCHIVE_SHA)
        for cgu, (digest, _) in OBJECTS.items():
            print(f"Data model object {cgu} SHA-256", digest)
        print("Core archive SHA-256", caller.native.ARCHIVE_SHA)
        print("Core object SHA-256", caller.native.OBJECT_SHA)
    count = sum(len(item.words) for item in records.values())
    calls = sum(len(item.calls) for item in records.values())
    print(f"Matched {count} arm64 words and {calls} BR26 sites for iterator construction and traversal.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(error) from error
