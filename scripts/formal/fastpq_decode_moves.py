#!/usr/bin/env python3
"""Compare FASTPQ successful record moves with the q77 object and linked image.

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

TARGET = image.TARGET.with_name("FastpqDecodeObject.lean")
# Owner, object address, linked address, length, half-open instruction windows.
OWNERS = (
    ("axt", 0x16e754, 0x1676b4, 128, [(60, 72), (91, 103)]),
    ("effect", 0x16e958, 0x1678b8, 128, [(60, 72), (91, 103)]),
    ("decoder", 0x2133a0, 0x20c300, 277, [(0, 13), (67, 79), (98, 115), (174, 188), (208, 241)]),
    ("deepTry", 0x3982fc, 0x391258, 50, [(0, 12), (34, 45)]),
    ("plansTry", 0x397e40, 0x390d9c, 51, [(0, 13), (35, 46)]),
    ("decodedTry", 0x397d74, 0x390cd0, 51, [(0, 13), (35, 46)]),
    ("planTry", 0x399fa8, 0x392f04, 51, [(0, 13), (30, 43)]),
    ("canonical", 0x2270, 0x2938, 74, [(0, 8), (10, 19), (27, 37), (50, 59)]),
    ("intoValue", 0x1daeb4, 0x1d3e14, 21, [(0, 5)]),
    ("takeValue", 0x1daf08, 0x1d3e68, 15, [(0, 11)]),
    ("take", 0x19fd88, 0x198ce8, 24, [(0, 20)]),
    ("okOrElse", 0x8784, 0x8e4c, 40, [(0, 10), (11, 22)]),
    ("preflight", 0x248df4, 0x241d50, 1047, [(0, 13), (207, 219), (240, 252), (544, 556)]),
    ("plans", 0x1a298c, 0x19b8ec, 392, [(0, 13), (21, 36), (71, 86), (99, 102), (185, 187), (193, 194), (195, 222), (224, 225), (233, 244), (263, 298)]),
)
LABELS = {
    0x2938: "__RINvCsfy0NPANxHkc_6norito28decode_canonical_with_limitsNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof9DeepProofEBX_",
    0x41c0: "__RINvCsfy0NPANxHkc_6norito38decode_canonical_with_limits_into_slotNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof9DeepProofEB17_",
    0x8e4c: "__RINvMNtCs3bJEMBXHbwl_4core6optionINtB3_6OptionNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof9DeepProofE10ok_or_elseNtNtCsfy0NPANxHkc_6norito4core5ErrorNCNvMs1L_B20_INtB20_14TypedFieldSlotBI_E10take_value0EBO_",
    0x8f084: "__RINvNtCs3bJEMBXHbwl_4core5array7from_fnINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecjEKj5_NCNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proofNtB1j_12OpeningPlans3new0EB1n_",
    0x1676b4: "__RNCINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB6_17compact_axt_batch21AxtTransferSegmentAirE0B8_",
    0x1678b8: "__RNCINvNtNtCs1iZF1kFz48M_13fastpq_prover7backend11deep_engine16verify_committedNtNtB6_30compact_execution_effect_batch25ExecutionEffectSegmentAirE0B8_",
    0x198ce8: "__RNvMNtCs3bJEMBXHbwl_4core6optionINtB2_6OptionNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof9DeepProofE4takeBN_",
    0x1997ec: "__RNvMNtCs3bJEMBXHbwl_4core6resultINtB2_6ResultANtNtNtCs1iZF1kFz48M_13fastpq_prover7backend17merkle_multiproof14MultiproofPlanj5_INtNtCs8Hh7wWMBHrQ_5alloc3vec3VecBI_EE6expectBO_",
    0x19b8ec: "__RNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proofNtB2_12OpeningPlans3new",
    0x1d3e14: "__RNvMs1L_NtCsfy0NPANxHkc_6norito4coreINtB6_14TypedFieldSlotNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof9DeepProofE10into_valueB10_",
    0x1d3e68: "__RNvMs1L_NtCsfy0NPANxHkc_6norito4coreINtB6_14TypedFieldSlotNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof9DeepProofE10take_valueB10_",
    0x1d3ea4: "__RNvMs1L_NtCsfy0NPANxHkc_6norito4coreINtB6_14TypedFieldSlotNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof9DeepProofE3newB10_",
    0x20c300: "__RNvMs_NtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proofNtB4_12DecodedProof6decode",
    0x241a00: "__RNvNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof4plan",
    0x241d50: "__RNvNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof9preflight",
    0x390cd0: "__RNvXsp_NtCs3bJEMBXHbwl_4core6resultINtB5_6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof12DecodedProofNtNtBQ_5error5ErrorENtNtNtB7_3ops9try_trait3Try6branchBQ_",
    0x390d9c: "__RNvXsp_NtCs3bJEMBXHbwl_4core6resultINtB5_6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof12OpeningPlansNtNtBQ_5error5ErrorENtNtNtB7_3ops9try_trait3Try6branchBQ_",
    0x391258: "__RNvXsp_NtCs3bJEMBXHbwl_4core6resultINtB5_6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof9DeepProofNtNtCsfy0NPANxHkc_6norito4core5ErrorENtNtNtB7_3ops9try_trait3Try6branchBQ_",
    0x392f04: "__RNvXsp_NtCs3bJEMBXHbwl_4core6resultINtB5_6ResultNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend17merkle_multiproof14MultiproofPlanNtNtBQ_5error5ErrorENtNtNtB7_3ops9try_trait3Try6branchBQ_",
    0x3bdd68: "__RNvXsp_NtCs3bJEMBXHbwl_4core6resultINtB5_6ResultuNtNtCsfy0NPANxHkc_6norito4core5ErrorENtNtNtB7_3ops9try_trait3Try6branchCs6Bzw9WNVL1r_11iroha_plonk",
    0x3be380: "_memcpy",
}
STUBS = {0x3BDD68, 0x3BE380}
WINDOWS = [(f"{kind}{lo}", s+4*lo, b+4*lo, hi-lo)
           for kind, s, b, _, spans in OWNERS for lo, hi in spans]


def records(obj):
    """Capture raw BRANCH26 relocation triples, rejecting any overlapping fixup."""
    if (struct.unpack_from("<QQ4I", obj, 136) != (0, 3901204, 1192, 2, 5733288, 134686) or
            struct.unpack_from("<6I", obj, 1088) != (2, 24, 7309040, 30125, 7791040, 5403592)):
        raise ValueError("unexpected decoder object tables")
    selected = {s+4*i for _, s, _, n in WINDOWS for i in range(n)}
    preceding = {s-j for _, s, _, _ in WINDOWS for j in range(1, 8)}
    data = image.inner.link.region(obj, 5733288, 8*134686)
    rows = {}
    for j, (pc, info) in enumerate(struct.iter_unpack("<II", data)):
        if (pc & ~3) not in selected:
            if pc in preceding:
                width = 1 << ((info >> 25) & 3)
                if ((pc + width - 1) & ~3) in selected:
                    raise ValueError("overlapping decoder relocation")
            continue
        if pc in rows or pc % 4 or info >> 24 != 0x2D:
            raise ValueError("unexpected decoder relocation")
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
                raise ValueError("duplicate decoder label")
            names[name] = i
    if set(names) != selected:
        raise ValueError("missing decoder label")
    return names


def targets(obj, linked, symbols, live):
    """Check local section, address, extent, and stub-to-symbol mapping."""
    if (struct.unpack_from("<QQ4I", linked, 136) != (1736, 3901204, 1736, 2, 0, 0) or
            struct.unpack_from("<6I", linked, 1408) != (2, 24, 7944632, 23105, 8329032, 5089216) or
            struct.unpack_from("<II", linked, 1488) != (8314312, 3679) or
            struct.unpack_from("<QQI", linked, 216) != (3902940, 21960, 3902940) or
            struct.unpack_from("<II", linked, 252) != (0, 12)):
        raise ValueError("unexpected decoder image tables")
    old = indices(obj, 7309040, 30125, 7791040, 5403592)
    new = indices(linked, 7944632, 23105, 8329032, 5089216)
    old_counts = Counter(symbols.values())
    new_counts = Counter(live.local.values()) + Counter(live.stubs.values())
    for _, start, base, n, _ in OWNERS:
        if (symbols.get(LABELS[base]) != start or
                min(x for x in old_counts if x > start) != start+4*n or
                min(x for x in live.local.values() if x > base) != base+4*n):
            raise ValueError("wrong decoder owner or extent")
    for base, name in LABELS.items():
        if live.target(name) != base or new_counts[base] != 1:
            raise ValueError("wrong decoder destination")
        src = struct.unpack_from("<BB2xQ", obj, 7309040+16*old[name]+4)
        dst = struct.unpack_from("<BB2xQ", linked, 7944632+16*new[name]+4)
        if base in STUBS:
            slot, rem = divmod(base - 3902940, 12)
            if (src != (1, 0, 0) or dst != (1, 0, 0) or rem or not 0 <= slot < 1830 or
                    struct.unpack_from("<I", linked, 8314312+4*slot) != (new[name],)):
                raise ValueError("wrong decoder import")
        elif (name not in symbols or old_counts[symbols[name]] != 1 or
              src[0] not in (14, 15) or src[1:] != (1, symbols[name]) or
              dst[0] not in (14, 15) or dst[1:] != (1, base)):
            raise ValueError("wrong decoder definition")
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
    if (words, branches, len(rows)) != (499, 62, 62):
        raise ValueError("unexpected decoder instruction or relocation count")
    return words, branches, "\n".join(output)


def check(obj, linked, source):
    words, branches, data = render(obj, linked)
    if source.count("inductive Block where") != 1 or f"\n{data}\n" not in source:
        raise ValueError("stale DecodeObject capture")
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
          f"decoder windows across {len(OWNERS)} routines.")


if __name__ == "__main__":
    main()
