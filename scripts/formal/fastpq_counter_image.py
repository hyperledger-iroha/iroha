#!/usr/bin/env python3
"""Check the q77 arm64 counter windows and the complete report drop bodies."""
from __future__ import annotations

import argparse
from pathlib import Path
import struct

import fastpq_inner_image as inner

TARGET = inner.TARGET.with_name("CounterImage.lean")
DROP_TARGET = TARGET.with_name("ReportDrop.lean")
DROP_LINK = TARGET.parents[2] / "tools" / "FastpqDropLink.lean"
# Exact unlinked symbol, linked address, instruction count, half-open windows.
OWNERS = (
    ("11verify_tree", 2399824, 2370988, 109, [("tree", 84, 95)]),
    ("12authenticate", 2400260, 2371424, 483, [
        ("save", 5, 6), ("row", 123, 125), ("quotient", 249, 287), ("finishPair", 423, 455),
    ]),
    ("12check_chains", 2402192, 2373356, 23, [("forward", 0, 23)]),
    ("11walk_chains", 855088, 826256, 1508, [
        ("spills", 9, 18), ("clear", 161, 165), ("result", 332, 347),
        ("round", 661, 704), ("increment", 1313, 1335),
    ]),
    ("15Sha3Digest256V1E3len", 2162064, 2133232, 2, [("size", 0, 2)]),
)

# Object offsets, linked addresses and sizes (in words) in ReportDrop.words order.
# Keep symbols with identical bodies separate, including the two one-word drops.
DROP_BODIES = (
    (0x81D0C, 0x7AC6C, 5), (0x81960, 0x7A8C0, 5), (0x7A4A8, 0x73408, 21),
    (0x8171C, 0x7A67C, 33), (0x79F14, 0x72E74, 21), (0x82654, 0x7B5B4, 5),
    (0x3A12C0, 0x39A21C, 1), (0x7BD58, 0x74CB8, 5), (0x327C30, 0x320B8C, 6),
    (0x818DC, 0x7A83C, 5), (0x81890, 0x7A7F0, 19), (0x3A11D4, 0x39A130, 1),
    (0x7BBDC, 0x74B3C, 5), (0x81A70, 0x7A9D0, 5), (0x327508, 0x320464, 9),
    (0x81708, 0x7A668, 5), (0x32725C, 0x3201B8, 9), (0x7B50C, 0x7446C, 5),
    (0x36B19C, 0x3640F8, 20),
)
DROP_SITES = {1106: 0x7AC6C, 1110: 0x7A8C0, 1114: 0x3B9AF0, 1117: 0x73408, 1120: 0x7A67C}
# The imported contracts refer to these exact indirect symbols, including the
# monomorphization suffix. A stub with the same Rust method name is insufficient.
DROP_STUBS = {
    0x3B9AF0: "__RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtCs8Hh7wWMBHrQ_5alloc"
              "3vec3VecmEECs2jGxQmq4UoL_12aho_corasick",
    0x3B9B5C: "__RINvNtCs3bJEMBXHbwl_4core3ptr9drop_glueINtNtCs8Hh7wWMBHrQ_5alloc"
              "5boxed3BoxSyEECs76YiIdv2QHV_4blst",
    0x3BC22C: "__RNvXNtCshylZJwoxcu0_10fastpq_isi9keccak256NtB2_15Sha3Digest256V1"
              "NtCsktDTJKnUJsd_7zeroize7Zeroize7zeroize",
    0x3BB1F4: "__RNvMs3_NtCs8Hh7wWMBHrQ_5alloc7raw_vecNtB5_11RawVecInner10deallocate"
              "Cs8oReNpO1Fbe_11pem_rfc7468",
}


def check_drop_sites(text, syms, calls, image):
    """Match both verify_bound instantiations to the five post-store drop calls."""
    for dest, symbol in DROP_STUBS.items():
        if (image.stubs.get(symbol) != dest or dest in image.local.values() or
                sum(v == dest for v in image.stubs.values()) != 1 or symbol in image.local):
            raise ValueError(f"wrong drop stub at {dest:#x}")
    for kind in inner.KINDS:
        caller = inner.body(syms, "bound", kind)
        base = image.target(caller)
        for i, dest in DROP_SITES.items():
            loc, pc = syms[caller] + 4 * i, base + 4 * i
            raw, = struct.unpack_from("<I", text, loc)
            live, = struct.unpack("<I", inner.link.region(image.text, pc - image.base, 4))
            if (caller not in image.local or raw != 0x94000000 or live >> 26 != 37 or
                    loc not in calls or image.target(calls[loc]) != dest or
                    pc + 4 * inner.displacement(live, 26) != dest):
                raise ValueError(f"wrong drop call at {kind}+{i}")


def drop_rows(text, syms, calls, image):
    """Resolve every object BL and compare all other words, including unwind paths."""
    for start, base, count in DROP_BODIES:
        names = [n for n, p in image.local.items() if p == base]
        if (len(names) != 1 or syms.get(names[0]) != start or base in image.stubs.values() or
                sum(p == start for p in syms.values()) != 1):
            raise ValueError(f"wrong drop symbol at {base:#x}")
        if (min(p for p in syms.values() if p > start) != start + 4 * count or
                min(p for p in image.local.values() if p > base) != base + 4 * count):
            raise ValueError(f"wrong drop extent at {base:#x}")
        words = struct.unpack_from(f"<{count}I", text, start)
        sites = [(i, "drop", calls[start + 4*i]) for i in range(count) if start + 4*i in calls]
        yield f"drop {base:#x}", names[0], words, sites


def check_drops(obj, linked, source):
    """Regenerate the complete Lean table, rejecting omitted, extra and duplicate rows."""
    text, syms, calls = inner.native.text_section(obj)
    image = inner.link.linked(linked)
    check_drop_sites(text, syms, calls, image)
    rows = drop_rows(text, syms, calls, image)
    table = ["def words : Nat → List Nat"]
    count = relocations = 0
    for _, base, words, destinations in inner.link.resolve(image, rows):
        table.append(f"  | {base:#x} => [" + ",".join(map(hex, words)) + "]")
        count += len(words)
        relocations += len(destinations)
    table.append("  | _ => []")
    if (count, relocations) != (185, 32):
        raise ValueError("unexpected drop instruction or call count")
    if source.count(table[0]) != 1 or "\n" + "\n".join(table) + "\n\n" not in source:
        raise ValueError("ReportDrop.words differs from the linked bodies")
    return len(DROP_BODIES), count, relocations


def drop_capture(obj, linked):
    """Retain raw relocation_info, object text, nlist records and indirect stub indices.

    The offsets come from RelocationBytes.obj and .exe and the captured
    __stubs and LC_DYSYMTAB commands. Never infer a target from a linked BL.
    """
    text, _, calls = inner.native.text_section(obj)
    if (struct.unpack_from("<QQ", linked, 184 + 32) != (3902940, 21960) or
            struct.unpack_from("<II", linked, 184 + 68) != (0, 12)):
        raise ValueError("incorrect drop stub layout")
    image = inner.link.linked(linked)
    positions = {}
    for i in range(134686):
        pos = 5733288 + 8*i
        pc, info = struct.unpack_from("<II", obj, pos)
        if info >> 24 == 0x2d:
            positions[pc] = (pos, info & 0xffffff)
    # Read the complete symbol labels, including Rust disambiguators.
    names = {}
    for i in range(23105):
        index, = struct.unpack_from("<I", linked, 7944632 + 16*i)
        start = 8329032 + index
        name = linked[start:linked.index(b"\0", start)].decode("utf-8")
        if name in image.local or name in image.stubs:
            if name in names:
                raise ValueError("ambiguous drop label")
            names[name] = i
    labels, regions = {}, []
    total = 0
    for start, base, count in DROP_BODIES:
        words = struct.unpack_from(f"<{count}I", text, start)
        rels = []
        for i, word in enumerate(words):
            pc = start + 4*i
            if word >> 26 != 37:
                if pc in positions:
                    raise ValueError("unexpected relocation on drop instruction")
                continue
            if word != 0x94000000 or pc not in positions or pc not in calls:
                raise ValueError("missing drop relocation or nonzero addend")
            pos, idx = positions[pc]
            rels.append(f"({pos},{list(obj[pos:pos+8])})")
            old = 7309040 + 16*idx
            name = calls[pc]
            new_index = names[name]
            new = 7944632 + 16*new_index
            off, = struct.unpack_from("<I", obj, old)
            if obj[7791040+off:obj.index(b"\0", 7791040+off)] != name.encode():
                raise ValueError("mismatched drop symbol index")
            stub = "none"
            if name in image.stubs:
                slot = (image.stubs[name] - 3902940) // 12
                at = 8314312 + slot*4
                if not 0 <= slot < 1830 or struct.unpack_from("<I", linked, at)[0] != new_index:
                    raise ValueError("incorrect indirect drop symbol")
                stub = f"some ({at},{list(linked[at:at+4])})"
            labels[idx] = (f'  | {idx} => some ⟨{list(obj[old:old+16])},{new_index},'
                           f'{list(linked[new:new+16])},{stub}⟩')
        total += len(rels)
        body = "[" + ",".join(map(hex, words)) + "]"
        regions.append(f"  | .at{base:x} => ⟨{start},{base},{body},[{','.join(rels)}]⟩")
    if total != 32:
        raise ValueError("unexpected drop relocation count")
    return "\n".join([
        "inductive Body where", "  | " + " | ".join(f"at{b:x}" for _, b, _ in DROP_BODIES),
        "  deriving DecidableEq, Repr", "", "def region : Body → Region", *regions,
        "", "def pair : Nat → Option Symbol", *[labels[i] for i in sorted(labels)],
        "  | _ => none", "",
    ])


def windows(obj, linked):
    text, syms, calls = inner.native.text_section(obj)
    image = inner.link.linked(linked)
    for marker, start, base, count, regions in OWNERS:
        found = [n for n, p in syms.items() if p == start and marker in n]
        if len(found) != 1 or image.local.get(found[0]) != base:
            raise ValueError(f"wrong counter symbol {marker}")
        if (min(v for v in syms.values() if v > start) != start + 4 * count or
                min(v for v in image.local.values() if v > base) != base + 4 * count):
            raise ValueError(f"wrong counter extent {marker}")
        for name, lo, hi in regions:
            words = []
            for i in range(lo, hi):
                loc, pc = start + 4 * i, base + 4 * i
                raw, = struct.unpack_from("<I", text, loc)
                live, = struct.unpack_from("<I", image.text, pc - image.base)
                if loc in calls or live >> 26 == 37 or raw >> 26 == 37:
                    if (raw != 0x94000000 or live >> 26 != 37 or loc not in calls or
                            image.target(calls[loc]) != pc + 4 * inner.displacement(live, 26)):
                        raise ValueError(f"bad counter call {name}+{i-lo}")
                    words.append(f".call {image.target(calls[loc])}")
                elif live == raw:
                    words.append(f".same {live:#x}")
                elif inner.page_only(raw, live):
                    words.append(f".page {raw:#x} {live:#x}")
                else:
                    raise ValueError(f"unexplained counter patch {name}+{i-lo}")
            yield name, base, lo, words


def render(obj, linked):
    lines = ["""import Fastpq.Security.ReportPayment

/-! Generated by scripts/formal/fastpq_counter_image.py.
Contiguous windows of the work arithmetic in the captured q77 object.
The object contains zero-addend calls. Lean computes each displacement.
Page fixups outside the arithmetic use the observed linked word. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_tree(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.CounterImage

inductive Word where
  | same (w : Nat)
  | call (dest : Nat)
  | page (raw linked : Nat)

structure Slice where
  base : Nat
  first : Nat
  words : List Word
"""]
    for name, base, lo, words in windows(obj, linked):
        block = ",\n    ".join(",".join(words[i:i+5]) for i in range(0, len(words), 5))
        lines.append(f"def {name} : Slice := ⟨{base},{lo},\n   [{block}]⟩\n")
    return "\n".join(lines) + "\nend Fastpq.Security.CounterImage\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rlib", type=Path)
    parser.add_argument("bundle", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--emit", type=Path, help="emit CounterImage.lean after checking the drops")
    mode.add_argument("--check", action="store_true", help="compare both Lean captures (default)")
    args = parser.parse_args()
    obj, linked = inner.native.object_bytes(args.rlib), args.bundle.read_bytes()
    source = render(obj, linked)
    bodies, words, calls = check_drops(obj, linked, DROP_TARGET.read_text(encoding="utf-8"))
    if "\n" + drop_capture(obj, linked) + "\n" not in DROP_LINK.read_text(encoding="utf-8"):
        raise SystemExit("drop relocation capture differs")
    if args.emit:
        args.emit.write_text(source, encoding="utf-8")
    elif source != TARGET.read_text(encoding="utf-8"):
        raise SystemExit("counter capture differs")
    count = sum(source.count("." + tag + " ") for tag in ("same", "page", "call"))
    print(f"Checked {count} counter instructions "
          f"and {source.count('.call ')} call sites in {len(OWNERS)} functions.")
    print(f"Checked {words} instructions and {calls} calls in {bodies} complete drop bodies, "
          f"{len(DROP_STUBS)} imported stubs and {len(inner.KINDS)*len(DROP_SITES)} caller sites.")


if __name__ == "__main__":
    main()
