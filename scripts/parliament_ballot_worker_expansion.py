#!/usr/bin/env python3
"""Check the ordinary 32-byte key constructors in four retained ARM64 ballot workers.

Use the provider audit's --root. The source schedule, images and helper routines
are rechecked before counting. The subtotals exclude native and allocator
bodies, exceptions and other verifier work. No worker runs.
"""

from __future__ import annotations

import argparse
from collections import Counter
from pathlib import Path
import re
import struct
import sys

import parliament_ballot_worker_provider as provider
from parliament_ballot_exception_coverage import digest, parse_macho, require
from parliament_ballot_worker_provider import tls

# Little-endian instruction hashes for the inspected release images. The ARM
# loop and its exit are discontiguous. Clear only the two immediate fields of
# its constant address. For portable code clear BL displacements only. Each
# normalized target is checked separately. Offsets below are instruction indices.
ARM_PATH = "0c9655d6b467961dfe5a46cc5fed78ba385f7d2a3dba37e9abaafb280d1acbe9"
PORTABLE = {
    "ctor": (15, "3a9f83b24d12cb7df69acc9d4bc894f85a42ab7996ad4afa6be4d1d8de9a8a1a"),
    "schedule": (372, "d14039e9192da31ca3d830668bbe7d7ac228358ea04cf4f0edb612c4d2d7d78b"),
    "shift": (47, "320e6c2851f0dd322561b494a1cdcd1f4432fd8db7a2fd930528ecf4e94190aa"),
    "xor": (174, "28c5e2281b3e6b733d3efb616e95b22b79d857a1790e693871bd4035a23e28e1"),
}
CALLS = {"ctor": {14: "schedule"},
         "schedule": {14: "bzero", 22: "bits", 29: "bits", 34: "shift", 38: "sub", 54: "xor",
                      59: "shift", 62: "sub", 75: "xor", 364: "memcpy"}}
CONSTANTS = (1, 2, 4, 8, 16, 32, 64, 128, 27, 54)

# From publication of the data and vtable pointers to the ordinary return.
# The portable path branches over the invalid-length result at index 63.
RETURN_PATHS = {
    "accel": (0xa900a674, 0x39006268, 0x52800028, 0x39006668, 0x92800008, 0xf9000268,
              0x910f03ff, 0xa9437bfd, 0xa9424ff4, 0xa9416ffc, 0x6cc423e9, 0xd65f03c0),
    "portable": (0xa900a674, 0x39006268, 0x3900667f, 0x92800008, 0xf9000268, 0x14000002,
                 0x912703ff, 0xa9427bfd, 0xa9414ff4, 0xa8c36ffc, 0xd65f03c0),
}


def allocation_path(mode: str, ctor: bytes, addresses: dict, shim: bytes) -> dict:
    """Check the successful allocation, copy and return around the reviewed provider table."""
    require(mode in RETURN_PATHS and shim == struct.pack("<I", 0xd65f03c0),
            "unknown constructor or changed allocator shim")
    arm = mode == "accel"
    begin, store, end = (206, 262, 274) if arm else (15, 57, 69)
    require(len(ctor) >= end * 4, "truncated allocation path")
    words = struct.unpack_from(f"<{end}I", ctor)
    # The provider table audit separately checks ADRP, ADD and B to store.
    # This checks the two calls, allocation arguments, null branch, saved
    # pointer, memcpy from the expanded stack schedule and the 256-bit tag.
    for i, key in ((begin, "shim"), (begin + 3, "alloc"), (begin + 8, "memcpy")):
        delta = addresses[key] - (addresses["ctor"] + i * 4)
        require(-(1 << 27) <= delta < 1 << 27 and delta % 4 == 0
                and words[i] == 0x94000000 | ((delta // 4) & 0x3ffffff),
                f"constructor call target differs: {key}")
    alignment = 16 if arm else 8
    require(words[begin + 1:begin + 3] == (0x52807800, 0x52800001 | (alignment << 5))
            and words[begin + 4:begin + 8] == (0xb4000880 if arm else 0xb4000740, 0xaa0003f4,
                                              0x910003e1 if arm else 0x911803e1, 0x52807802)
            and words[begin + 9] == 0x52800048, "constructor allocation or copy changed")
    returned = tuple(words[i] for i in range(store, end) if i != 63)
    require(returned == RETURN_PATHS[mode], "provider return path changed")
    # The expansion checks bind the 13-instruction key length prefix.
    # Include it here along with the shim RET and the 13 instructions
    # from the shim call through the branch to the provider store.
    return {"constructor_overhead_instructions": 13 + 1 + 13 + len(returned),
            "box_requests": 1, "box_requested_bytes": 960, "box_memcpy_bytes": 960}


def arm_expansion(ctor: bytes, address: int, section: dict, binary: bytes) -> dict:
    """Follow only the AES-256 arm and validate the table loaded through x10."""
    require(len(ctor) >= 206 * 4, "short expansion path")
    words = list(struct.unpack_from("<206I", ctor))
    page, add = words[23:25]
    words[23] &= 0x9f00001f
    words[24] &= 0xffc003ff
    require(digest(struct.pack("<90I", *words[:54], *words[170:])) == ARM_PATH,
            "ARM expansion instructions changed")
    imm = ((page >> 29) & 3) | (((page >> 5) & 0x7ffff) << 2)
    pages = (imm & 0xfffff) - (imm & 0x100000)
    table = ((address + 4 * 23) & ~4095) + pages * 4096 + ((add >> 10) & 4095)
    offset = table - section["address"]
    start = section["offset"] + offset
    require(not section["zerofill"] and table % 4 == 0 and 0 <= offset <= section["size"] - 40
            and 0 <= start <= len(binary) - 40 and struct.unpack_from("<10I", binary, start) == CONSTANTS,
            "round constant table differs")
    # 0..12 checks key length. The loop uses x8=0..51 and x13=x8+8.
    # At index 47 the largest round-constant index is 56/8-1 = 6.
    path = list(range(13, 28))
    for i in range(8, 60):
        path.extend(range(37, 43))
        path.extend(range(28, 31) if i % 8 == 4 else range(43, 54 if i % 8 == 0 else 44))
        path.extend(range(31, 37))
    path.extend(range(170, 206))
    ops = Counter(words[i] & 0xfffffc00 for i in path)
    return {"instruction_visits": len(path), "sub_word_aese": ops[0x4e284800],
            "inverse_mix_columns": ops[0x4e287800]}


def check_portable_body(name: str, data: bytes, addresses: dict) -> None:
    """Require the reviewed guards, loops and loads as well as every BL target."""
    count, expected = PORTABLE[name]
    require(len(data) == count * 4, "wrong key routine size")
    normalized = bytearray(data)
    calls = {}
    for i, (word,) in enumerate(struct.iter_unpack("<I", data)):
        if word >> 26 == 0b100101:
            relative = (word & 0x1ffffff) - (word & 0x2000000)
            calls[i] = addresses[name] + 4 * (i + relative)
            struct.pack_into("<I", normalized, i * 4, 0x94000000)
    require(digest(normalized) == expected, "portable expansion instructions changed")
    require(calls == {i: addresses[key] for i, key in CALLS.get(name, {}).items()},
            "portable key routine target differs")


def portable_expansion() -> dict:
    """Count the checked schedule, including its four fixed-size Rust helpers."""
    # x24 goes from 0x80 to 0x3b0 by 0x88. Only the last iteration skips
    # the second half. Shift source indices 8..104 and XOR destinations
    # 16..112 all have eight words available. The adjustment loop exits
    # when x8 goes from 0xf0 to 0x3f0 by 0x100. The final copy is 960 bytes.
    path = (list(range(32)) + list(range(32, 79)) * 6 + list(range(32, 57)) + list(range(79, 92))
            + list(range(92, 216)) * 3 + list(range(216, 372)))
    calls = Counter(CALLS["schedule"][i] for i in path if i in CALLS["schedule"])
    helpers = sum(calls[k] * provider.BODIES[k][0] for k in ("bits", "sub"))
    helpers += sum(calls[k] * PORTABLE[k][0] for k in ("shift", "xor"))
    # Two constructor instructions (result pointer and BL) after the length test.
    return {"instruction_visits": 2 + len(path) + helpers,
            "memshift32": calls["shift"], "xor_columns": calls["xor"],
            "bitslices": calls["bits"], "sub_bytes": calls["sub"],
            "native_bzero_bytes": 960 * calls["bzero"], "native_memcpy_bytes": 960 * calls["memcpy"]}


def inspect(binary: bytes, disassembly: str, stubs: str, record: dict, mode: str) -> dict:
    """Use the provider proof's exact entries and bind the additional helper and stub addresses."""
    require(mode in tls.MODES and digest(binary) == record["binary_sha256"]
            and digest(disassembly.encode()) == record["disassembly_sha256"], "unexpected expansion image")
    addresses = {k: int(v, 16) for k, v in record["entries"].items()}
    image = parse_macho(binary)
    sections = image["sections"]
    text = sections["__TEXT", "__text"]
    starts = image["function_starts"]

    def body(key: str, size: int) -> bytes:
        pc = addresses[key]
        require(pc in starts, "missing expansion function start")
        end = starts[starts.index(pc) + 1] if pc != starts[-1] else text["address"] + text["size"]
        offset = text["offset"] + pc - text["address"]
        require(pc + size * 4 <= end and 0 <= offset <= len(binary) - size * 4, "expansion outside body")
        return binary[offset:offset + size * 4]

    def constructor(expansion: dict) -> dict:
        for key, name in (("shim", "__rust_no_alloc_shim_is_unstable_v2"), ("alloc", "__rust_alloc")):
            hits = re.findall(r"^([0-9a-f]+) <__rustc::" + name + r">:$", disassembly, re.M)
            require(len(hits) == 1 and int(hits[0], 16) in starts, "missing or ambiguous allocator entry")
            addresses[key] = int(hits[0], 16)
        require(len(set(addresses.values())) == len(addresses), "aliased constructor entries")
        ctor = body("ctor", 274 if mode == "accel" else 69)
        table = provider.provider_table(mode, binary, sections["__DATA_CONST", "__const"], ctor, addresses)
        require(table == record["provider_table"], "constructor provider binding differs")
        overhead = allocation_path(mode, ctor, addresses, body("shim", 1))
        return {**expansion, **overhead}

    if mode == "accel":
        return constructor(arm_expansion(body("ctor", 206), addresses["ctor"], sections["__TEXT", "__const"], binary))
    prefix = "aes::backends::soft::fixslice::"
    for key, suffix in (("schedule", "aes256::key_schedule"), ("shift", "utils::memshift32"),
                        ("xor", "utils::xor_columns")):
        label = re.escape(prefix + suffix + "::<u64>")
        hits = re.findall(r"^([0-9a-f]+) <" + label + r">:$", disassembly, re.M)
        require(len(hits) == 1, "ambiguous portable routine")
        addresses[key] = int(hits[0], 16)
    stub = sections["__TEXT", "__stubs"]
    zeros = [int(pc, 16) for pc in re.findall(r"^(0x[0-9a-f]+)\s+\d+\s+_bzero$", stubs, re.M)
             if stub["address"] <= int(pc, 16) < stub["address"] + stub["size"]]
    require(len(zeros) == 1, "missing or ambiguous bzero stub")
    addresses["bzero"] = zeros[0]
    require(len(set(addresses.values())) == len(addresses), "aliased expansion entries")
    for key, (size, _) in PORTABLE.items():
        check_portable_body(key, body(key, size), addresses)
    return constructor(portable_expansion())


def compose(mode: str, unit: dict, detail: dict) -> dict:
    """Compare counted operations with the source workload, then scale instruction visits."""
    path = detail["alternative_provider_paths"]["aarch64_aes" if mode == "accel" else "soft_u64"]
    calls = path["forward_key_schedule_calls"]
    require(calls == detail["provider_drops"] and calls > 0, "constructor count differs")
    totals = {k: v * calls for k, v in unit.items()}
    for key in (("sub_word_aese", "inverse_mix_columns") if mode == "accel"
                else ("memshift32", "xor_columns", "bitslices", "sub_bytes")):
        require(totals[key] == path["key_expansion"][key], "key operation count differs")
    return {"keys": calls, **totals}


def report(root: Path) -> dict:
    """Recompute all four provider paths before consuming their code and entry addresses."""
    inputs = {}
    tool = Path(__file__)
    for path in [tool, *(tool.with_name(name) for name in provider.TOOLS)]:
        tls.read_bound(path, inputs)
    cases = {c["row"] + "/" + c["role"]: c["backend"]["prg_detail"] for c in provider.schedule.report()["cases"]}
    # The provider verifies the memcpy stub and the two shared helpers.
    # Keep the same stub capture through both checks.
    for family in tls.WORKERS:
        for mode in tls.MODES:
            tls.read_bound(root / "stack" / family / mode / "raw/stubs.txt", inputs)
    records = provider.report(root)
    workers = {}
    for family, name in tls.WORKERS.items():
        for mode in tls.MODES:
            key = family + "/" + mode
            record = records["workers"][key]
            raw = root / "stack" / family / mode / "raw"
            binary = tls.read_bound(root / family / mode / name, inputs)
            disassembly = tls.read_bound(raw / "disassembly.txt", inputs).decode()
            stubs = tls.read_bound(raw / "stubs.txt", inputs)
            unit = inspect(binary, disassembly, stubs.decode(), record, mode)
            workers[key] = {"binary_sha256": digest(binary), "stubs_sha256": digest(stubs), "per_key": unit,
                            "ordinary_case_ceilings": {k: compose(mode, unit, cases[k])
                                                       for k in record["ordinary_case_ceilings"]}}
    for path in inputs:
        tls.read_bound(path, inputs)
    require(cases == {c["row"] + "/" + c["role"]: c["backend"]["prg_detail"]
                      for c in provider.schedule.report()["cases"]}, "key schedule changed")
    return {"workers": workers, "tool_sha256": {p.name: h for p, h in inputs.items() if p.parent == tool.parent},
            "proof_and_provider_sha256": records["proof_and_provider_sha256"],
            "boundary": "Successful ARM64 constructors for 32-byte keys. instruction_visits covers expansion. "
                        "constructor_overhead_instructions adds length dispatch through ordinary return outside "
                        "expansion. The table identifies the selected implementation assuming ordinary relocation, "
                        "trusted entry and stub labels and a valid ABI. Allocator and native bodies, dynamic "
                        "reachability, later pointer use and unwind costs are excluded.",
            "worker_executed": False, "actual_dispatch_verified": False, "independent_review": False,
            "production_qualified": False, "complete_workspace_certificate": False,
            "complete_native_cost_certificate": False}


def main(argv: list[str] | None = None) -> int:
    """Write a new receipt only after both modes of both workers agree."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        tls.save_json(args.output, report(args.root))
    except (OSError, KeyError, TypeError, ValueError, struct.error) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
