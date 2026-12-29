#!/usr/bin/env python3
"""Compare the three arm64 lifecycle digest checks with the retained objects.

Run --check for the Lean and relocation checks. Add --rlib CORE --deps DIR
to extract the three original Mach-O members from the pinned Core archive
and the data-model dependency in DIR. Member PCs are local to each object.
The production of the input digests and the execution of the memcmp import
are outside these windows.
"""
from __future__ import annotations

import argparse
from bisect import bisect_right
import hashlib
from pathlib import Path
import re
import struct
import subprocess

import fastpq_dispatch_caller as caller
from fastpq_dispatch_caller import Region, lean_region, require
from fastpq_dispatch_unwind import BR26, tables

LEAN = caller.CAPTURE.with_name("FastpqDispatchDigestWords.lean")
CORE = "libiroha_core-aa629c114475be66.rlib"
MODEL = "libiroha_data_model-969841f2343406f5.rlib"
ARCHIVES = {
    CORE: "7de6bd516447baec2fe5c003df9dbb4afae7bdd3484d91bceae9996118a28f58",
    MODEL: "c0f0679a76867bcc80555353bb13fffbeb4366691bc53c52e9ccd5771c4e8162",
}
# Each entry specifies the archive, member digest and defined symbols.
MEMBERS = {
    "iroha_core-aa629c114475be66.iroha_core.80b1b2bda50e9dfa-cgu.0.rcgu.o": (
        CORE,
        "8d8bf484e79e484b3522d5ae74afd39ef2579962b1fad48155d2f1110bca626e",
        ("entryNe", "txNe", "entryEq", "origin", "entryHash", "txHash"),
    ),
    "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.1.rcgu.o": (
        MODEL,
        "dc90a68d869d46fd34abfbfaa6c040a7800e0d2989690eb9ef8a5f592b946d7f",
        ("fromEntry", "entryBytes", "txBytes", "callBytes"),
    ),
    "iroha_data_model-969841f2343406f5.iroha_data_model.9ad202fae5de36cf-cgu.4.rcgu.o": (
        MODEL,
        "9044c3d2bd0ad0bc704d4c01073eae3a956b9697442bea3b93e1232bf6537012",
        ("callNe", "txEq", "callEq"),
    ),
}
EXTERNAL = {"memcmp": "_memcmp"}
SYMBOLS = {
    "entryNe": (0xa6d34d8, 24,
        "__RNvYINtNtCs3bJEMBXHbwl_4core6option6OptionINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashOfNtNtN"
        "tNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntrypointEENtNtB7_3"
        "cmp9PartialEq2neCsb32dOSuatMk_10iroha_core"),
    "txNe": (0xa6d34c0, 24,
        "__RNvYINtNtCs3bJEMBXHbwl_4core6option6OptionINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashOfNtNtN"
        "tNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model17SignedTransactionEENtNtB7_3cmp9"
        "PartialEq2neCsb32dOSuatMk_10iroha_core"),
    "entryEq": (0xa1228c8, 128,
        "__RNvXsf_NtCs3bJEMBXHbwl_4core6optionINtB5_6OptionINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashO"
        "fNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntrypointEENt"
        "NtB7_3cmp9PartialEq2eqCsb32dOSuatMk_10iroha_core"),
    "fromEntry": (0x8ae51c, 20,
        "__RNvXsi_NtCsaPo5h3gMRik_12iroha_crypto4hashNtB5_4HashINtNtCs3bJEMBXHbwl_4core7convert4FromINt"
        "B5_6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model21TransactionEntry"
        "pointEE4fromB1K_"),
    "callNe": (0x8ffdec, 24,
        "__RNvYINtNtCs3bJEMBXHbwl_4core6option6OptionNtNtCsaPo5h3gMRik_12iroha_crypto4hash4HashENtNtB7_"
        "3cmp9PartialEq2neCsdi6w82ZXvHL_16iroha_data_model"),
    "txEq": (0x852938, 128,
        "__RNvXsf_NtCs3bJEMBXHbwl_4core6optionINtB5_6OptionINtNtCsaPo5h3gMRik_12iroha_crypto4hash6HashO"
        "fNtNtNtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signed5model17SignedTransactionEENtNtB7"
        "_3cmp9PartialEq2eqB1B_"),
    "entryBytes": (0x8ecb1c, 36,
        "__RNvXsp_NtCsaPo5h3gMRik_12iroha_crypto4hashINtB5_6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_mo"
        "del11transaction6signed5model21TransactionEntrypointENtNtCs3bJEMBXHbwl_4core3cmp9PartialEq2eqB"
        "Z_"),
    "callEq": (0x852f08, 128,
        "__RNvXsf_NtCs3bJEMBXHbwl_4core6optionINtB5_6OptionNtNtCsaPo5h3gMRik_12iroha_crypto4hash4HashEN"
        "tNtB7_3cmp9PartialEq2eqCsdi6w82ZXvHL_16iroha_data_model"),
    "txBytes": (0x8ecaf8, 36,
        "__RNvXsp_NtCsaPo5h3gMRik_12iroha_crypto4hashINtB5_6HashOfNtNtNtNtCsdi6w82ZXvHL_16iroha_data_mo"
        "del11transaction6signed5model17SignedTransactionENtNtCs3bJEMBXHbwl_4core3cmp9PartialEq2eqBZ_"),
    "callBytes": (0x7d3670, 36,
        "__RNvXsM_NtCsaPo5h3gMRik_12iroha_crypto4hashNtB5_4HashNtNtCs3bJEMBXHbwl_4core3cmp9PartialEq2eq"
        "Csdi6w82ZXvHL_16iroha_data_model"),
    "origin": (0x66f1a58, 728,
        "__RNvMNtNtCsb32dOSuatMk_10iroha_core5state17trigger_lifecycleNtB4_16StateTransaction31direct_t"
        "rigger_lifecycle_origin"),
    "entryHash": (0x88898f0, 20,
        "__RNvMsl_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtNtB5_5model17SignedTransact"
        "ion18hash_as_entrypointCsb32dOSuatMk_10iroha_core"),
    "txHash": (0x8889988, 80,
        "__RNvMsl_NtNtCsdi6w82ZXvHL_16iroha_data_model11transaction6signedNtNtB5_5model17SignedTransact"
        "ion4hashCsb32dOSuatMk_10iroha_core"),
}

RETAINED = {
    "entryPrep": Region("origin", 0x66f1be8, (
        0xf9402fe8, 0x5284d6a9, 0x8b090100, 0x910297e1, 0x3cc853e0, 0x3c801020, 0x3cc953e0,
        0x3c811020, 0x52800028, 0x390297e8, 0x94000000,
    ), ((10, "entryNe"),)),
    "callPrep": Region("origin", 0x66f1c1c, (
        0xf94017e8, 0xf9402fe9, 0x5284d28a, 0x8b0a0129, 0xf9000be9, 0x3cc853e0, 0xd10143a0,
        0x3c869100, 0x3cc953e0, 0x3c879100, 0xd102e7a8, 0x94000000, 0xf94017e8, 0xf9400be0,
        0x91031be1, 0x3cd473a0, 0x3c801020, 0x3dc00500, 0x3c811020, 0x52800028, 0x39031be8,
        0x94000000,
    ), ((11, "fromEntry"), (21, "callNe"))),
    "txPrep": Region("origin", 0x66f1c7c, (
        0xf9401fe0, 0xf9402fe8, 0x5284dac9, 0x8b090108, 0xf90007e8, 0xd101e3a8, 0x94000000,
        0xf94017e8, 0xf94007e0, 0xd10267a1, 0x3cc41100, 0x3c801020, 0x3cc51100, 0x3c811020,
        0x52800028, 0x381673a8, 0x94000000,
    ), ((6, "txHash"), (16, "txNe"))),
    "entryNe": Region("entryNe", 0xa6d34d8, (
        0xa9bf7bfd, 0x910003fd, 0x94000000, 0x52000000, 0xa8c17bfd, 0xd65f03c0,
    ), ((2, "entryEq"),)),
    "callNe": Region("callNe", 0x8ffdec, (
        0xa9bf7bfd, 0x910003fd, 0x94000000, 0x52000000, 0xa8c17bfd, 0xd65f03c0,
    ), ((2, "callEq"),)),
    "txNe": Region("txNe", 0xa6d34c0, (
        0xa9bf7bfd, 0x910003fd, 0x94000000, 0x52000000, 0xa8c17bfd, 0xd65f03c0,
    ), ((2, "txEq"),)),
    "entryEq": Region("entryEq", 0xa1228c8, (
        0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xf90007e0, 0xf9000be1, 0x39400008, 0x37000048,
        0x14000005, 0xf9400be8, 0x39400108, 0x370001a8, 0x14000013, 0xf9400be8, 0x39400108,
        0xf2400108, 0x1a9f17e8, 0x381ff3a8, 0x14000001, 0x385ff3a8, 0x12000100, 0xa9427bfd,
        0x9100c3ff, 0xd65f03c0, 0xf9400be8, 0xf94007e9, 0x91000520, 0x91000501, 0x94000000,
        0x381ff3a0, 0x17fffff5, 0x381ff3bf, 0x17fffff3,
    ), ((27, "entryBytes"),)),
    "callEq": Region("callEq", 0x852f08, (
        0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xf90007e0, 0xf9000be1, 0x39400008, 0x37000048,
        0x14000005, 0xf9400be8, 0x39400108, 0x370001a8, 0x14000013, 0xf9400be8, 0x39400108,
        0xf2400108, 0x1a9f17e8, 0x381ff3a8, 0x14000001, 0x385ff3a8, 0x12000100, 0xa9427bfd,
        0x9100c3ff, 0xd65f03c0, 0xf9400be8, 0xf94007e9, 0x91000520, 0x91000501, 0x94000000,
        0x381ff3a0, 0x17fffff5, 0x381ff3bf, 0x17fffff3,
    ), ((27, "callBytes"),)),
    "txEq": Region("txEq", 0x852938, (
        0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xf90007e0, 0xf9000be1, 0x39400008, 0x37000048,
        0x14000005, 0xf9400be8, 0x39400108, 0x370001a8, 0x14000013, 0xf9400be8, 0x39400108,
        0xf2400108, 0x1a9f17e8, 0x381ff3a8, 0x14000001, 0x385ff3a8, 0x12000100, 0xa9427bfd,
        0x9100c3ff, 0xd65f03c0, 0xf9400be8, 0xf94007e9, 0x91000520, 0x91000501, 0x94000000,
        0x381ff3a0, 0x17fffff5, 0x381ff3bf, 0x17fffff3,
    ), ((27, "txBytes"),)),
    "entryBytes": Region("entryBytes", 0x8ecb1c, (
        0xa9bf7bfd, 0x910003fd, 0x52800408, 0xaa0803e2, 0x94000000, 0x71000008, 0x1a9f17e0,
        0xa8c17bfd, 0xd65f03c0,
    ), ((4, "memcmp"),)),
    "callBytes": Region("callBytes", 0x7d3670, (
        0xa9bf7bfd, 0x910003fd, 0x52800408, 0xaa0803e2, 0x94000000, 0x71000008, 0x1a9f17e0,
        0xa8c17bfd, 0xd65f03c0,
    ), ((4, "memcmp"),)),
    "txBytes": Region("txBytes", 0x8ecaf8, (
        0xa9bf7bfd, 0x910003fd, 0x52800408, 0xaa0803e2, 0x94000000, 0x71000008, 0x1a9f17e0,
        0xa8c17bfd, 0xd65f03c0,
    ), ((4, "memcmp"),)),
    "fromEntry": Region("fromEntry", 0x8ae51c, (
        0x3dc00000, 0x3d800100, 0x3dc00400, 0x3d800500, 0xd65f03c0,
    )),
}


def extract(data: bytes, keys: tuple[str, ...]) -> dict[str, Region]:
    """Resolve every covered relocation against this member's Mach-O nlist."""
    code, relocations, nlist, start, end = tables(data)
    wanted = {SYMBOLS[k][0]: k for k in keys}
    names = {name: key for key, (_, _, name) in SYMBOLS.items()}
    names.update({name: key for key, name in EXTERNAL.items()})

    def symbol(offset: int) -> str:
        stop = data.find(b"\0", start + offset, end)
        require(stop >= 0, "unterminated symbol")
        return data[start + offset:stop].decode("utf-8")

    starts = {len(code)}
    found = {}
    for i, (offset, ty, section, _, pc) in enumerate(struct.iter_unpack("<IBBHQ", nlist)):
        if section == 1 and ty & 14 == 14:
            starts.add(pc)
            key = wanted.get(pc)
            if key is not None and symbol(offset) == SYMBOLS[key][2]:
                require(key not in found, f"duplicate {key} symbol")
                found[key] = i
    require(found.keys() == set(keys), "wrong digest member symbols")
    boundaries = sorted(starts)
    for key in keys:
        pc, size, _ = SYMBOLS[key]
        require(pc < len(code) and boundaries[bisect_right(boundaries, pc)] == pc + size <= len(code),
                f"{key} extent differs")

    # Include the upstream hash_as_entrypoint BL, which is already counted in
    # DispatchGuardWords. Its result supplies both of the first two options.
    windows = {k: r for k, r in RETAINED.items() if r.owner in keys}
    slots = {r.pc + 4*i for r in windows.values() for i in range(len(r.words))}
    if "origin" in keys:
        entry_site = SYMBOLS["origin"][0] + 88*4
        slots.add(entry_site)
    sites = {}
    for pc, info in struct.iter_unpack("<II", relocations):
        if pc & ~3 not in slots:
            continue
        require(pc % 4 == 0 and info >> 24 == BR26 and pc not in sites, "unexpected digest relocation")
        idx = info & 0xffffff
        require((idx + 1)*16 <= len(nlist), "invalid relocation symbol index")
        offset, ty, section, _, addr = struct.unpack_from("<IBBHQ", nlist, idx*16)
        target = names.get(symbol(offset))
        require(target is not None, f"unknown digest BR26 target at {pc:#x}")
        if target in found:
            require(found[target] == idx, f"wrong local symbol for {target}")
        else:
            require((ty, section, addr) == (1, 0, 0), f"expected imported {target}")
        sites[pc] = target
    if "origin" in keys:
        require(sites.get(entry_site) == "entryHash" and
                struct.unpack_from("<I", code, entry_site)[0] == 0x94000000, "wrong entrypoint hash call")
    records = {}
    for key, r in windows.items():
        words = struct.unpack_from(f"<{len(r.words)}I", code, r.pc)
        calls = tuple((i, sites[r.pc + 4*i]) for i in range(len(words)) if r.pc + 4*i in sites)
        records[key] = Region(r.owner, r.pc, words, calls)
    return records


def archive(core: Path, deps: Path) -> dict[str, Region]:
    records = {}
    for lib, path in ((CORE, core), (MODEL, deps / MODEL)):
        with path.open("rb") as f:
            require(hashlib.file_digest(f, "sha256").hexdigest() == ARCHIVES[lib], f"{lib} SHA-256 differs")
        members = subprocess.check_output(["ar", "-t", str(path)], text=True).splitlines()
        for name, (owner, digest, keys) in MEMBERS.items():
            if owner != lib:
                continue
            require(members.count(name) == 1, f"expected one copy of {name}")
            data = subprocess.check_output(["ar", "-p", str(path), name])
            require(hashlib.sha256(data).hexdigest() == digest, f"{name} member SHA-256 differs")
            parts = extract(data, keys)
            require(records.keys().isdisjoint(parts), "duplicate digest window")
            records.update(parts)
            del data
    return records


def check(source: str, records: dict[str, Region]) -> None:
    """Bind each distinct instantiation, including the identical code bodies."""
    require(records.keys() == RETAINED.keys(), "wrong digest record set")
    for key in ("origin", "entryHash"):
        require(SYMBOLS[key] == caller.SYMBOLS[key], f"wrong Core {key} symbol")
    hash_pc = re.findall(r"^def txHashPC : Nat := (0x[0-9a-fA-F]+)$", source, re.M)
    require(len(hash_pc) == 1 and int(hash_pc[0], 16) == SYMBOLS["txHash"][0], "Lean txHashPC differs")
    for key, expected in RETAINED.items():
        r = records[key]
        start, size, _ = SYMBOLS[expected.owner]
        require((r.owner, r.pc) == (expected.owner, expected.pc), f"{key} owner or PC differs")
        require(start <= r.pc and r.pc + 4*len(r.words) <= start + size, f"{key} leaves symbol")
        if r.owner == key:
            require((r.pc, 4*len(r.words)) == (start, size), f"incomplete {key}")
        require(r.words == expected.words, f"{key} words differ")
        require(r.calls == expected.calls, f"{key} BR26 relocations differ")
        require(tuple(i for i, w in enumerate(r.words) if w >> 26 == 37) == tuple(i for i, _ in r.calls)
                and all(r.words[i] == 0x94000000 for i, _ in r.calls), f"unexpected {key} BL slots")
        lean_region(source, key, r)
    for label, offset, guard in (("entry", 100, "originEntryHash"), ("call", 113, "originCallHash"),
                                 ("tx", 137, "originTxHash")):
        r = records[label + "Prep"]
        require(r.pc == SYMBOLS["origin"][0] + 4*offset and
                r.pc + 4*len(r.words) == caller.RETAINED[guard].pc, f"{label} setup boundaries differ")
        require(r.calls[-1] == (len(r.words)-1, label + "Ne")
                and records[label + "Ne"].calls == ((2, label + "Eq"),)
                and records[label + "Eq"].calls == ((27, label + "Bytes"),)
                and records[label + "Bytes"].calls == ((4, "memcmp"),), f"wrong {label} equality chain")
    require(records["callPrep"].calls[0] == (11, "fromEntry")
            and records["txPrep"].calls[0] == (6, "txHash"), "wrong digest input calls")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare retained records to Lean")
    parser.add_argument("--rlib", type=Path, help="pinned iroha_core archive")
    parser.add_argument("--deps", type=Path, help="directory holding the pinned data-model archive")
    parser.add_argument("--lean", type=Path, default=LEAN, help="FastpqDispatchDigestWords.lean path")
    args = parser.parse_args()
    if bool(args.rlib) != bool(args.deps):
        parser.error("archive replay requires both --rlib FILE and --deps DIR")
    if not args.check and not args.rlib:
        parser.error("select --check or provide both archives")
    records = archive(args.rlib, args.deps) if args.rlib else RETAINED
    check(args.lean.read_text(encoding="utf-8"), records)
    if args.rlib:
        for name, sha in ARCHIVES.items():
            print(name, "archive SHA-256", sha)
        for name, (_, sha, _) in MEMBERS.items():
            print(name, "member SHA-256", sha)
    words = sum(len(r.words) for r in records.values())
    calls = [dest for r in records.values() for _, dest in r.calls]
    print(f"Matched {len(records)} digest windows, {words} arm64 words and {len(calls)} BR26 sites, "
          f"including {calls.count('memcmp')} memcmp calls.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(error) from error
