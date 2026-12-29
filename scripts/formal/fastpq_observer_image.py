#!/usr/bin/env python3
"""Check both q77 observer monomorphizations, schemas and registry edges.

The capture stops at the Rust RwLock, guard, clone, drop and callback calls.
It checks the static stubs, without loading or executing the bundle.
"""
from __future__ import annotations

import argparse
from collections import Counter
from pathlib import Path
import struct

import fastpq_inner_image as inner

TARGET = inner.TARGET.parents[2] / "tools/FastpqReportObserver.lean"

# Object offset, image address, instruction count and exact Rust symbol.
BODIES = (
    (0x102388, 0xfb2e8, 61,
     "__RINvNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q7720observe_verificationNtNtB6_17compact_axt_batch21AxtTransferSegmentAirEB8_"),
    (0x10247c, 0xfb3dc, 61,
     "__RINvNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q7720observe_verificationNtNtB6_30compact_execution_effect_batch25ExecutionEffectSegmentAirEB8_"),
    (0x3280e8, 0x321044, 24,
     "__RNvXs1_NtNtCs1iZF1kFz48M_13fastpq_prover7backend17compact_axt_batchNtB5_21AxtTransferSegmentAirNtNtB7_16compact_protocol8FixedAir6schema"),
    (0x355180, 0x34e0dc, 21,
     "__RNvXs4_NtNtCs1iZF1kFz48M_13fastpq_prover7backend30compact_execution_effect_batchNtB5_25ExecutionEffectSegmentAirNtNtB7_16compact_protocol8FixedAir6schema"),
    (0x3703cc, 0x369328, 13,
     "__RNvXs_NtNtCs1iZF1kFz48M_13fastpq_prover7backend20compact_transfer_airNtB4_18CompactTransferAirNtNtB6_16compact_protocol8FixedAir6schema"),
    (0x2f9a3c, 0x2f2998, 42,
     "__RNvNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q7717notify_registered"),
    (0x2f9af8, 0x2f2a54, 41,
     "__RNvNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q7719registered_observer"),
    (0x32f4c8, 0x328424, 9,
     "__RNvXs1k_NtCs8Hh7wWMBHrQ_5alloc4syncINtB6_3ArcDNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air8ObserverNtNtCs3bJEMBXHbwl_4core6marker4SendNtB1E_4SyncEL_EINtNtB1G_7convert5AsRefBH_E6as_refBO_"),
)
EXTERNAL = (
    (0x7b4f8, 0x74458,
     "__RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtCs8Hh7wWMBHrQ_5alloc4sync3ArcDNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air8ObserverNtNtB4_6marker4SendNtB26_4SyncEL_EEB1g_"),
    (0x2616c8, 0x25a624,
     "__RNvNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air6notify"),
    (0x203c30, 0x1fcb90,
     "__RNvMs9_NtNtNtCsdnanKjkF2cC_3std4sync6poison6rwlockINtB5_6RwLockINtNtCs3bJEMBXHbwl_4core6option6OptionINtNtCs8Hh7wWMBHrQ_5alloc4sync3ArcDNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air8ObserverNtNtB14_6marker4SendNtB36_4SyncEL_EEE4readB2g_"),
    (0x15a00, 0x160c8,
     "__RINvMNtCs3bJEMBXHbwl_4core6resultINtB3_6ResultINtNtNtNtCsdnanKjkF2cC_3std4sync6poison6rwlock15RwLockReadGuardINtNtB5_6option6OptionINtNtCs8Hh7wWMBHrQ_5alloc4sync3ArcDNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air8ObserverNtNtB5_6marker4SendNtB3A_4SyncEL_EEEINtBN_11PoisonErrorBI_EE14unwrap_or_elseNvMs2_BN_B48_10into_innerEB2K_"),
    (0x38d468, 0x3863c4,
     "__RNvXsl_NtNtNtCsdnanKjkF2cC_3std4sync6poison6rwlockINtB5_15RwLockReadGuardINtNtCs3bJEMBXHbwl_4core6option6OptionINtNtCs8Hh7wWMBHrQ_5alloc4sync3ArcDNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air8ObserverNtNtB1e_6marker4SendNtB3g_4SyncEL_EEENtNtNtB1e_3ops5deref5Deref5derefB2q_"),
    (0x7f108, 0x78068,
     "__RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtNtNtCsdnanKjkF2cC_3std4sync6poison6rwlock15RwLockReadGuardINtNtB4_6option6OptionINtNtCs8Hh7wWMBHrQ_5alloc4sync3ArcDNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air8ObserverNtNtB4_6marker4SendNtB3t_4SyncEL_EEEEB2D_"),
    (0x3532a0, 0x34c1fc,
     "__RNvXs4_NtCs3bJEMBXHbwl_4core6optionINtB5_6OptionINtNtCs8Hh7wWMBHrQ_5alloc4sync3ArcDNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air8ObserverNtNtB7_6marker4SendNtB2f_4SyncEL_EENtNtB7_5clone5Clone5cloneB1p_"),
)
STUBS = {
    0x3be380: "_memcpy",
    0x3bbc50: "__RNvNtCs3bJEMBXHbwl_4core9panicking16panic_in_cleanup",
    0x3be32c: "__Unwind_Resume",
}
PAGES = (
    (0x3551b4, 8, 0x1853, "l_anon.313c563573e37df168c2af3a7a13c9cb.2914"),
    (0x3703e8, 8, 0x2be0, "l_anon.313c563573e37df168c2af3a7a13c9cb.6837"),
    (0x2f9b1c, 1, 0x261d, "l_anon.313c563573e37df168c2af3a7a13c9cb.5629"),
    (0x2f9b0c, 0, 0x2617, "__RNvNtNtNtCs1iZF1kFz48M_13fastpq_prover7backend3air3q778OBSERVER"),
)


# Object symbol index, value, linked address and exact schema bytes.
IDENTITIES = (
    (0x1853, 4060993, 0x3EA9B1,
     b"fastpq:compact:v1:execution-effect-bundle-segment:v1:342cols:923slots:65536rows"),
    (0x2BE0, 4110074, 0x3F696A,
     b"fastpq:compact:v1:compact-transfer:v1:342cols:597local+83edge+243smt:65536rows"),
)


def check_identities(obj, linked):
    """Check the PAGE symbols on both sides, including the entire string slices."""
    section = struct.Struct("<16s16sQQI")
    names = (b"__const".ljust(16, b"\0"), b"__TEXT".ljust(16, b"\0"))
    if (section.unpack_from(obj, 264) != (*names, 4035728, 76221, 4036920) or
            section.unpack_from(linked, 424) != (*names, 4081408, 77444, 4081408)):
        raise ValueError("wrong observer constant section")
    for index, value, addr, schema in IDENTITIES:
        if (struct.unpack_from("<BBHQ", obj, 7309040 + 16 * index + 4) != (14, 3, 0, value)
                or not obj.startswith(schema, 4036920 + value - 4035728)
                or not linked.startswith(schema, addr)):
            raise ValueError("wrong observer schema identity")


def page_words(obj):
    """Require exactly four PAGE21/PAGEOFF12 pairs besides the branch records."""
    if (struct.unpack_from("<II", obj, 104 + 56) != (5733288, 134686) or
            struct.unpack_from("<6I", obj, 1088) != (2, 24, 7309040, 30125, 7791040, 5403592)):
        raise ValueError("unexpected observer object tables")
    pages, words = {}, {}
    for pc, reg, idx, label in PAGES:
        off, = struct.unpack_from("<I", obj, 7309040 + 16 * idx)
        if off >= 5403592 or not obj.startswith(
                f"{label}\0".encode(), 7791040 + off):
            raise ValueError("wrong observer page symbol")
        pages[pc], pages[pc + 4] = 0x3D000000 | idx, 0x4C000000 | idx
        words[pc], words[pc + 4] = 0x90000000 | reg, 0x91000000 | reg << 5 | reg
    selected = {start + 4*i for start, _, count, _ in BODIES for i in range(count)}
    records = inner.link.region(obj, 5733288, 8 * 134686)
    for pc, info in struct.iter_unpack("<II", records):
        if (pc & ~3) in selected and info >> 24 != 0x2D and pages.pop(pc, None) != info:
            raise ValueError("wrong or extra observer relocation")
    if pages:
        raise ValueError("missing observer page relocation")
    return words


def rows(text, symbols, calls, image, pages):
    """Check exact body and target identities, including the Rust callees."""
    obj_count = Counter(symbols.values())
    addresses = Counter(image.local.values()) + Counter(image.stubs.values())
    local = [(s, b, name) for s, b, _, name in BODIES] + list(EXTERNAL)
    for start, base, name in local:
        if (symbols.get(name) != start or obj_count[start] != 1 or
                image.local.get(name) != base or addresses[base] != 1 or name in image.stubs):
            raise ValueError(f"wrong observer symbol at {base:#x}")
    for dest, name in STUBS.items():
        if (image.stubs.get(name) != dest or addresses[dest] != 1 or
                name in image.local or name in symbols):
            raise ValueError(f"wrong observer stub at {dest:#x}")
    for start, base, count, name in BODIES:
        if (min(p for p in obj_count if p > start) != start + 4 * count or
                min(p for p in image.local.values() if p > base) != base + 4 * count):
            raise ValueError(f"wrong observer extent at {base:#x}")
        original = list(struct.unpack_from(f"<{count}I", text, start))
        sites = []
        for i, word in enumerate(original):
            pc = start + 4*i
            if pc in pages:
                after, = struct.unpack_from("<I", image.text, base - image.base + 4*i)
                if word != pages[pc] or not inner.page_only(word, after) or pc in calls:
                    raise ValueError(f"wrong observer address pair at {pc:#x}")
                original[i] = after
            elif pc in calls:
                sites.append((i, "observer", calls[pc]))
        yield f"observer {base:#x}", name, original, sites


def check(obj, linked, source):
    """Resolve each BL, compare every other word and verify the complete Lean table."""
    image = inner.link.linked(linked)
    bodies = rows(*inner.native.text_section(obj), image, page_words(obj))
    table = ["def words : Nat → List Nat"]
    words = calls = 0
    for _, base, data, destinations in inner.link.resolve(image, bodies):
        table.append(f"  | {base:#x} => [" + ",".join(map(hex, data)) + "]")
        words += len(data)
        calls += len(destinations)
    table.append("  | _ => []")
    if (words, calls) != (272, 29) or source.count(table[0]) != 1 or (
            "\n" + "\n".join(table) + "\n" not in "\n" + source):
        raise ValueError("ReportObserver.words differs from the linked bodies")
    check_identities(obj, linked)
    return words, calls


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rlib", type=Path)
    parser.add_argument("bundle", type=Path)
    parser.add_argument("--check", action="store_true", help="check the Lean capture (default)")
    args = parser.parse_args()
    words, calls = check(inner.native.object_bytes(args.rlib), args.bundle.read_bytes(),
                         TARGET.read_text(encoding="utf-8"))
    print(f"Checked {words} instructions and {calls} calls in {len(BODIES)} observer "
          f"bodies, {len(STUBS)} imported stubs and {len(PAGES)} address pairs.")


if __name__ == "__main__":
    main()
