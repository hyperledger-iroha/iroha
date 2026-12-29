#!/usr/bin/env python3
"""Check the q77 arm64 final Arc release against the object and linked bundle.

The allocation and zeroization imports are identified by their exact indirect
symbols. The four page pairs belong to panic and layout diagnostics. They are
checked at their recorded sites, separately from the direct call relocations.
"""
from __future__ import annotations

import argparse
from collections import Counter
from pathlib import Path
import struct

import fastpq_inner_image as inner

TARGET = inner.TARGET.parents[2] / "tools/FastpqPrefixRelease.lean"
CORE = "Cs3bJEMBXHbwl_4core"
ALLOC = "Cs8Hh7wWMBHrQ_5alloc"
PROVER = "Cs1iZF1kFz48M_13fastpq_prover"
GLUE = f"__RINvNt{CORE}3ptr9drop_glue"
PREFIX = f"NtNtNt{PROVER}7backend12compact_sha314AbsorbedPrefix"
KECCAK = "NtCshylZJwoxcu0_10fastpq_isi9keccak256"
DROP = f"NtNtNt{CORE}3ops4drop4Drop4drop"

# Object offset, linked address, complete symbol extent in words, Rust symbol.
BODIES = (
    (0x21F57C, 0x2184DC, 26, f"__RNvMsn_Nt{ALLOC}4syncINtB5_3Arc{PREFIX}E9drop_slowBM_"),
    (0x81624, 0x7A584, 35, f"{GLUE}{PREFIX}EBH_"),
    (0x7B584, 0x744E4, 5, f"{GLUE}INtNt{ALLOC}4sync4Weak{PREFIX}RNtNtBG_5alloc6GlobalEEB1g_"),
    (0x36E948, 0x3678A4, 58,
     f"__RNvXsO_Nt{ALLOC}4syncINtB5_4Weak{PREFIX}RNtNtB7_5alloc6GlobalE{DROP}BN_"),
    (0x811B0, 0x7A110, 5, f"{GLUE}Nt{KECCAK}10Sha3_256V1E{PROVER}"),
    (0x811C4, 0x7A124, 5, f"{GLUE}Nt{KECCAK}10Shake256V1E{PROVER}"),
    (0x2F4090, 0x2ECFEC, 39, f"__RNvNtNt{CORE}4sync6atomic5fence{PROVER}"),
    (0x811D8, 0x7A138, 5, f"{GLUE}Nt{KECCAK}6SpongeE{PROVER}"),
    (0x7D3D4, 0x76334, 5, f"{GLUE}INt{KECCAK}13ClearingWordsKj19_EE{PROVER}"),
    (0x34CFA8, 0x345F04, 5, f"__RNvXs3_{KECCAK}INtB5_13ClearingWordsKj19_E{DROP}{PROVER}"),
)
PRECONDITIONS = (
    (0x30BD40, 0x304C9C, f"__RNvNvMNtNt{CORE}3mem9alignmentNtB4_9Alignment"
                         f"13new_unchecked18precondition_check{PROVER}"),
    (0x30BE78, 0x304DD4, f"__RNvNvMNtNt{CORE}5alloc6layoutNtB4_6Layout"
                         f"29from_size_alignment_unchecked18precondition_check{PROVER}"),
)
STUBS = {
    0x3BBC50: f"__RNvNt{CORE}9panicking16panic_in_cleanup",
    0x3BE32C: "__Unwind_Resume",
    0x3B9B50: f"{GLUE}INtNt{ALLOC}5boxed3BoxShEECs2jGxQmq4UoL_12aho_corasick",
    0x3BC58C: f"__RNvXs0_Nt{CORE}5allocRNtNt{ALLOC}5alloc6GlobalNtB5_9Allocator"
              "10deallocateCs2dfdYrgNczM_4rand",
    0x3BBCB0: f"__RNvNt{CORE}9panicking9panic_fmt",
    0x3BCBB0: "__RNvXs2_CsktDTJKnUJsd_7zeroizeAyj19_NtB5_7Zeroize7zeroizeCscGy0S0Stv4B_4sha3",
}

# Object byte offsets of ADRP,ADD pairs, register, symbol index and anonymous label.
PAGES = (
    (0x36E948 + 4 * 33, 1, 0x2B73, 6760),
    (0x36E948 + 4 * 42, 2, 0x2B74, 6761),
    (0x2F4090 + 4 * 21, 0, 0x258A, 5473),
    (0x2F4090 + 4 * 25, 2, 0x258B, 5475),
)


def page_words(obj):
    """Require exactly four PAGE21/PAGEOFF12 pairs besides the branch records."""
    if (struct.unpack_from("<II", obj, 104 + 56) != (5733288, 134686) or
            struct.unpack_from("<6I", obj, 1088) != (2, 24, 7309040, 30125, 7791040, 5403592)):
        raise ValueError("unexpected prefix object tables")
    pages, words = {}, {}
    for pc, reg, idx, label in PAGES:
        off, = struct.unpack_from("<I", obj, 7309040 + 16 * idx)
        if off >= 5403592 or not obj.startswith(
                f"l_anon.313c563573e37df168c2af3a7a13c9cb.{label}\0".encode(), 7791040 + off):
            raise ValueError("wrong prefix page symbol")
        pages[pc], pages[pc + 4] = 0x3D000000 | idx, 0x4C000000 | idx
        words[pc], words[pc + 4] = 0x90000000 | reg, 0x91000000 | reg << 5 | reg
    selected = {start + 4*i for start, _, count, _ in BODIES for i in range(count)}
    records = inner.link.region(obj, 5733288, 8 * 134686)
    for pc, info in struct.iter_unpack("<II", records):
        if (pc & ~3) in selected and info >> 24 != 0x2D and pages.pop(pc, None) != info:
            raise ValueError("wrong or extra prefix relocation")
    if pages:
        raise ValueError("missing prefix page relocation")
    return words


def rows(text, symbols, calls, image, pages):
    """Check exact body and target identities, including the two layout checks."""
    obj_count = Counter(symbols.values())
    addresses = Counter(image.local.values()) + Counter(image.stubs.values())
    local = [(s, b, name) for s, b, _, name in BODIES] + list(PRECONDITIONS)
    for start, base, name in local:
        if (symbols.get(name) != start or obj_count[start] != 1 or
                image.local.get(name) != base or addresses[base] != 1 or name in image.stubs):
            raise ValueError(f"wrong prefix symbol at {base:#x}")
    for dest, name in STUBS.items():
        if (image.stubs.get(name) != dest or addresses[dest] != 1 or
                name in image.local or name in symbols):
            raise ValueError(f"wrong prefix stub at {dest:#x}")
    for start, base, count, name in BODIES:
        if (min(p for p in obj_count if p > start) != start + 4 * count or
                min(p for p in image.local.values() if p > base) != base + 4 * count):
            raise ValueError(f"wrong prefix extent at {base:#x}")
        original = list(struct.unpack_from(f"<{count}I", text, start))
        sites = []
        for i, word in enumerate(original):
            pc = start + 4*i
            if pc in pages:
                after, = struct.unpack_from("<I", image.text, base - image.base + 4*i)
                if word != pages[pc] or not inner.page_only(word, after) or pc in calls:
                    raise ValueError(f"wrong prefix address pair at {pc:#x}")
                original[i] = after
            elif pc in calls:
                sites.append((i, "prefix", calls[pc]))
        yield f"prefix {base:#x}", name, original, sites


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
    if (words, calls) != (188, 23) or source.count(table[0]) != 1 or (
            "\n" + "\n".join(table) + "\n" not in "\n" + source):
        raise ValueError("PrefixRelease.words differs from the linked bodies")
    return words, calls


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rlib", type=Path)
    parser.add_argument("bundle", type=Path)
    parser.add_argument("--check", action="store_true", help="check the Lean capture (default)")
    args = parser.parse_args()
    words, calls = check(inner.native.object_bytes(args.rlib), args.bundle.read_bytes(),
                         TARGET.read_text(encoding="utf-8"))
    print(f"Checked {words} instructions and {calls} calls in {len(BODIES)} prefix release "
          f"bodies, {len(STUBS)} imported stubs and {len(PAGES)} address pairs.")


if __name__ == "__main__":
    main()
