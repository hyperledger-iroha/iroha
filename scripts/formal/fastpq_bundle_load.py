#!/usr/bin/env python3
"""Compare FASTPQ RX text, file bytes and bundle callers with the q77 object and linked image.

Selected windows contain only plain instructions and zero-addend arm64 BL
relocations. Unselected blocks include validation, panic handling, page
materialization and unrelated Rust calls. No fixture is executed here.
"""
from __future__ import annotations

import argparse
from collections import Counter
from pathlib import Path
import struct

import fastpq_decoded_image as image
import fastpq_codegen as helpers
import fastpq_link as link

TARGET = image.TARGET.with_name("FastpqBundleCall.lean")
# Owner, object address, linked address, length, half-open instruction windows.
OWNERS = (
    ("axt", 0x16eb5c, 0x167abc, 588, [(0, 9), (246, 267), (367, 387), (394, 410)]),
    ("effect", 0x1949e4, 0x18d944, 820, [(0, 12), (392, 414), (590, 611), (618, 635)]),
)
LABELS = {
    0x24fd4: "__RINvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend18compact_public_apiNtB3_12DeepVerifier22verify_frame_committedNtNtB5_17compact_axt_batch21AxtTransferSegmentAirEB7_",
    0x2504c: "__RINvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend18compact_public_apiNtB3_12DeepVerifier22verify_frame_committedNtNtB5_30compact_execution_effect_batch25ExecutionEffectSegmentAirEB7_",
    0x167abc: "__RNCINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend14compact_bundle31verify_axt_transfer_bundle_withNtNtNtCsFu1BwXrjTO_16iroha_data_model6fastpq14quantity_units19FastpqQuantityUnitsE0B8_",
    0x18d944: "__RNCNvNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend14compact_bundle16execution_effect6verifys_0B9_",
    0x1a1820: "__RNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend17compact_axt_batchNtB2_16AxtTransferBatch7segment",
    0x1e2ae4: "__RNvMs1_NtNtCs1iZF1kFz48M_13fastpq_prover7backend30compact_execution_effect_batchNtB5_20ExecutionEffectBatch7segment",
    0x3bd0c0: "__RNvXs8_NtCs8Hh7wWMBHrQ_5alloc3vecINtB5_3VechENtNtNtCs3bJEMBXHbwl_4core3ops5deref5Deref5derefCs1BUIRUbcsnM_10num_bigint",
    0x3bd558: "__RNvXs_NtNtNtCs3bJEMBXHbwl_4core4iter8adapters9enumerateINtB4_9EnumerateINtNtNtBa_5slice4iter4IterINtNtCs8Hh7wWMBHrQ_5alloc3vec3VechEEENtNtNtB8_6traits8iterator8Iterator4nextCs2jGxQmq4UoL_12aho_corasick",
    0x3be380: "_memcpy",
}
STUBS = {0x3BE380, 0x3BD0C0, 0x3BD558}
WINDOWS = [(f"{kind}{lo}", s+4*lo, b+4*lo, hi-lo)
           for kind, s, b, _, spans in OWNERS for lo, hi in spans]


def records(obj):
    """Capture raw BRANCH26 relocation triples, rejecting any overlapping fixup."""
    if (struct.unpack_from("<QQ4I", obj, 136) != (0, 3901204, 1192, 2, 5733288, 134686) or
            struct.unpack_from("<6I", obj, 1088) != (2, 24, 7309040, 30125, 7791040, 5403592)):
        raise ValueError("unexpected caller object tables")
    selected = {s+4*i for _, s, _, n in WINDOWS for i in range(n)}
    preceding = {s-j for _, s, _, _ in WINDOWS for j in range(1, 8)}
    data = image.inner.link.region(obj, 5733288, 8*134686)
    rows = {}
    for j, (pc, info) in enumerate(struct.iter_unpack("<II", data)):
        if (pc & ~3) not in selected:
            if pc in preceding:
                width = 1 << ((info >> 25) & 3)
                if ((pc + width - 1) & ~3) in selected:
                    raise ValueError("overlapping caller relocation")
            continue
        if pc in rows or pc % 4 or info >> 24 != 0x2D:
            raise ValueError("unexpected caller relocation")
        rows[pc] = (5733288 + 8*j, info & 0xFFFFFF)
    return rows


def indices(blob, sym, count, start, size):
    """Select exact full Rust names, including crate disambiguators."""
    selected = set(LABELS.values())
    data = image.inner.link.region(blob, start, size)
    names = {}
    for i in range(count):
        off, = struct.unpack_from("<I", blob, sym + 16*i)
        name = data[off:data.index(b"\0", off)].decode("utf8")
        if name in selected:
            if name in names:
                raise ValueError("duplicate caller label")
            names[name] = i
    if set(names) != selected:
        raise ValueError("missing caller label")
    return names


def targets(obj, linked, symbols, live):
    """Check local section, address, extent, and stub-to-symbol mapping."""
    if (struct.unpack_from("<QQ4I", linked, 136) != (1736, 3901204, 1736, 2, 0, 0) or
            struct.unpack_from("<6I", linked, 1408) != (2, 24, 7944632, 23105, 8329032, 5089216) or
            struct.unpack_from("<II", linked, 1488) != (8314312, 3679) or
            struct.unpack_from("<QQI", linked, 216) != (3902940, 21960, 3902940) or
            struct.unpack_from("<II", linked, 252) != (0, 12)):
        raise ValueError("unexpected caller image tables")
    old = indices(obj, 7309040, 30125, 7791040, 5403592)
    new = indices(linked, 7944632, 23105, 8329032, 5089216)
    old_counts = Counter(symbols.values())
    new_counts = Counter(live.local.values()) + Counter(live.stubs.values())
    for _, start, base, n, _ in OWNERS:
        if (symbols.get(LABELS[base]) != start or
                min(x for x in old_counts if x > start) != start+4*n or
                min(x for x in live.local.values() if x > base) != base+4*n):
            raise ValueError("wrong caller owner or extent")
    for base, name in LABELS.items():
        if live.target(name) != base or new_counts[base] != 1:
            raise ValueError("wrong caller destination")
        src = struct.unpack_from("<BBHQ", obj, 7309040+16*old[name]+4)
        dst = struct.unpack_from("<BBHQ", linked, 7944632+16*new[name]+4)
        if base in STUBS:
            slot, rem = divmod(base - 3902940, 12)
            scope = 0x100 if name == "_memcpy" else 0xFE00
            if (src != (1, 0, 0, 0) or dst != (1, 0, scope, 0) or rem or not 0 <= slot < 1830 or
                    struct.unpack_from("<I", linked, 8314312+4*slot) != (new[name],)):
                raise ValueError("wrong caller import")
        elif (name not in symbols or old_counts[symbols[name]] != 1 or
              src != (14, 1, 0, symbols[name]) or dst != (14, 1, 0, base)):
            raise ValueError("wrong caller definition")
    return old


def render(obj, linked):
    """Resolve each BL twice, via the raw relocation and the linked instruction."""
    rows = records(obj)
    text, symbols, calls = image.inner.native.text_section(obj)
    live = image.inner.link.linked(linked)
    ids = targets(obj, linked, symbols, live)
    output = ["inductive Block where", "  | " + " | ".join(k for k, *_ in WINDOWS),
              "  deriving DecidableEq, Repr", "", "def target : Nat → Option Nat"]
    for base, name in LABELS.items():
        output.append(f"  | {ids[name]} => some {base:#x}")
    output.extend(["  | _ => none", "", "def window : Block → Window"])
    words = branches = 0
    for label, start, base, n in WINDOWS:
        src, dst, sites = image.branches(text, live, calls, rows, ids, start, base, n)
        rels = []
        for _, pos, _ in sites:
            pc, flags = struct.unpack_from("<II", obj, pos)
            rels.append(f"({pos},{pc},{flags:#x})")
        before = ",".join(map(hex, src))
        after = ",".join(map(hex, dst))
        output.append(f"  | .{label} => ⟨{start},{base},[{before}],[{','.join(rels)}],[{after}]⟩")
        words += len(src)
        branches += len(sites)
    if (words, branches, len(rows)) != (138, 14, 14):
        raise ValueError("unexpected caller instruction or relocation count")
    return words, branches, "\n".join(output)


HEADER = [(0, 32), (32, 72), (104, 80), (744, 8), (976, 8), (1288, 8), (1360, 8),
          (1408, 24), (1432, 8), (1512, 8), (1536, 8), (1568, 8), (1584, 8), (1640, 8),
          (1656, 8), (1672, 8)]


def mapping(obj, linked):
    """Extract at actual file offsets, without using Linked.text for these bytes."""
    if link.render(obj, linked) != link.TARGET.read_text(encoding="utf-8"):
        raise ValueError("stale retained image")
    if len(linked) < 13418248:
        raise ValueError("truncated bundle")

    def row(p, n):
        return f"({p},[" + ",".join(map(str, link.region(linked, p, n))) + "])"

    output = ["def commands : Records :=", "  [" + ",\n   ".join(row(*h) for h in HEADER) + "]",
              "", "def otherSegments : Records :=",
              "  [" + ",\n   ".join(row(pos, 40) for pos in (744, 976, 1288)) + "]",
              "", "def raw : Slot → Nat × List UInt8"]
    live = link.linked(linked)
    for slot, name, words, _ in [*link.native.extract(obj), *helpers.extract(obj)]:
        output.append(f"  | .{slot} => {row(live.target(name), 4*len(words))}")
    return "\n".join(output)


def check(obj, linked, source, load):
    capture = mapping(obj, linked)
    if load.count("def commands : Records") != 1 or f"\n{capture}\n" not in load:
        raise ValueError("stale BundleLoad capture")
    words, branches, data = render(obj, linked)
    if source.count("inductive Block where") != 1 or f"\n{data}\n" not in source:
        raise ValueError("stale BundleCall capture")
    return words, branches


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare Lean capture (default)")
    parser.add_argument("rlib", type=Path)
    parser.add_argument("bundle", type=Path)
    args = parser.parse_args()
    words, branches = check(image.inner.native.object_bytes(args.rlib), args.bundle.read_bytes(),
                            TARGET.read_text(encoding="utf-8"),
                            TARGET.with_name("FastpqBundleLoad.lean").read_text(encoding="utf-8"))
    print(f"Checked Mach-O mapping, 16 retained routines and {words} instructions "
          f"with {branches} calls in {len(WINDOWS)} caller windows across {len(OWNERS)} routines.")


if __name__ == "__main__":
    main()
