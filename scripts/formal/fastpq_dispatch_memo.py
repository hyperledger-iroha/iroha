#!/usr/bin/env python3
"""Check the arm64 entrypoint memo read in four Rust object members.

The three BL sites are imports. Resolve each by its mangled symbol and
check that symbol in the provider member. PCs are member-relative.
The cold computation and the placement of linked code are outside this check.
"""
from __future__ import annotations

import argparse
import hashlib
from pathlib import Path
import struct
import subprocess

from fastpq_dispatch_caller import Region, lean_region, require
import fastpq_dispatch_digest as digest
from fastpq_dispatch_unwind import BR26, tables

LEAN = digest.LEAN.with_name("FastpqDispatchMemoWords.lean")
K256 = "libk256-f5ab04f027641989.rlib"
ARCHIVES = {
    **digest.ARCHIVES,
    K256: "b56a3cfe9bef4e7b36549eddeeb032e8b60783d8a181018914ebdc3663667e3b",
}
# The forwarding routine and get_or_try_compute share the Core and
# data-model members already pinned by the three comparison windows.
CORE_OBJ = "iroha_core-aa629c114475be66.iroha_core.80b1b2bda50e9dfa-cgu.0.rcgu.o"
MODEL_OBJ = "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.4.rcgu.o"
MEMBERS = {
    CORE_OBJ: (digest.CORE, digest.MEMBERS[CORE_OBJ][1], "memoForward"),
    MODEL_OBJ: (digest.MODEL, digest.MEMBERS[MODEL_OBJ][1], "memoStart"),
    "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.7.rcgu.o": (
        digest.MODEL, "84e8385b37f5840c37d06c5bbff13818808c9a988043761e4c7b872f01a9b0ca", "onceGet"),
    "k256-f5ab04f027641989.k256.80d703991b5e4a0-cgu.066.rcgu.o": (
        K256, "72f2cd3feb74839976a86721c021932c0628c689c9abe5a116f58f22877012ff", "atomicStart"),
}

SYMBOLS = {
    "memoForward": (0x8889968, 32,
        "__RNvMsl_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtNtB5_5model17SignedTransacti"
        "on24memoized_entrypoint_hashCsb32dOSuatMk_10iroha_core"),
    "memoStart": (0x25e318, 416,
        "__RINvMsd_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtB6_18EntrypointHashMemo18ge"
        "t_or_try_computeNCNvMsl_B6_NtNtB6_5model17SignedTransaction24memoized_entrypoint_hash0EBa_"),
    "onceGet": (0x79a43c, 72,
        "__RNvMNtNtCsdnanKjkF2cC_3std4sync9once_lockINtB2_8OnceLockINtNtCsaPo5h3gMRik_12iroha_crypto4has"
        "h6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntrypoi"
        "ntEE3getB1J_"),
    "atomicStart": (0x0, 208,
        "__RINvNtNtCs3bJEMBXHbwl_4core4sync6atomic11atomic_loadOuECsGRwh1UrSRE_4k256"),
}

RETAINED = {
    "memoForward": Region("memoForward", 0x8889968, (
        0xa9bf7bfd, 0x910003fd, 0xaa0003e1, 0xaa0103e0, 0x91076000, 0x94000000,
        0xa8c17bfd, 0xd65f03c0), ((5, "memoStart"),)),
    "memoStart": Region("memoStart", 0x25e318, (
        0xa9be6ffc, 0xa9017bfd, 0x910043fd, 0xd10983ff, 0xd10303a9, 0xf90017e9,
        0xf9001be8, 0xf9001fe0, 0xf90023e1, 0x3818f3bf, 0x52800028, 0x3818f3a8,
        0x94000000, 0xf90027e0, 0x14000001, 0xf94027e8, 0xf1000108, 0x9a9f07e8,
        0x37000048, 0x1400000e, 0xf9401be9, 0xf94027e8, 0x3dc00100, 0x3d8017e0,
        0x3dc00500, 0x3d801be0, 0x3dc017e0, 0x3c801120, 0x3dc01be0, 0x3c811120,
        0x52801fe8, 0x39000128, 0x14000006), ((12, "onceGet"),)),
    "memoJoin": Region("memoStart", 0x25e3b0, (
        0x3858f3a8, 0x37000808, 0x1400003a)),
    "memoReturn": Region("memoStart", 0x25e4a0, (
        0x910983ff, 0xa9417bfd, 0xa8c26ffc, 0xd65f03c0)),
    "memoBack": Region("memoStart", 0x25e4b4, (
        0x17fffffb,)),
    "onceGet": Region("onceGet", 0x79a43c, (
        0xd10083ff, 0xa9017bfd, 0x910043fd, 0xf90003e0, 0x91008000, 0x52800041,
        0x94000000, 0xb4000080, 0x14000001, 0xf90007ff, 0x14000004, 0xf94003e8,
        0xf90007e8, 0x14000001, 0xf94007e0, 0xa9417bfd, 0x910083ff, 0xd65f03c0), ((6, "atomicStart"),)),
    "atomicStart": Region("atomicStart", 0x0, (
        0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xf90007e0, 0xaa0103e8, 0x92401d08,
        0xf9000be8, 0xb40001e8, 0x14000001, 0xf9400be8, 0xf1000508, 0x540001e0,
        0x14000001, 0xf9400be8, 0xf1000908, 0x54000240)),
    "atomicRead": Region("atomicStart", 0x84, (
        0xf94007e8, 0xf8bfc108, 0xf81f83a8, 0x1400000c)),
    "atomicReturn": Region("atomicStart", 0xc0, (
        0xf85f83a0, 0xa9427bfd, 0x9100c3ff, 0xd65f03c0)),
}


def extract(data: bytes, owner: str) -> dict[str, Region]:
    """Read the defining symbol, its extent and all sampled BR26 imports."""
    code, relocations, nlist, start, end = tables(data)
    base, size, expected = SYMBOLS[owner]

    def symbol(offset: int) -> bytes:
        stop = data.find(b"\0", start + offset, end)
        require(stop >= 0, "invalid memo symbol name")
        return data[start + offset:stop]

    count, limit = 0, len(code)
    for offset, ty, section, _, pc in struct.iter_unpack("<IBBHQ", nlist):
        if section == 1 and ty in (14, 15):
            if pc == base and symbol(offset) == expected.encode():
                require(owner == "memoForward" or ty == 15, f"local provider {owner}")
                count += 1
            if base < pc < limit:
                limit = pc
    require(count == 1 and limit == base + size, f"{owner} symbol or extent differs")

    windows = {k: r for k, r in RETAINED.items() if r.owner == owner}
    covered = {r.pc + 4*i for r in windows.values() for i in range(len(r.words))}
    imports = {name.encode(): k for k, (_, _, name) in SYMBOLS.items() if k != owner}
    sites = {}
    for pc, info in struct.iter_unpack("<II", relocations):
        if pc & ~3 not in covered:
            continue
        require(pc % 4 == 0 and info >> 24 == BR26 and pc not in sites, "unexpected memo relocation")
        index = (info & 0xffffff) * 16
        require(index + 16 <= len(nlist), "invalid memo symbol index")
        offset, ty, section, _, addr = struct.unpack_from("<IBBHQ", nlist, index)
        target = imports.get(symbol(offset))
        require(target is not None and (ty, section, addr) == (1, 0, 0), "unexpected memo import")
        sites[pc] = target

    records = {}
    for key, r in windows.items():
        words = struct.unpack_from(f"<{len(r.words)}I", code, r.pc)
        calls = tuple((i, sites[r.pc + 4*i]) for i in range(len(words)) if r.pc + 4*i in sites)
        records[key] = Region(owner, r.pc, words, calls)
    return records


def archive(core: Path, deps: Path) -> dict[str, Region]:
    """Pin the complete archives and the four members before comparing words."""
    records = {}
    for lib, sha in ARCHIVES.items():
        path = core if lib == digest.CORE else deps / lib
        with path.open("rb") as f:
            require(hashlib.file_digest(f, "sha256").hexdigest() == sha, f"{lib} SHA-256 differs")
        members = subprocess.check_output(["ar", "-t", str(path)], text=True).splitlines()
        for name, (library, member_sha, owner) in MEMBERS.items():
            if library != lib:
                continue
            require(members.count(name) == 1, f"expected one copy of {name}")
            data = subprocess.check_output(["ar", "-p", str(path), name])
            require(hashlib.sha256(data).hexdigest() == member_sha, f"{name} SHA-256 differs")
            part = extract(data, owner)
            require(records.keys().isdisjoint(part), f"duplicate memo member {name}")
            records.update(part)
            del data
    return records


def check(source: str, records: dict[str, Region]) -> None:
    """Match all retained PCs, words, and calls against the expected path."""
    require(records.keys() == RETAINED.keys(), "wrong memo window set")
    require(SYMBOLS["memoForward"][0] + 32 == digest.SYMBOLS["txHash"][0], "Core boundary differs")
    for key, expected in RETAINED.items():
        r = records[key]
        require((r.owner, r.pc) == (expected.owner, expected.pc), f"{key} owner or PC differs")
        start, size, _ = SYMBOLS[r.owner]
        require(start <= r.pc and r.pc + 4*len(r.words) <= start + size, f"{key} outside symbol")
        require(r.words == expected.words, f"{key} words differ")
        require(r.calls == expected.calls, f"{key} BR26 relocations differ")
        require(tuple(i for i, w in enumerate(r.words) if w >> 26 == 37) == tuple(i for i, _ in r.calls)
                and all(r.words[i] == 0x94000000 for i, _ in r.calls), f"unexpected {key} BL slots")
        lean_region(source, key, r)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare retained words and PCs with Lean")
    parser.add_argument("--rlib", type=Path, help="pinned Core archive")
    parser.add_argument("--deps", type=Path, help="directory with the data-model and k256 archives")
    parser.add_argument("--lean", type=Path, default=LEAN)
    args = parser.parse_args()
    if bool(args.rlib) != bool(args.deps):
        parser.error("archive replay requires both --rlib FILE and --deps DIR")
    if not args.check and not args.rlib:
        parser.error("select --check or provide the archives")
    records = archive(args.rlib, args.deps) if args.rlib else RETAINED
    check(args.lean.read_text(encoding="utf-8"), records)
    if args.rlib:
        for name, sha in ARCHIVES.items():
            print(name, "archive SHA-256", sha)
        for name, (_, sha, _) in MEMBERS.items():
            print(name, "member SHA-256", sha)
    words = sum(len(r.words) for r in records.values())
    calls = sum(len(r.calls) for r in records.values())
    print(f"Matched {len(records)} memo windows, {words} arm64 words and {calls} imported BR26 sites.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(error) from error
