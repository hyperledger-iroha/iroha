#!/usr/bin/env python3
"""Check the two successful arm64 returns from the signed transaction memo.

Use --check for retained words and optionally --rlib CORE --deps DIR for
the Mach-O members. The two page pairs at expectEntry slots 9–10 and
13–14 supply the panic message and caller location. Check their relocation
records but leave their addresses unresolved. Neither is read on success.
"""
from __future__ import annotations

import argparse
import hashlib
from pathlib import Path
import struct
import subprocess

import fastpq_dispatch_digest as digest
from fastpq_dispatch_caller import Region, lean_region, require
from fastpq_dispatch_unwind import BR26, PAGE21, PAGEOFF12, tables

LEAN = digest.LEAN.with_name("FastpqDispatchExpectWords.lean")
CORE_MEMBER = "iroha_core-aa629c114475be66.iroha_core.80b1b2bda50e9dfa-cgu.0.rcgu.o"
MODEL_ONE = "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.1.rcgu.o"
MODEL_TWO = "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.2.rcgu.o"
MEMBERS = {
    CORE_MEMBER: (digest.CORE, digest.MEMBERS[CORE_MEMBER][1],
                  ("entryHash", "txHash", "expectEntry", "memo")),
    MODEL_ONE: (digest.MODEL, digest.MEMBERS[MODEL_ONE][1], ("asTx", "fromEntry")),
    MODEL_TWO: (digest.MODEL, "672bc0575e2723902cee7250f8593d4a499210de8fa05c701dea51545c2087bd",
                ("result",)),
}
SYMBOLS = {
    **{key: digest.SYMBOLS[key] for key in ("entryHash", "txHash", "fromEntry")},
    "expectEntry": (0x888991c, 76,
        "__RNvMsl_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtNtB5_5model17SignedTransactio"
        "n22expect_entrypoint_hashCsb32dOSuatMk_10iroha_core"),
    "memo": (0x8889968, 32,
        "__RNvMsl_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtNtB5_5model17SignedTransactio"
        "n24memoized_entrypoint_hashCsb32dOSuatMk_10iroha_core"),
    "asTx": (0x34c164, 20,
        "__RNvMsy_NtCsaPo5h3gMRik_12iroha_crypto4hashINtB5_6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_mode"
        "l11transaction6signed5model17SignedTransactionE22from_untyped_uncheckedBZ_"),
    "result": (0x278640, 192,
        "__RNvMNtCs3bJEMBXHbwl_4core6resultINtB2_6ResultINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashOfNtNt"
        "NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntrypointENtNtCsjqhW"
        "WlAsSQy_6norito4core5ErrorE6expectB1y_"),
}
# Slot of ADRP, section number, unlinked address and nlist name.
PAGES = (
    (9, 3, 0xb01cdbb, "l_anon.cadc0ecd4b62d6dd6dfab397da70d98a.28798"),
    (13, 5, 0xb28a930, "l_anon.cadc0ecd4b62d6dd6dfab397da70d98a.62375"),
)
RETAINED = {
    "entryHash": Region("entryHash", 0x88898f0, (
        0xa9bf7bfd, 0x910003fd, 0x94000000, 0xa8c17bfd, 0xd65f03c0,
    ), ((2, "expectEntry"),)),
    "txHash": Region("txHash", 0x8889988, (
        0xd10203ff, 0xa9077bfd, 0x9101c3fd, 0xf90003e8, 0x910043e8, 0x94000000, 0x3dc007e0,
        0xd10083a0, 0x3c9e03a0, 0x3dc00be0, 0x3c9f03a0, 0x9100c3e8, 0xf90007e8, 0x94000000,
        0xf94003e8, 0xf94007e0, 0x94000000, 0xa9477bfd, 0x910203ff, 0xd65f03c0,
    ), ((5, "expectEntry"), (13, "fromEntry"), (16, "asTx"))),
    "expectEntry": Region("expectEntry", 0x888991c, (
        0xd10203ff, 0xa9077bfd, 0x9101c3fd, 0xf90003e8, 0x910043e8, 0xf90007e8, 0x94000000,
        0xf94003e8, 0xf94007e0, 0x90000001, 0x91000021, 0x52800649, 0xaa0903e2, 0x90000003,
        0x91000063, 0x94000000, 0xa9477bfd, 0x910203ff, 0xd65f03c0,
    ), ((6, "memo"), (15, "result"))),
    "asTx": Region("asTx", 0x34c164, (
        0x3dc00000, 0x3d800100, 0x3dc00400, 0x3d800500, 0xd65f03c0,
    )),
    "expectTest": Region("result", 0x278640, (
        0xd102c3ff, 0xa90a7bfd, 0x910283fd, 0xf90007e8, 0xf9000be0, 0xf9000fe1, 0xf90013e2,
        0xf90017e3, 0x39400008, 0x53001d08, 0x7103fd08, 0x9a9f07e8, 0x37000048, 0x1400000f,
    )),
    "expectReturn": Region("result", 0x2786b0, (
        0xf94007e8, 0xf9400be9, 0x3cc01120, 0x3d800100, 0x3cc11120, 0x3d800500, 0xa94a7bfd,
        0x9102c3ff, 0xd65f03c0,
    )),
    "fromEntry": digest.RETAINED["fromEntry"],
}


def check_member(data: bytes, keys: tuple[str, ...], records: dict[str, Region]) -> None:
    """Match symbol extents and all covered text relocations, including page operands."""
    code, relocations, symbols, start, end = tables(data)

    def name(offset: int) -> str:
        stop = data.find(b"\0", start + offset, end)
        require(stop >= 0, "unterminated return symbol")
        return data[start+offset:stop].decode("utf-8")

    owners = {SYMBOLS[k][0]: k for k in keys}
    definitions = {}
    starts = {len(code)}
    for i, (offset, ty, sec, _, pc) in enumerate(struct.iter_unpack("<IBBHQ", symbols)):
        if sec != 1 or ty & 14 != 14:
            continue
        starts.add(pc)
        key = owners.get(pc)
        if key and name(offset) == SYMBOLS[key][2]:
            require(key not in definitions, f"duplicate return symbol {key}")
            definitions[key] = i
    require(definitions.keys() == set(keys), "missing return symbol")
    for key in keys:
        pc, size, _ = SYMBOLS[key]
        require(pc+size <= len(code) and min(v for v in starts if v > pc) == pc+size,
                f"{key} extent differs")

    covered = set()
    required = {}
    for key, r in records.items():
        if r.owner not in keys:
            continue
        require(struct.unpack_from(f"<{len(r.words)}I", code, r.pc) == r.words,
                f"{key} return words differ")
        covered.update(r.pc + 4*i for i in range(len(r.words)))
        for i, target in r.calls:
            required[r.pc + 4*i] = (BR26, target)
    if "expectEntry" in keys:
        for i, section, addr, label in PAGES:
            pc = SYMBOLS["expectEntry"][0] + 4*i
            for at, kind in ((pc, PAGE21), (pc+4, PAGEOFF12)):
                required[at] = (kind, (section, addr, label))
    for pc, info in struct.iter_unpack("<II", relocations):
        if pc & ~3 not in covered:
            continue
        require(pc in required, "unexpected or duplicate return relocation")
        kind, target = required.pop(pc)
        idx = info & 0xffffff
        require(info >> 24 == kind and (idx+1)*16 <= len(symbols), "invalid return relocation")
        offset, ty, sec, _, addr = struct.unpack_from("<IBBHQ", symbols, idx*16)
        if kind != BR26:
            require(ty == 14 and (sec, addr, name(offset)) == target, "wrong diagnostic page")
        elif target in definitions:
            require(idx == definitions[target], f"wrong local {target} branch")
        else:
            require((ty, sec, addr, name(offset)) == (1, 0, 0, SYMBOLS[target][2]),
                    f"wrong imported {target} branch")
    require(not required, "missing return relocation")


def archive(core: Path, deps: Path) -> None:
    """Check the exact two archives and their three defining members."""
    for lib, path in ((digest.CORE, core), (digest.MODEL, deps / digest.MODEL)):
        with path.open("rb") as reader:
            sha = hashlib.file_digest(reader, "sha256").hexdigest()
        require(sha == digest.ARCHIVES[lib], f"{lib} SHA-256 differs")
        members = subprocess.check_output(["ar", "-t", str(path)], text=True).splitlines()
        print(lib, "archive SHA-256", sha)
        for member, (owner, expected, keys) in MEMBERS.items():
            if owner != lib:
                continue
            require(members.count(member) == 1, f"expected one copy of {member}")
            data = subprocess.check_output(["ar", "-p", str(path), member])
            require(hashlib.sha256(data).hexdigest() == expected, f"{member} SHA-256 differs")
            check_member(data, keys, RETAINED)
            print(member, "member SHA-256", expected)
            del data


def check(source: str, shared: str, records: dict[str, Region]) -> None:
    """Pin the shared conversion and distinguish its identical transaction counterpart."""
    require(records.keys() == RETAINED.keys(), "wrong return record set")
    for key, expected in RETAINED.items():
        r = records[key]
        pc, size, _ = SYMBOLS[expected.owner]
        require(r == expected, f"{key} return record differs")
        require(pc <= r.pc and r.pc + 4*len(r.words) <= pc+size, f"{key} leaves symbol")
        require(tuple(i for i, w in enumerate(r.words) if w >> 26 == 37) ==
                tuple(i for i, _ in r.calls) and all(r.words[i] == 0x94000000 for i, _ in r.calls),
                f"unexpected {key} BL slots")
        lean_region(shared if key == "fromEntry" else source, key, r)
    test, result = records["expectTest"], records["expectReturn"]
    require(test.pc + 4*(13 + (test.words[13] & 0x3ffffff)) == result.pc,
            "success branch misses the result copy")
    require(records["fromEntry"].words == records["asTx"].words, "different conversion bodies")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--rlib", type=Path)
    parser.add_argument("--deps", type=Path)
    parser.add_argument("--lean", type=Path, default=LEAN)
    args = parser.parse_args()
    if bool(args.rlib) != bool(args.deps):
        parser.error("archive replay requires both --rlib FILE and --deps DIR")
    if not args.check and not args.rlib:
        parser.error("select --check or provide both archives")
    check(args.lean.read_text(encoding="utf-8"), digest.LEAN.read_text(encoding="utf-8"), RETAINED)
    if args.rlib:
        archive(args.rlib, args.deps)
    print("Matched 6 return windows, 72 arm64 words and 6 BR26 sites plus the shared 5-word conversion.")


if __name__ == "__main__":
    main()
