#!/usr/bin/env python3
"""Reconcile the four ARM64 worker images with the ballot provider schedule.

Supply the parent of canonical/, charged/ and stack/. Read-only analysis of
retained release captures, with a fresh output file. The scope is ordinary
AES-256 encryption, Prg::fill and provider erasure under the stated dispatch
assumptions. No worker or compiler is launched. Counts are instruction visits,
without a time, stack or complete verification claim.
"""

from __future__ import annotations

import argparse
from collections import Counter
from pathlib import Path
import re
import struct
import sys

import parliament_ballot_verifier_schedule as schedule
import parliament_ballot_worker_tls as tls
from parliament_ballot_exception_coverage import digest, parse_macho, require

TOOLS = (*tls.TOOLS, "parliament_ballot_worker_provider.py", "parliament_ballot_verifier_schedule.py",
         "check_parliament_ballot_resource_accounting.py")
# Exact little-endian instructions through the ordinary RET. Clear only BL
# displacements. Every cleared destination is checked independently below.
# Keep local branch offsets and every operand, including loop counters, tail
# masks, length guards, vtable slot loads and BLR registers. Changed codegen
# needs a fresh path review. No instruction count is inferred from a symbol size.
BODIES = {
    "fill": (232, "036ed1470e8ff12412bf1805c70985a0e75b124f74ab691c12376237ef9cd180"),
    "drop": (6, "47eaf2a27237ef5ff240eb6fcfebae1db1cc4e43001ca056a2748d1462e2a02a"),
    "accel": (720, "31e1f76a7223d1965a5b4f3c26e49ac0724a396bf2aa888045e7a74bd460b462"),
    "load": (3, "e08e9b4eb9fa72a75bb302ff880cf84f4c48fdc811003faa95fb1ea51d5a7634"),
    "store": (3, "03644c9499a57327198f6cd07662de02fe54fa3f94027cd47cefa626de0d3fe8"),
    "portable": (70, "2f02cf4fc2c4cb9ad2de1d925b3056f63f9f3e523ca848516d1650d2f9dd4332"),
    "fix": (273, "2d2a2b18a28721558a3ea9eecdfffbed030887893499dad6b8d0504c7fb77478"),
    "bits": (175, "2ec83d872ea8f5595e349454e5bc7ab153c9a290bd833df287846b72f0a6db58"),
    "inverse": (191, "0d55c68340edffdd3dfd5adc4cc43ff167b486b689930140256f3ce911317ba5"),
    "sub": (149, "b80102f6cb7fc86ef5fc536b3be045ae85c933c9451e588b974485a7af496171"),
    "mix1": (122, "3396a44169605c9e50a09d6d157cb64713b989f0e58e448cbfe6415e494012f2"),
    "mix3": (122, "5b9e2c21fd99f61369a984851586cd1bf5d88e6fec3bd3f94ec5cb59718ea152"),
}
# Instruction indices are zero-based from the respective entry point.
CALLS = {
    "fill": {89: "memcpy"},
    "accel": {**dict.fromkeys(range(34, 70, 5), "load"), **dict.fromkeys(range(314, 371, 8), "store"),
              **dict.fromkeys(range(395, 672, 46), "load"), **dict.fromkeys(range(436, 713, 46), "store")},
    "portable": dict.fromkeys((16, 35, 48, 61), "fix"),
    "fix": {15: "bits", 29: "sub", 31: "mix1", 57: "sub", 147: "sub", 149: "mix3",
            162: "sub", 251: "sub", 265: "inverse"},
}


def checked_body(key: str, data: bytes, addresses: dict[str, int]) -> tuple[int, ...]:
    """Require exact local control and resolve every direct call, including backward BLs."""
    n, expected = BODIES[key]
    require(len(data) == 4 * n, f"{key} length changed")
    words = struct.unpack(f"<{n}I", data)
    calls = {}
    normalized = bytearray(data)
    for i, word in enumerate(words):
        if word >> 26 == 0b100101:
            displacement = (word & 0x1ff_ffff) - (word & 0x200_0000)
            calls[i] = addresses[key] + 4 * (i + displacement)
            struct.pack_into("<I", normalized, 4 * i, 0x94000000)
    require(digest(normalized) == expected, f"{key} instruction path changed")
    require(calls == {i: addresses[name] for i, name in CALLS.get(key, {}).items()},
            f"{key} direct call differs")
    return words


def provider_table(mode: str, data: bytes, section: dict, ctor: bytes, addresses: dict[str, int]) -> dict:
    """Follow the successful constructor ADRP/ADD and branch to the fat-pointer store."""
    accel = mode == "accel"
    i, store, alignment = (216, 262, 16) if accel else (25, 57, 8)
    require(len(ctor) >= 4 * (store + 1), "short provider constructor")
    words = struct.unpack_from(f"<{store + 1}I", ctor)
    # The allocation and copy widths are 960. The selected address pair
    # writes x9, then branches directly to stp x20, x9, [x19, #8].
    require((words[i-9], words[i-8], words[i-3], words[i-1]) ==
            (0x52807800, 0x52800001 | (alignment << 5), 0x52807802, 0x52800048),
            "constructor allocation, alignment or copy differs")
    adrp, add, branch = words[i:i+3]
    require(adrp & 0x9f00001f == 0x90000009 and add & 0xffc003ff == 0x91000129
            and branch == 0x14000000 | (store - i - 2) and words[store] == 0xa900a674,
            "unexpected provider address or store")
    imm = ((adrp >> 29) & 3) | (((adrp >> 5) & 0x7ffff) << 2)
    pages = (imm & 0xfffff) - (imm & 0x100000)
    table = ((addresses["ctor"] + i * 4) & ~4095) + pages * 4096 + ((add >> 10) & 4095)
    offset = table - section["address"]
    require(not section["zerofill"] and not table % 8 and 0 <= offset <= section["size"] - 32,
            "provider table outside __DATA_CONST,__const")
    start = section["offset"] + offset
    require(0 <= start <= len(data) - 32 and struct.unpack_from("<4Q", data, start) ==
            (addresses["drop"], 960, alignment, addresses[mode]), "provider table slots differ")
    return {"unslid_address": hex(table), "size": 960, "alignment": alignment,
            "drop_offset": 0, "encrypt_offset": 24}


def slice_counts(mode: str, blocks: int, words: tuple[int, ...]) -> dict:
    """Follow the checked entry, vector loop and unrolled tail for one nonempty slice."""
    require(mode in tls.MODES and type(blocks) is int and 1 <= blocks <= 8, "invalid provider slice")
    if mode == "accel":
        # lsr x8,x2,3 and x22=x2&7. Index 12 skips the vector path
        # on zero groups. The loop at 31..373 advances 128 bytes.
        # Index 374 skips an empty tail, then comparisons 1..6 exit
        # after each scalar block. Block seven falls through to 713.
        groups, tail = divmod(blocks, 8)
        end = (375, 439, 485, 531, 577, 623, 669, 713)[tail]
        path = [*range(374 if groups else 13), *range(374, end), *range(713, 720)]
        # AESE and AESMC have two variable vector-register fields.
        ops = Counter(words[i] & 0xfffffc00 for i in path)
        aese, aesmc = ops[0x4e284800], ops[0x4e286800]
        require((aese, aesmc) == (14 * blocks, 13 * blocks), "ARM AES operation count differs")
        pairs = Counter(CALLS["accel"][i] for i in path if i in CALLS["accel"])
        require(pairs == {"load": blocks, "store": blocks}, "block transfers disagree with slice")
        helpers = sum(BODIES[k][0] * n for k, n in pairs.items())
        fix_calls = 0
    else:
        # Index 11 skips setup and the loop (13..23) when x2>>2 is
        # zero. The remaining x2&3 singles exit at 24, 39, 52 or 64.
        groups, tail = divmod(blocks, 4)
        end = (25, 40, 53, 64)[tail]
        path = ([*range(13 if groups else 12)] + list(range(13, 24)) * groups
                + [*range(24, end), *range(64, 70)])
        fix_calls = sum(i in CALLS["portable"] for i in path)
        require(fix_calls == groups + tail, "fixslice calls disagree with groups and tail")
        # Fixslice starts x21 at zero. Three passes add 0x100 at 218,
        # then cmp x21,0x300 at 53 takes the exit from 54 to 220.
        # All guarded helpers receive length eight, skipping failure code.
        fix_path = [*range(27)] + list(range(27, 220)) * 3 + [*range(27, 55), *range(220, 273)]
        helper_calls = Counter(CALLS["fix"][i] for i in fix_path if i in CALLS["fix"])
        require(helper_calls["sub"] == 14, "fixslice round dispatch differs")
        helpers = fix_calls * (len(fix_path) + sum(BODIES[k][0] * n for k, n in helper_calls.items()))
        aese = aesmc = 0
    return {"parallel_calls": groups, "tail_single_calls": tail, "aese": aese, "aesmc": aesmc,
            "fixslice_calls": fix_calls, "entry_instructions": len(path),
            "helper_instructions": helpers, "encrypt_instructions": len(path) + helpers}


def compose(case: dict, mode: str, slices: list[dict]) -> dict:
    """Reconstruct fill lengths from the source shapes and charge one provider path."""
    backend = case["backend"]
    detail = backend["prg_detail"]
    hist = detail["encrypt_calls_by_slice_length_1_to_8"]
    counts = {k: sum(row[k] * n for row, n in zip(slices, hist, strict=True)) for k in slices[0]}
    provider = detail["alternative_provider_paths"]["aarch64_aes" if mode == "accel" else "soft_u64"]
    for k in ("parallel_calls", "tail_single_calls"):
        require(counts[k] == provider[k], "compiled and source batching differ")
    lanes = counts["aese"] if mode == "accel" else counts["fixslice_calls"] * 14 * 4
    require(lanes == provider["lane_rounds"], "compiled and source lane rounds differ")
    fills = detail["provider_drops"]
    full = detail["full_batches_in_place"]
    tails = detail["output_piece_copies"]
    tail_blocks = backend["prg"]["aes256_input_blocks_upper_bound"] - 8 * full
    # Only the 64-byte internal nodes have no full 128-byte batch.
    with_full = fills - backend["bounded_loops"]["internal_node_tests"]
    require(full + tails == sum(hist) and 0 <= with_full <= min(full, fills)
            and 0 <= tails <= fills and tails <= tail_blocks <= 8 * tails
            and sum(n * count for n, count in enumerate(hist, 1)) == 8 * full + tail_blocks,
            "inconsistent fill grouping")
    # Entry 0..24, optional slot load at 25 then 26..59 per batch.
    # Branch 60 skips to 218 for no tail. Otherwise 61..73 and
    # 81..221 surround the 74..80 loop. Epilogue 224..231.
    fill_visits = (34 * fills + with_full + 34 * full + 4 * (fills - tails)
                   + 154 * tails + 7 * tail_blocks)
    return {**counts, "fill_instructions": fill_visits, "indirect_encrypt_calls": full + tails,
            "excluded_memcpy_calls": tails, "excluded_memcpy_bytes": detail["output_copy_bytes"],
            "normal_drop_instructions": fills * (1 + 4 * 960 + 1), "drop_byte_stores": 960 * fills}


def inspect_paths(binary: bytes, disassembly: str, stubs: str, mode: str) -> tuple[dict, list[dict]]:
    """Locate function starts, then use image words for the correspondence checks."""
    require(mode in tls.MODES, "unknown mode")
    image = parse_macho(binary)
    starts = image["function_starts"]
    text = image["sections"]["__TEXT", "__text"]
    stub = image["sections"]["__TEXT", "__stubs"]
    names = {"fill": "<iroha_zkp_vole::prg::Prg>::fill",
             "ctor": "<iroha_zkp_vole::prg::Prg>::new" + ("_portable" if mode == "portable" else "")}
    provider = "iroha_zkp_vole::prg::accelerated::Aes256" if mode == "accel" else "aes::soft::Aes256"
    names[mode] = f"<{provider} as iroha_zkp_vole::prg::Encryptor>::encrypt"
    names["drop"] = f"core::ptr::drop_glue::<{provider}>"
    labels = [(int(a, 16), n) for a, n in re.findall(r"^([0-9a-f]+) <(.+)>:$", disassembly, re.M)]
    if mode == "accel":
        prefix = "aes::backends::aarch64_aes::"
        names.update(load=prefix + "utils::load_block", store=prefix + "utils::store_block")
    else:
        prefix = "aes::backends::soft::fixslice::"
        word = f"<u64 as {prefix}word::Word>::"
        names.update(fix=prefix + "aes256::encrypt::<u64>", bits=word + "bitslice",
                     inverse=word + "inv_bitslice", sub=prefix + "sbox::sub_bytes::<u64>",
                     mix1=prefix + "mix_columns::mix_columns_1::<u64>",
                     mix3=prefix + "mix_columns::mix_columns_3::<u64>")
    copies = [int(x, 16) for x in re.findall(r"^(0x[0-9a-f]+)\s+\d+\s+_memcpy$", stubs, re.M)
              if stub["address"] <= int(x, 16) < stub["address"] + stub["size"]]
    require(len(copies) == 1, "missing or ambiguous memcpy stub")
    addresses = {"memcpy": copies[0]}
    bodies = {}
    for key, name in names.items():
        hits = [address for address, label in labels if label == name]
        require(len(hits) == 1 and hits[0] in starts, f"missing or ambiguous {key} entry")
        address = addresses[key] = hits[0]
        end = starts[starts.index(address) + 1] if address != starts[-1] else text["address"] + text["size"]
        size = end - address if key == "ctor" else 4 * BODIES[key][0]
        require(address + size <= end, "body overlaps following entry")
        offset = text["offset"] + address - text["address"]
        bodies[key] = binary[offset:offset + size]
    require(len(set(addresses.values())) == len(addresses), "aliased provider entries")
    table = provider_table(mode, binary, image["sections"]["__DATA_CONST", "__const"], bodies["ctor"], addresses)
    words = {key: checked_body(key, b, addresses) for key, b in bodies.items() if key != "ctor"}
    return ({"entries": {k: hex(a) for k, a in addresses.items()}, "provider_table": table,
             "body_sha256": {k: digest(b) for k, b in bodies.items()},
             "indirect_fill_sites": [hex(addresses["fill"] + 4 * i) for i in (56, 85)]},
            [slice_counts(mode, n, words[mode]) for n in range(1, 9)])


def match_source(root: Path, family: str, mode: str, expected: dict, inputs: dict[Path, str]) -> None:
    """Require the scheduled proof, provider and release input subset in each build receipt."""
    folder = root / family
    if family == "canonical":
        folder /= mode
    build = tls.strict_json(tls.read_bound(folder / "build.json", inputs).decode())
    if family == "canonical":
        raw = tls.read_bound(folder / "source.sha256", inputs)
        require(digest(raw) == build["source_manifest_sha256"], "canonical build source manifest changed")
        source = {}
        for line in raw.decode().splitlines():
            sha, path = line.split("  ", 1)
            require(path and path not in source and re.fullmatch("[a-f0-9]{64}", sha),
                    "invalid or repeated source manifest entry")
            source[path] = sha
    else:
        source = build["started_source_sha256"]
    require(isinstance(source, dict) and expected and all(source.get(k) == v for k, v in expected.items()),
            "worker proof or provider inputs differ from schedule")


def report(root: Path) -> dict:
    """Match four independent captures and compose one provider alternative per worker."""
    inputs = {}
    for name in TOOLS:
        tls.read_bound(Path(__file__).with_name(name), inputs)
    workload = schedule.report()
    inventory = schedule.model.reviewed_source_inventory(schedule.ROOT)
    require(inventory["aggregate_sha256"] == workload["source"]["proof_and_provider_sha256"],
            "schedule inputs changed")
    workers = {}
    for family, binary in tls.WORKERS.items():
        for mode in tls.MODES:
            identity = tls.inspect_worker(root, family, mode, inputs)
            match_source(root, family, mode, inventory["files"], inputs)
            raw = root / "stack" / family / mode / "raw"
            image, slices = inspect_paths(tls.read_bound(root / family / mode / binary, inputs),
                                          tls.read_bound(raw / "disassembly.txt", inputs).decode(),
                                          tls.read_bound(raw / "stubs.txt", inputs).decode(), mode)
            cases = {case["row"] + "/" + case["role"]: compose(case, mode, slices)
                     for case in workload["cases"]
                     if family == "charged" or (case["row"], case["role"]) == ("candidate", "vote")}
            require(len(cases) == (4 if family == "charged" else 1), "unexpected source cases")
            workers[family + "/" + mode] = {
                **{k: identity[k] for k in ("binary_sha256", "build_record_sha256", "stack_audit_sha256",
                                            "image_binding_sha256", "worker_root", "worker_address")},
                "disassembly_sha256": inputs[raw / "disassembly.txt"], **image,
                "slice_lengths_1_to_8": slices, "ordinary_case_ceilings": cases,
            }
    require(len({row["binary_sha256"] for row in workers.values()}) == 4, "duplicate worker image")
    require(inventory == schedule.model.reviewed_source_inventory(schedule.ROOT), "source inputs changed")
    for path in inputs:
        tls.read_bound(path, inputs)
    return {
        "schema": "parliament-arm64-worker-provider-v1",
        "tool_sha256": {name: inputs[Path(__file__).with_name(name)] for name in TOOLS},
        "proof_and_provider_sha256": inventory["aggregate_sha256"],
        "matched_source_files_per_build": len(inventory["files"]),
        "workers": workers, "inputs_unchanged": True, "worker_executed": False,
        "scope": "Ordinary instruction visits in Prg::fill, provider encryption and provider drop. "
                 "Entry and helper instructions are included in encrypt_instructions.",
        "assumptions": [
            "The trusted local stack captures identify the function labels and native memcpy stub.",
            "The scheduled fill sizes and normal drops arrive through source callers with a valid ABI.",
            "The reviewed successful constructor path supplies its unslid table after ordinary relocation. "
            "The box and both indirect call sites retain this provider. Accel assumes ARM AES selection.",
        ],
        "excluded": ["worker-to-provider reachability, runtime dispatch and alternate CPU paths",
                     "constructor work, key expansion, allocations, box release and native memcpy body",
                     "other verifier code, exceptions, unwinding, loader and timing"],
        "actual_dispatch_verified": False, "complete_native_cost_certificate": False,
        "complete_workspace_certificate": False, "independent_review": False,
        "profile_qualified": False, "production_qualified": False,
    }


def main(argv: list[str] | None = None) -> int:
    """Write one fresh local receipt after all four comparisons succeed."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        tls.save_json(args.output, report(args.root))
    except (OSError, KeyError, TypeError, ValueError, struct.error) as error:
        print(f"worker provider measurement unavailable: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
