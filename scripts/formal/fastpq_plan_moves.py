#!/usr/bin/env python3
"""Compare FASTPQ opening-plan producer moves with the q77 object and linked image.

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

TARGET = image.TARGET.with_name("FastpqPlanObject.lean")
# Owner, object address, linked address, length, half-open instruction windows.
OWNERS = (
    ("plans", 0x1a298c, 0x19b8ec, 392, [(0, 13), (21, 26), (99, 102), (137, 152), (170, 187), (193, 194), (218, 222), (224, 225)]),
    ("plan", 0x248aa4, 0x241a00, 54, [(0, 7), (34, 48)]),
    ("ctor", 0x1ed0f0, 0x1e6050, 919, [(0, 16), (778, 795), (803, 853)]),
    ("round", 0x187cec, 0x180c4c, 38, [(0, 9), (11, 29)]),
    ("fromFn", 0x96124, 0x8f084, 15, [(0, 12)]),
    ("tryFn", 0x85ad0, 0x7ea30, 31, [(0, 26)]),
    ("loop", 0x8b844, 0x847a4, 99, [(0, 20), (31, 57), (59, 88), (90, 96)]),
    ("wrap", 0x156d98, 0x14fcf8, 14, [(0, 11)]),
    ("index", 0x187c14, 0x180b74, 54, [(0, 9), (23, 30), (42, 51)]),
    ("branchVec", 0x3728d8, 0x36b834, 12, [(0, 10)]),
    ("array", 0x3718b4, 0x36a810, 12, [(0, 9)]),
    ("into", 0x353408, 0x34c364, 5, [(0, 3)]),
    ("arrayTry", 0x36b838, 0x364794, 55, [(0, 11), (24, 31), (33, 51)]),
    ("expect", 0x1a088c, 0x1997ec, 46, [(0, 14), (27, 32)]),
)
LABELS = {
    0x738f4: "__RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend17merkle_multiproof14MultiproofPlanEEB1e_",
    0x7ea30: "__RINvNtCs3bJEMBXHbwl_4core5array11try_from_fnINtNtNtB4_3ops9try_trait17NeverShortCircuitINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecjEEKj5_NCINvMBJ_BG_10wrap_mut_1jNCNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proofNtB2v_12OpeningPlans3new0E0EB2z_",
    0x847a4: "__RINvNtCs3bJEMBXHbwl_4core5array18try_from_fn_erasedINtNtNtB4_3ops9try_trait17NeverShortCircuitINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecjEENCINvMBQ_BN_10wrap_mut_1jNCNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proofNtB2y_12OpeningPlans3new0E0EB2C_",
    0x8f084: "__RINvNtCs3bJEMBXHbwl_4core5array7from_fnINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecjEKj5_NCNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proofNtB1j_12OpeningPlans3new0EB1n_",
    0x149b60: "__RINvYINtNtNtNtCs3bJEMBXHbwl_4core4iter8adapters3map3MapINtNtB8_9enumerate9EnumerateINtNtNtBc_5slice4iter4IterINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecjEEENCNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proofNtB2p_12OpeningPlans3news_0ENtNtNtBa_6traits8iterator8Iterator7collectINtNtBc_6result6ResultIB1K_NtNtB2r_17merkle_multiproof14MultiproofPlanENtNtB2t_5error5ErrorEEB2t_",
    0x14c9fc: "__RINvYINtNtNtNtCs8Hh7wWMBHrQ_5alloc11collections5btree3set8IntoIterjENtNtNtNtCs3bJEMBXHbwl_4core4iter6traits8iterator8Iterator7collectINtNtBc_3vec3VecjEECs1iZF1kFz48M_13fastpq_prover",
    0x14fcf8: "__RNCINvMNtNtCs3bJEMBXHbwl_4core3ops9try_traitINtB5_17NeverShortCircuitINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecjEE10wrap_mut_1jNCNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proofNtB1X_12OpeningPlans3new0E0B21_",
    0x180b74: "__RNCNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proofNtB4_12OpeningPlans3new0B8_",
    0x180c4c: "__RNCNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proofNtB4_12OpeningPlans3news_0B8_",
    0x1997ec: "__RNvMNtCs3bJEMBXHbwl_4core6resultINtB2_6ResultANtNtNtCs1iZF1kFz48M_13fastpq_prover7backend17merkle_multiproof14MultiproofPlanj5_INtNtCs8Hh7wWMBHrQ_5alloc3vec3VecBI_EE6expectBO_",
    0x19b8ec: "__RNvMNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proofNtB2_12OpeningPlans3new",
    0x1e6050: "__RNvMs2_NtNtCs1iZF1kFz48M_13fastpq_prover7backend17merkle_multiproofNtB5_14MultiproofPlan3new",
    0x2091f4: "__RNvMs_NtCs8Hh7wWMBHrQ_5alloc3vecINtB4_3VecNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend17merkle_multiproof15SiblingPositionE3lenBK_",
    0x241a00: "__RNvNtNtCs1iZF1kFz48M_13fastpq_prover7backend10deep_proof4plan",
    0x304fdc: "__RNvNvMs9_NtCs3bJEMBXHbwl_4core3numj13unchecked_add18precondition_checkCs1iZF1kFz48M_13fastpq_prover",
    0x305190: "__RNvNvMs_NtCs8Hh7wWMBHrQ_5alloc3vecINtB6_3VecppE7set_len18precondition_checkCs1iZF1kFz48M_13fastpq_prover",
    0x305a4c: "__RNvNvXs0_NtNtCs3bJEMBXHbwl_4core5slice5indexjINtB7_10SliceIndexSpE17get_unchecked_mut18precondition_checkCs1iZF1kFz48M_13fastpq_prover",
    0x34c364: "__RNvXs4_NtCs3bJEMBXHbwl_4core7convertINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend17merkle_multiproof14MultiproofPlanEINtB5_7TryIntoAB15_j5_E8try_intoB1b_",
    0x364794: "__RNvXsF_NtCs8Hh7wWMBHrQ_5alloc3vecANtNtNtCs1iZF1kFz48M_13fastpq_prover7backend17merkle_multiproof14MultiproofPlanj5_INtNtCs3bJEMBXHbwl_4core7convert7TryFromINtB5_3VecBw_EE8try_fromBC_",
    0x36a810: "__RNvXs_NtNtCs3bJEMBXHbwl_4core3ops9try_traitINtB4_17NeverShortCircuitAINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecjEj5_ENtB4_3Try11from_outputCs1iZF1kFz48M_13fastpq_prover",
    0x36b834: "__RNvXs_NtNtCs3bJEMBXHbwl_4core3ops9try_traitINtB4_17NeverShortCircuitINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecjEENtB4_3Try6branchCs1iZF1kFz48M_13fastpq_prover",
    0x38d4c4: "__RNvXsp_NtCs3bJEMBXHbwl_4core6resultINtB5_6ResultINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend17merkle_multiproof14MultiproofPlanENtNtB1n_5error5ErrorENtNtNtB7_3ops9try_trait3Try6branchB1n_",
    0x3b9ae4: "__RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtCs8Hh7wWMBHrQ_5alloc3vec3VecjEECs68CIwjwqytR_14sorafs_chunker",
    0x3bb098: "__RNvMs1_NtCs8Hh7wWMBHrQ_5alloc3vecINtB5_3VecjE17extend_from_sliceCs8jV9Dl8l391_9iroha_fhe",
    0x3bd0cc: "__RNvXs8_NtCs8Hh7wWMBHrQ_5alloc3vecINtB5_3VecjENtNtNtCs3bJEMBXHbwl_4core3ops5deref5Deref5derefCs6Bzw9WNVL1r_11iroha_plonk",
    0x3bd624: "__RNvXsb_NtCs8Hh7wWMBHrQ_5alloc3vecINtB5_3VecjENtNtCs3bJEMBXHbwl_4core5clone5Clone5cloneCs6Bzw9WNVL1r_11iroha_plonk",
    0x3be380: "_memcpy",
}
STUBS = {0x3b9ae4, 0x3bb098, 0x3bd0cc, 0x3bd624, 0x3be380}
WINDOWS = [(f"{kind}{lo}", s+4*lo, b+4*lo, hi-lo)
           for kind, s, b, _, spans in OWNERS for lo, hi in spans]


def records(obj):
    """Capture raw BRANCH26 relocation triples, rejecting any overlapping fixup."""
    if (struct.unpack_from("<QQ4I", obj, 136) != (0, 3901204, 1192, 2, 5733288, 134686) or
            struct.unpack_from("<6I", obj, 1088) != (2, 24, 7309040, 30125, 7791040, 5403592)):
        raise ValueError("unexpected opening-plan object tables")
    selected = {s+4*i for _, s, _, n in WINDOWS for i in range(n)}
    preceding = {s-j for _, s, _, _ in WINDOWS for j in range(1, 8)}
    data = image.inner.link.region(obj, 5733288, 8*134686)
    rows = {}
    for j, (pc, info) in enumerate(struct.iter_unpack("<II", data)):
        if (pc & ~3) not in selected:
            if pc in preceding:
                width = 1 << ((info >> 25) & 3)
                if ((pc + width - 1) & ~3) in selected:
                    raise ValueError("overlapping opening-plan relocation")
            continue
        if pc in rows or pc % 4 or info >> 24 != 0x2D:
            raise ValueError("unexpected opening-plan relocation")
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
                raise ValueError("duplicate opening-plan label")
            names[name] = i
    if set(names) != selected:
        raise ValueError("missing opening-plan label")
    return names


def targets(obj, linked, symbols, live):
    """Check local section, address, extent, and stub-to-symbol mapping."""
    if (struct.unpack_from("<QQ4I", linked, 136) != (1736, 3901204, 1736, 2, 0, 0) or
            struct.unpack_from("<6I", linked, 1408) != (2, 24, 7944632, 23105, 8329032, 5089216) or
            struct.unpack_from("<II", linked, 1488) != (8314312, 3679) or
            struct.unpack_from("<QQI", linked, 216) != (3902940, 21960, 3902940) or
            struct.unpack_from("<II", linked, 252) != (0, 12)):
        raise ValueError("unexpected opening-plan image tables")
    old = indices(obj, 7309040, 30125, 7791040, 5403592)
    new = indices(linked, 7944632, 23105, 8329032, 5089216)
    old_counts = Counter(symbols.values())
    new_counts = Counter(live.local.values()) + Counter(live.stubs.values())
    for _, start, base, n, _ in OWNERS:
        if (symbols.get(LABELS[base]) != start or
                min(x for x in old_counts if x > start) != start+4*n or
                min(x for x in live.local.values() if x > base) != base+4*n):
            raise ValueError("wrong opening-plan owner or extent")
    for base, name in LABELS.items():
        if live.target(name) != base or new_counts[base] != 1:
            raise ValueError("wrong opening-plan destination")
        src = struct.unpack_from("<BB2xQ", obj, 7309040+16*old[name]+4)
        dst = struct.unpack_from("<BB2xQ", linked, 7944632+16*new[name]+4)
        if base in STUBS:
            slot, rem = divmod(base - 3902940, 12)
            if (src != (1, 0, 0) or dst != (1, 0, 0) or rem or not 0 <= slot < 1830 or
                    struct.unpack_from("<I", linked, 8314312+4*slot) != (new[name],)):
                raise ValueError("wrong opening-plan import")
        elif (name not in symbols or old_counts[symbols[name]] != 1 or
              src[0] not in (14, 15) or src[1:] != (1, symbols[name]) or
              dst[0] not in (14, 15) or dst[1:] != (1, base)):
            raise ValueError("wrong opening-plan definition")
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
    if (words, branches, len(rows)) != (422, 36, 36):
        raise ValueError("unexpected opening-plan instruction or relocation count")
    return words, branches, "\n".join(output)


def check(obj, linked, source):
    words, branches, data = render(obj, linked)
    if source.count("inductive Block where") != 1 or f"\n{data}\n" not in source:
        raise ValueError("stale PlanObject capture")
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
          f"opening-plan windows across {len(OWNERS)} routines.")


if __name__ == "__main__":
    main()
