#!/usr/bin/env python3
"""Compare FASTPQ tenth-round Phase::Complete assignment with the q77 object and linked image.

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

TARGET = image.TARGET.with_name("FastpqPhaseImage.lean")
# Owner, object address, linked address, length, half-open instruction windows.
OWNERS = (
    ("axt", 0xd23c0, 0xcb320, 1353, [(581, 585)]),
    ("effect", 0xd38e4, 0xcc844, 1353, [(581, 585)]),
    ("wrap", 0x1ecf64, 0x1e5ec4, 5, [(0, 5)]),
    ("phase", 0x323fc, 0x32778, 385, [(0, 29), (44, 49), (236, 241), (259, 274), (287, 294), (306, 337)]),
    ("drop", 0x81890, 0x7a7f0, 19, [(0, 19)]),
)
LABELS = {
    0x32778: "__RINvMs2_NtNtCs1iZF1kFz48M_13fastpq_prover7backend12deep_bindingNtB6_10Transcript15challenge_ownedNCNvB2_9challenge0EBa_",
    0x76ad4: "__RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtNtCs1iZF1kFz48M_13fastpq_prover7backend17secret_polynomial16SecretPolynomialhEEBI_",
    0x7a0bc: "__RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtCshylZJwoxcu0_10fastpq_isi17compact_challenge9RawTapeV1ECs1iZF1kFz48M_13fastpq_prover",
    0x7a7f0: "__RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend12deep_binding5PhaseEBH_",
    0xcb320: "__RINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine12verify_boundNtNtB4_17compact_axt_batch21AxtTransferSegmentAirEB6_",
    0xcc844: "__RINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine12verify_boundNtNtB4_30compact_execution_effect_batch25ExecutionEffectSegmentAirEB6_",
    0x1e5ec4: "__RNvMs2_NtNtCs1iZF1kFz48M_13fastpq_prover7backend12deep_bindingNtB5_10Transcript9challenge",
    0x3be380: "_memcpy",
}
STUBS = {0x3BE380}
WINDOWS = [(f"{kind}{lo}", s+4*lo, b+4*lo, hi-lo)
           for kind, s, b, _, spans in OWNERS for lo, hi in spans]


def records(obj):
    """Capture raw BRANCH26 relocation triples, rejecting any overlapping fixup."""
    if (struct.unpack_from("<QQ4I", obj, 136) != (0, 3901204, 1192, 2, 5733288, 134686) or
            struct.unpack_from("<6I", obj, 1088) != (2, 24, 7309040, 30125, 7791040, 5403592)):
        raise ValueError("unexpected phase object tables")
    selected = {s+4*i for _, s, _, n in WINDOWS for i in range(n)}
    preceding = {s-j for _, s, _, _ in WINDOWS for j in range(1, 8)}
    data = image.inner.link.region(obj, 5733288, 8*134686)
    rows = {}
    for j, (pc, info) in enumerate(struct.iter_unpack("<II", data)):
        if (pc & ~3) not in selected:
            if pc in preceding:
                width = 1 << ((info >> 25) & 3)
                if ((pc + width - 1) & ~3) in selected:
                    raise ValueError("overlapping phase relocation")
            continue
        if pc in rows or pc % 4 or info >> 24 != 0x2D:
            raise ValueError("unexpected phase relocation")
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
                raise ValueError("duplicate phase label")
            names[name] = i
    if set(names) != selected:
        raise ValueError("missing phase label")
    return names


def targets(obj, linked, symbols, live):
    """Check local section, address, extent, and stub-to-symbol mapping."""
    if (struct.unpack_from("<QQ4I", linked, 136) != (1736, 3901204, 1736, 2, 0, 0) or
            struct.unpack_from("<6I", linked, 1408) != (2, 24, 7944632, 23105, 8329032, 5089216) or
            struct.unpack_from("<II", linked, 1488) != (8314312, 3679) or
            struct.unpack_from("<QQI", linked, 216) != (3902940, 21960, 3902940) or
            struct.unpack_from("<II", linked, 252) != (0, 12)):
        raise ValueError("unexpected phase image tables")
    old = indices(obj, 7309040, 30125, 7791040, 5403592)
    new = indices(linked, 7944632, 23105, 8329032, 5089216)
    old_counts = Counter(symbols.values())
    new_counts = Counter(live.local.values()) + Counter(live.stubs.values())
    for _, start, base, n, _ in OWNERS:
        if (symbols.get(LABELS[base]) != start or
                min(x for x in old_counts if x > start) != start+4*n or
                min(x for x in live.local.values() if x > base) != base+4*n):
            raise ValueError("wrong phase owner or extent")
    for base, name in LABELS.items():
        if live.target(name) != base or new_counts[base] != 1:
            raise ValueError("wrong phase destination")
        src = struct.unpack_from("<BB2xQ", obj, 7309040+16*old[name]+4)
        dst = struct.unpack_from("<BB2xQ", linked, 7944632+16*new[name]+4)
        if base in STUBS:
            slot, rem = divmod(base - 3902940, 12)
            if (src != (1, 0, 0) or dst != (1, 0, 0) or rem or not 0 <= slot < 1830 or
                    struct.unpack_from("<I", linked, 8314312+4*slot) != (new[name],)):
                raise ValueError("wrong phase import")
        elif (name not in symbols or old_counts[symbols[name]] != 1 or
              src[0] not in (14, 15) or src[1:] != (1, symbols[name]) or
              dst[0] not in (14, 15) or dst[1:] != (1, base)):
            raise ValueError("wrong phase definition")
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
    if (words, branches, len(rows)) != (124, 10, 10):
        raise ValueError("unexpected phase instruction or relocation count")
    return words, branches, "\n".join(output)


def check(obj, linked, source):
    words, branches, data = render(obj, linked)
    if source.count("inductive Block where") != 1 or f"\n{data}\n" not in source:
        raise ValueError("stale PhaseImage capture")
    return words, branches


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare Lean capture (default)")
    parser.add_argument("rlib", type=Path)
    parser.add_argument("bundle", type=Path)
    args = parser.parse_args()
    words, branches = check(image.inner.native.object_bytes(args.rlib), args.bundle.read_bytes(),
                            TARGET.read_text(encoding="utf-8"))
    print(f"Checked {words} instructions with {branches} calls in {len(WINDOWS)} "
          f"phase windows across {len(OWNERS)} routines.")


if __name__ == "__main__":
    main()
