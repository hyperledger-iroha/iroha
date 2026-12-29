#!/usr/bin/env python3
"""Check the arm64 guard helpers called by the ordinary transfer selector.

The provider records use the defining archive and codegen unit of each
monomorphization. Symbol equality links Core to those records. Object
section offsets are local and do not fix the final executable addresses.

By default or with --check, compare retained records against the Lean
sources and Core import records. Add --deps DIR to read the three pinned
archives and four members again with a BSD-compatible ar.
"""
from __future__ import annotations

import argparse
import hashlib
from pathlib import Path
import struct
import subprocess

import fastpq_dispatch_caller as caller
from fastpq_dispatch_caller import Region, lean_region, require
from fastpq_native import text_section

LEAN = caller.CAPTURE.with_name("FastpqDispatchProviderWords.lean")
SYMBOLS = {
    "constDeref": (0x482638, 16,
        "__RNvXs1_NtCsiovNh89PywJ_16iroha_primitives9const_vecINtB5_8ConstVecNtNtCsdi6w82ZXvHL_16iroha_"
        "data_model3isi14InstructionBoxENtNtNtCs3bJEMBXHbwl_4core3ops5deref5Deref5derefB16_"),
    "sliceGet": (0x2558, 52,
        "__RINvMNtCs3bJEMBXHbwl_4core5sliceSNtNtCsdi6w82ZXvHL_16iroha_data_model3isi14InstructionBox3ge"
        "tjEBz_"),
    "sliceIndex": (0x5e7f7c, 64,
        "__RNvXs0_NtNtCs3bJEMBXHbwl_4core5slice5indexjINtB5_10SliceIndexSNtNtCsdi6w82ZXvHL_16iroha_data"
        "_model3isi14InstructionBoxE3getB12_"),
    "indexNone": (0x380, 16,
        "__RNvMNtCs3bJEMBXHbwl_4core6optionINtB2_6OptionyE7is_noneCs40RMiCbhBWj_10num_bigint"),
    "sealSome": (0xbfc, 28,
        "__RNvMNtCs3bJEMBXHbwl_4core6optionINtB2_6OptionbE7is_someCs2wdBz6LmH3d_4toml"),
}
RETAINED = {
    "constDeref": Region("constDeref", 0x482638, (
        0xaa0003e8, 0xf9400100, 0xf9400501, 0xd65f03c0,
    )),
    "sliceGet": Region("sliceGet", 0x2558, (
        0xd10083ff, 0xa9017bfd, 0x910043fd, 0xf90003e0, 0xaa0103e0, 0xf94003e1, 0xf90007e0,
        0xaa0203e0, 0xf94007e2, 0x94000000, 0xa9417bfd, 0x910083ff, 0xd65f03c0,
    ), ((9, "sliceIndex"),)),
    "sliceIndex": Region("sliceIndex", 0x5e7f7c, (
        0xd10083ff, 0xf90007e0, 0xf9000be1, 0xeb020008, 0x54000083, 0x14000001, 0xf9000fff,
        0x14000006, 0xf9400be8, 0xf94007e9, 0x8b091108, 0xf9000fe8, 0x14000001, 0xf9400fe0,
        0x910083ff, 0xd65f03c0,
    )),
    "indexNone": Region("indexNone", 0x380, (
        0xf9400008, 0xf1000508, 0x1a9f07e0, 0xd65f03c0,
    )),
    "sealSome": Region("sealSome", 0xbfc, (
        0x39400008, 0x53001d08, 0x71000908, 0x9a9f07e8, 0xf1000508, 0x1a9f17e0, 0xd65f03c0,
    )),
}

ARCHIVES = {
    "libiroha_data_model-969841f2343406f5.rlib": "c0f0679a76867bcc80555353bb13fffbeb4366691bc53c52e9ccd5771c4e8162",
    "libnum_bigint-a61415ae45f07447.rlib": "a15f704174854e95679146990d76978d068fbb2428279a60775b61ecd27377ee",
    "libtoml-0e70f09885e33b6b.rlib": "abb0205578f3fa416adbbe480a476063522d5d2cfcfb94fccfb828bf1b9e81a5",
}

# Archive, digest of the exact member and the symbols it defines.
MEMBERS = {
    "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.6.rcgu.o": (
        "libiroha_data_model-969841f2343406f5.rlib",
        "915cc329113811b6758344bf79776501f5db95024490162b8b5e3490ef158b7f",
        ('constDeref',),
    ),
    "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.5.rcgu.o": (
        "libiroha_data_model-969841f2343406f5.rlib",
        "9a1cd7ec6b71b21747831c4e84402b5598cb11947877cbd86476098de59b34bf",
        ('sliceGet', 'sliceIndex'),
    ),
    "num_bigint-a61415ae45f07447.num_bigint.2ec0e0b3c35bf99d-cgu.17.rcgu.o": (
        "libnum_bigint-a61415ae45f07447.rlib",
        "ce13a0807b6c568cc4951d2acd8773c407cf45e6083858db14025e9b1708e674",
        ('indexNone',),
    ),
    "toml-0e70f09885e33b6b.toml.1d591f93111f7535-cgu.015.rcgu.o": (
        "libtoml-0e70f09885e33b6b.rlib",
        "a9c2147e298f75486d71b5c25de60dbfee1c6dfe0c57fcefa7645b0d09bb64fe",
        ('sealSome',),
    ),
}

# Word offsets in the retained Core windows, before symbol placement.
IMPORTS = {
    ("bodyLoad", 21): "constDeref",
    ("bodyLoad", 23): "sliceGet",
    ("indexCheck", 2): "indexNone",
    ("enable", 9): "sealSome",
}


def extract(key: str, code: bytes, symbols: dict[str, int], calls: dict[int, str]) -> Region:
    """Read one complete function, resolving BR26s within this member."""
    pc, size, name = SYMBOLS[key]
    require(symbols.get(name) == pc, f"{key} symbol or PC differs")
    end = min((p for p in symbols.values() if p > pc), default=len(code))
    require(pc % 4 == 0 and size % 4 == 0 and pc + size == end <= len(code),
            f"{key} symbol extent differs")
    words = struct.unpack_from(f"<{size // 4}I", code, pc)
    targets = {symbol: target for target, (_, _, symbol) in SYMBOLS.items()}
    sites = []
    for i, word in enumerate(words):
        target = calls.get(pc + 4*i)
        if target is None:
            require(word >> 26 != 37, f"{key} missing BR26 at word {i}")
            continue
        require(word == 0x94000000, f"{key} unexpected BR26 instruction or addend")
        require(target in targets and symbols.get(target) == SYMBOLS[targets[target]][0],
                f"{key} unexpected BR26 destination")
        sites.append((i, targets[target]))
    return Region(key, pc, words, tuple(sites))


def archive(deps: Path) -> dict[str, Region]:
    """Check all archive and member digests before parsing their objects."""
    regions = {}
    for archive_name, digest in ARCHIVES.items():
        path = deps / archive_name
        with path.open("rb") as f:
            require(hashlib.file_digest(f, "sha256").hexdigest() == digest,
                    f"{archive_name} archive SHA-256 differs")
        members = subprocess.check_output(["ar", "-t", str(path)], text=True).splitlines()
        for name, (lib, sha, keys) in MEMBERS.items():
            if lib != archive_name:
                continue
            require(members.count(name) == 1, f"expected one copy of {name}")
            data = subprocess.check_output(["ar", "-p", str(path), name])
            require(hashlib.sha256(data).hexdigest() == sha, f"{name} member SHA-256 differs")
            text = text_section(data)
            for key in keys:
                require(key not in regions, f"repeated provider {key}")
                regions[key] = extract(key, *text)
    require(regions.keys() == SYMBOLS.keys(), "incomplete provider archives")
    return regions


def check(source: str, guard: str, records: dict[str, Region]) -> None:
    """Match code to Lean and each Core import to the provider's exact Rust name."""
    require(records.keys() == RETAINED.keys() == SYMBOLS.keys(), "wrong provider set")
    for key, record in records.items():
        pc, size, _ = SYMBOLS[key]
        require(record.owner == key and record.pc == pc and len(record.words)*4 == size,
                f"{key} owner, PC or extent differs")
        require(record.words == RETAINED[key].words, f"{key} words differ")
        expected = ((9, "sliceIndex"),) if key == "sliceGet" else ()
        require(record.calls == expected, f"{key} BR26 relocations differ")
        require(tuple(i for i, w in enumerate(record.words) if w >> 26 == 37)
                == tuple(i for i, _ in record.calls), f"{key} BL slots differ")
        lean_region(source, key, record)
    require(records["sliceGet"].words[9] == 0x94000000, "unexpected sliceGet BR26 addend")
    imports = {}
    for key, part in caller.GUARD_REGIONS.items():
        require(caller.RETAINED.get(key) == part, f"Core caller record for {key} differs")
        lean_region(guard, key, part)
        for i, target in part.calls:
            if target in caller.EXTERNAL:
                require(part.words[i] == 0x94000000, f"unexpected {key} import addend")
                imports[key, i] = target
    require(imports == IMPORTS, "Core guard relocation sites differ")
    for key in imports.values():
        require(caller.EXTERNAL[key] == SYMBOLS[key][2], f"Core import symbol for {key} differs")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare the retained records to Lean (default)")
    parser.add_argument("--deps", type=Path, help="directory holding the three pinned dependency archives")
    parser.add_argument("--lean", type=Path, default=LEAN, help="FastpqDispatchProviderWords.lean path")
    parser.add_argument("--guard", type=Path, default=caller.GUARD, help="FastpqDispatchGuardWords.lean path")
    args = parser.parse_args()
    records = archive(args.deps) if args.deps else RETAINED
    check(args.lean.read_text(encoding="utf-8"), args.guard.read_text(encoding="utf-8"), records)
    if args.deps:
        for name, sha in ARCHIVES.items():
            print(name, "archive SHA-256", sha)
        for name, (_, sha, _) in MEMBERS.items():
            print(name, "member SHA-256", sha)
    words = sum(len(r.words) for r in records.values())
    print(f"Matched {words} arm64 words in {len(records)} provider routines, "
          f"{len(IMPORTS)} Core imports and 1 provider BR26 site.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(error) from error
