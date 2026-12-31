#!/usr/bin/env python3
"""Check the q77 DecodedProof cleanup tree and the two calling closures.

The reviewed development object has one codegen unit. Compare the original
instructions and raw BRANCH26 records with the linked text, the symbol tables,
the indirect stub indices and the two standalone Lean captures.
"""
from __future__ import annotations

import argparse
from collections import Counter
from pathlib import Path
import struct

import fastpq_inner_image as inner

TARGET = inner.TARGET.parents[2] / "tools/FastpqDecodedImage.lean"
LINK = TARGET.with_name("FastpqDecodedLink.lean")
CORE = "Cs3bJEMBXHbwl_4core"
ALLOC = "Cs8Hh7wWMBHrQ_5alloc"
PROVER = "Cs1iZF1kFz48M_13fastpq_prover"
GLUE = f"__RINvNt{CORE}3ptr9drop_glue"
PROOF = f"NtNtNt{PROVER}7backend10deep_proof"
MERKLE = f"NtNtNt{PROVER}7backend17merkle_multiproof"
PLAN = MERKLE + "14MultiproofPlan"
DROP = f"NtNtNt{CORE}3ops4drop4Drop4drop"
VEC = f"INtNt{ALLOC}3vec3Vec"
RAW = f"INtNt{ALLOC}7raw_vec6RawVec"
VEC_DROP = f"__RNvXsp_Nt{ALLOC}3vecINtB5_3Vec"
RAW_DROP = f"__RNvXs1_Nt{ALLOC}7raw_vecINtB5_6RawVec"
ROW = PROOF + "10RowOpening"
QUOTIENT = PROOF + "19QuotientMaskOpening"
ROUND = PROOF + "8FriRound"
GROUP = PROOF + "8FriGroup"
ELEMENT = f"NtNt{PROVER}5field15GoldilocksFp4V1"
SIBLING = MERKLE + "15SiblingPosition"

# Object text offset, linked address, exact symbol extent in words and full name.
BODIES = (
    (0x81278, 0x7A1D8, 23, f"{GLUE}{PROOF}12DecodedProofEBH_"),
    (0x813EC, 0x7A34C, 95, f"{GLUE}{PROOF}9DeepProofEBH_"),
    (0x812D4, 0x7A234, 47, f"{GLUE}{PROOF}12OpeningPlansEBH_"),
    (0x811EC, 0x7A14C, 35, f"{GLUE}{PROOF}10OodAnswersEBH_"),
    (0x7A748, 0x736A8, 21, f"{GLUE}{VEC}{ROW}EEB1e_"),
    (0x7A79C, 0x736FC, 21, f"{GLUE}{VEC}{QUOTIENT}EEB1e_"),
    (0x7A844, 0x737A4, 21, f"{GLUE}{VEC}{ROUND}EEB1e_"),
    (0x7A4A8, 0x73408, 21, f"{GLUE}{VEC}{ELEMENT}EEB1c_"),
    (0x81EFC, 0x7AE5C, 23, f"{GLUE}{PLAN}EBH_"),
    (0x7801C, 0x70F7C, 7, f"{GLUE}A{VEC}jEj5_E{PROVER}"),
    (0x780E0, 0x71040, 7, f"{GLUE}A{PLAN}j5_EBI_"),
    (0x3A1318, 0x39A274, 1, f"{VEC_DROP}{ROW}E{DROP}BL_"),
    (0x7BDF8, 0x74D58, 5, f"{GLUE}{RAW}{ROW}EEB1l_"),
    (0x3A131C, 0x39A278, 1, f"{VEC_DROP}{QUOTIENT}E{DROP}BL_"),
    (0x7BE0C, 0x74D6C, 5, f"{GLUE}{RAW}{QUOTIENT}EEB1l_"),
    (0x3A1324, 0x39A280, 8, f"{VEC_DROP}{ROUND}E{DROP}BL_"),
    (0x7BE34, 0x74D94, 5, f"{GLUE}{RAW}{ROUND}EEB1l_"),
    (0x3A12C0, 0x39A21C, 1, f"{VEC_DROP}{ELEMENT}E{DROP}BJ_"),
    (0x7BD58, 0x74CB8, 5, f"{GLUE}{RAW}{ELEMENT}EEB1j_"),
    (0x7A9E8, 0x73948, 21, f"{GLUE}{VEC}{SIBLING}EEB1e_"),
    (0x84380, 0x7D2E0, 47, f"{GLUE}S{PLAN}EBI_"),
    (0x327624, 0x320580, 9, f"{RAW_DROP}{ROW}E{DROP}BS_"),
    (0x327648, 0x3205A4, 9, f"{RAW_DROP}{QUOTIENT}E{DROP}BS_"),
    (0x84208, 0x7D168, 47, f"{GLUE}S{ROUND}EBI_"),
    (0x327690, 0x3205EC, 9, f"{RAW_DROP}{ROUND}E{DROP}BS_"),
    (0x327508, 0x320464, 9, f"{RAW_DROP}{ELEMENT}E{DROP}BQ_"),
    (0x3A138C, 0x39A2E8, 1, f"{VEC_DROP}{SIBLING}E{DROP}BL_"),
    (0x7BE98, 0x74DF8, 5, f"{GLUE}{RAW}{SIBLING}EEB1l_"),
    (0x81390, 0x7A2F0, 23, f"{GLUE}{ROUND}EBH_"),
    (0x327744, 0x3206A0, 9, f"{RAW_DROP}{SIBLING}E{DROP}BS_"),
    (0x7A7F0, 0x73750, 21, f"{GLUE}{VEC}{GROUP}EEB1e_"),
    (0x3A1320, 0x39A27C, 1, f"{VEC_DROP}{GROUP}E{DROP}BL_"),
    (0x7BE20, 0x74D80, 5, f"{GLUE}{RAW}{GROUP}EEB1l_"),
    (0x32766C, 0x3205C8, 9, f"{RAW_DROP}{GROUP}E{DROP}BS_"),
)
STUBS = {
    0x3B9A9C: f"{GLUE}{VEC}NtNtNtCsFu1BwXrjTO_16iroha_data_model"
              "6fastpq10commitment18FastpqCommitmentV1EEB1e_",
    0x3B9AE4: f"{GLUE}{VEC}jEECs68CIwjwqytR_14sorafs_chunker",
    0x3B9F7C: f"{GLUE}S{VEC}jEECs6Bzw9WNVL1r_11iroha_plonk",
    0x3BB1F4: f"__RNvMs3_Nt{ALLOC}7raw_vecNtB5_11RawVecInner10deallocateCs8oReNpO1Fbe_11pem_rfc7468",
    0x3BBC50: f"__RNvNt{CORE}9panicking16panic_in_cleanup",
    0x3BE32C: "__Unwind_Resume",
}
CLOSURE = f"__RNCINvNtNt{PROVER}7backend11deep_engine16verify_committedNtNtB6_"
CALLERS = (
    (0x16E754, 0x1676B4, 128, f"{CLOSURE}17compact_axt_batch21AxtTransferSegmentAirE0B8_"),
    (0x16E958, 0x1678B8, 128, f"{CLOSURE}30compact_execution_effect_batch25ExecutionEffectSegmentAirE0B8_"),
)
IMPORTS = ("dropCommitments", "dropIndices", "dropIndexSlice", "deallocate",
           "panicInCleanup", "unwindResume")
ROOT = BODIES[0][1]
# Only the closure slice between the unwind and success calls is needed.
WINDOWS = [(s, b, n) for s, b, n, _ in BODIES] + [
    (s + 4*111, b + 4*111, 8) for s, b, _, _ in CALLERS
]


def check_symbols(symbols, image):
    """Require one definition per local symbol, exact extents and unique imports."""
    old = Counter(symbols.values())
    new = Counter(image.local.values()) + Counter(image.stubs.values())
    for start, base, size, name in (*BODIES, *CALLERS):
        if (symbols.get(name) != start or image.local.get(name) != base or
                old[start] != 1 or new[base] != 1 or name in image.stubs):
            raise ValueError(f"wrong cleanup symbol at {base:#x}")
        if (min(x for x in old if x > start) != start + 4*size or
                min(x for x in image.local.values() if x > base) != base + 4*size):
            raise ValueError(f"wrong cleanup extent at {base:#x}")
    for addr, name in STUBS.items():
        if image.stubs.get(name) != addr or new[addr] != 1 or name in image.local or name in symbols:
            raise ValueError(f"wrong cleanup stub at {addr:#x}")


def selected_records(obj):
    """Check the entire object relocation table for overlaps with these windows."""
    if (struct.unpack_from("<QQ4I", obj, 104+32) != (0, 3901204, 1192, 2, 5733288, 134686) or
            struct.unpack_from("<6I", obj, 1088) != (2, 24, 7309040, 30125, 7791040, 5403592)):
        raise ValueError("unexpected cleanup object tables")
    selected = {s+4*i for s, _, n in WINDOWS for i in range(n)}
    # A malformed wide or unaligned fixup can start just before a selected word.
    preceding = {s - i for s, _, _ in WINDOWS for i in range(1, 8)}
    records = inner.link.region(obj, 5733288, 134686*8)
    result = {}
    for j, (pc, info) in enumerate(struct.iter_unpack("<II", records)):
        if (pc & ~3) not in selected:
            if pc in preceding:
                width = 1 << ((info >> 25) & 3)
                if ((pc + width - 1) & ~3) in selected:
                    raise ValueError("overlapping cleanup relocation")
            continue
        if pc % 4 or info >> 24 != 0x2D or pc in result:
            raise ValueError("unexpected cleanup relocation")
        result[pc] = (5733288 + 8*j, info & 0xFFFFFF)
    return result


def name_rows(data, sym, count, strings, size):
    """Capture each selected nlist and its independently located C string."""
    selected = {name for _, _, _, name in (*BODIES, *CALLERS)} | set(STUBS.values())
    names = {}
    table = inner.link.region(data, strings, size)
    for i in range(count):
        row = inner.link.region(data, sym + 16*i, 16)
        off, = struct.unpack_from("<I", row)
        raw = table[off:table.index(b"\0", off)+1]
        name = raw[:-1].decode("utf-8")
        if name not in selected:
            continue
        if name in names:
            raise ValueError("duplicate cleanup symbol")
        names[name] = (i, list(row), f"⟨{strings+off},{len(raw)},0x{raw.hex()}⟩")
    if set(names) != selected:
        raise ValueError("missing cleanup label")
    return names


def symbol_pairs(obj, linked):
    """Keep the exact source and destination name records and six stub indices."""
    if (struct.unpack_from("<QQ4I", linked, 104+32) != (1736, 3901204, 1736, 2, 0, 0) or
            struct.unpack_from("<QQI", linked, 184+32) != (3902940, 21960, 3902940) or
            struct.unpack_from("<II", linked, 184+68) != (0, 12) or
            struct.unpack_from("<6I", linked, 1408) != (2, 24, 7944632, 23105, 8329032, 5089216) or
            struct.unpack_from("<II", linked, 1432+56) != (8314312, 3679)):
        raise ValueError("unexpected cleanup bundle tables")
    old = name_rows(obj, 7309040, 30125, 7791040, 5403592)
    new = name_rows(linked, 7944632, 23105, 8329032, 5089216)
    imports = {name: addr for addr, name in STUBS.items()}
    labels = {}
    for name, (i, original, before) in old.items():
        j, live, after = new[name]
        indirect = "none"
        if name in imports:
            slot, rem = divmod(imports[name]-3902940, 12)
            at = 8314312 + 4*slot
            if rem or not 0 <= slot < 1830 or struct.unpack_from("<I", linked, at) != (j,):
                raise ValueError("incorrect indirect cleanup symbol")
            indirect = f"some ({at},{list(linked[at:at+4])})"
        labels[i] = f"  | {i} => some ⟨{original},{before},{j},{live},{after},{indirect}⟩"
    return {name: row[0] for name, row in old.items()}, list(labels.values())


def binding_layout(linked):
    """Check dyld segment two, library ordinal one and the shared binder GOT slot."""
    # The lazy bytecode names a segment number, not a file offset. The first
    # three commands are __TEXT, __DATA_CONST, __DATA, in that order.
    segments = [(32, 712, b"__TEXT", 0, 5193728),
                (744, 232, b"__DATA_CONST", 5193728, 131072),
                (976, 312, b"__DATA", 5324800, 49152)]
    for pos, size, name, start, length in segments:
        if struct.unpack_from("<II16s4Q", linked, pos) != (
                25, size, name.ljust(16, b"\0"), start, length, start, length):
            raise ValueError("unexpected lazy binding segment")
    sections = [(264, b"__stub_helper", b"__TEXT", 3924900, 21984, 0x80000400, 0),
                (896, b"__got", b"__DATA_CONST", 5323432, 152, 6, 1830),
                (1048, b"__la_symbol_ptr", b"__DATA", 5324800, 14640, 7, 1849)]
    for pos, name, segment, addr, size, flags, first in sections:
        if (struct.unpack_from("<16s16sQQI", linked, pos) !=
                (name.ljust(16, b"\0"), segment.ljust(16, b"\0"), addr, size, addr) or
                struct.unpack_from("<II", linked, pos+64) != (flags, first)):
            raise ValueError("unexpected lazy binding section")
    # Check all intervening command kinds and sizes through LC_LOAD_DYLIB.
    pos = 1288
    for cmd, n in [(25, 72), (0x80000022, 48), (2, 24), (11, 80),
                   (27, 24), (50, 32), (42, 16), (12, 56)]:
        if struct.unpack_from("<II", linked, pos) != (cmd, n):
            raise ValueError("unexpected lazy binding load command")
        pos += n
    if (struct.unpack_from("<II", linked, 1360+32) != (5406952, 232360) or
            struct.unpack_from("<I", linked, 1584+8) != (24,) or
            not linked.startswith(b"/usr/lib/libSystem.B.dylib\0", 1584+24) or
            struct.unpack_from("<I", linked, 8314312+4*1830) != (23104,) or
            struct.unpack_from("<IBBHQ", linked, 7944632+16*23104) != (4717435, 1, 0, 256, 0) or
            not linked.startswith(b"dyld_stub_binder\0", 8329032+4717435)):
        raise ValueError("unexpected lazy binding layout")


def stub_rows(linked, indices):
    """Read indirect lazy pointer indices, ADRP/LDR/BR stubs and helper bytecode."""
    binding_layout(linked)
    binder = struct.unpack_from("<6I", linked, 3924900)
    yield "def binder : List Nat := [" + ",".join(map(hex, binder)) + "]"
    yield ""
    yield "inductive External where"
    yield "  | " + " | ".join(IMPORTS)
    yield "  deriving DecidableEq, Repr"
    yield ""
    yield "def stub : External → Nat"
    for alias in IMPORTS:
        yield f"  | .{alias} => DecodedImage.{alias}"
    yield ""
    yield "def lazyData : External → ImportData"
    for alias, (addr, name) in zip(IMPORTS, STUBS.items(), strict=True):
        slot = (addr - 3902940) // 12
        a, b, c = struct.unpack_from("<3I", linked, addr)
        cell = 5324800 + 8*slot
        at = 8314312 + 4*(1849+slot)
        if linked[at:at+4] != linked[8314312+slot*4:8314316+slot*4]:
            raise ValueError("wrong lazy pointer symbol")
        helper, = struct.unpack_from("<Q", linked, cell)
        if not 3924924 <= helper < 3924900+21984 or (helper - 3924924) % 12:
            raise ValueError("wrong lazy helper address")
        literal, branch, record = struct.unpack_from("<3I", linked, helper)
        if record + 8 + len(name) > 232360:
            raise ValueError("invalid lazy binding record")
        stream = inner.link.region(linked, 5406952 + record, 8 + len(name))
        if stream[5:] != name.encode() + b"\0\x90\0":
            raise ValueError("wrong lazy binding label")
        yield (f"  | .{alias} => ⟨{indices[name]},{a:#x},{b:#x},{c:#x},{cell:#x},"
               f"{at},{list(linked[at:at+4])},{helper:#x},{literal:#x},{branch:#x},"
               f"{record:#x},{list(stream)}⟩")


def branches(text, image, calls, records, indices, start, base, count):
    """Compare one body, resolving zero-addend branches using only object symbols."""
    src = struct.unpack_from(f"<{count}I", text, start)
    dst = struct.unpack_from(f"<{count}I", image.text, base-image.base)
    sites = []
    for i, (raw, word) in enumerate(zip(src, dst, strict=True)):
        pc = start + 4*i
        if raw >> 26 != 37:
            if raw != word or pc in records or pc in calls:
                raise ValueError(f"unexpected cleanup patch at {pc:#x}")
            continue
        if raw != 0x94000000 or pc not in records or pc not in calls:
            raise ValueError(f"missing cleanup relocation or nonzero addend at {pc:#x}")
        pos, idx = records[pc]
        name = calls[pc]
        dest = image.target(name)
        if (idx != indices.get(name) or word >> 26 != 37 or
                base + 4*(i + inner.displacement(word, 26)) != dest):
            raise ValueError(f"wrong cleanup call at {pc:#x}")
        sites.append((i, pos, dest))
    return src, dst, sites


def capture(obj, linked):
    """Extract the linked word table and sparse pre-link data used by Lean."""
    records = selected_records(obj)
    indices, labels = symbol_pairs(obj, linked)
    text, symbols, calls = inner.native.text_section(obj)
    image = inner.link.linked(linked)
    check_symbols(symbols, image)
    bases = [b for _, b, _, _ in BODIES]
    table = [f"def root := {ROOT:#x}"]
    table.extend(f"def {alias} := {addr:#x}" for alias, addr in zip(IMPORTS, STUBS, strict=True))
    table.extend(["", "def bodies : List Nat :=", "  [" + ",".join(map(hex, bases)) + "]",
                  "", "def words : Nat → List Nat"])
    regions = []
    edges = {}
    for (start, base, count), (owner, _, _, name) in zip(WINDOWS, (*BODIES, *CALLERS), strict=True):
        src, dst, sites = branches(text, image, calls, records, indices, start, base, count)
        if base in bases:
            table.append(f"  | {base:#x} => [" + ",".join(map(hex, dst)) + "]")
            edges[base] = [dest for _, _, dest in sites]
        elif [(i, dest) for i, _, dest in sites] != [(0, ROOT), (7, ROOT)]:
            raise ValueError("incorrect closure cleanup calls")
        relocs = ",".join(f"({p},{list(obj[p:p+8])})" for _, p, _ in sites)
        raw = ",".join(map(hex, src))
        regions.append(f"  | .at{base:x} => ⟨{indices[name]},{start-owner},{start},{base},"
                       f"[{raw}],[{relocs}]⟩")
    # Reconstruct reachability independently of the order of the reviewed symbols.
    seen, pending = set(), [ROOT]
    while pending:
        dest = pending.pop()
        if dest not in seen:
            seen.add(dest)
            pending.extend(edges.get(dest, []))
    counts = sum(n for _, _, n, _ in BODIES), sum(map(len, edges.values()))
    if (seen != set(bases) | STUBS.keys() or counts != (577, 101) or
            len(records) != counts[1] + 2*len(CALLERS)):
        raise ValueError("unexpected cleanup graph")
    table.append("  | _ => []")
    proof = ["inductive Body where", "  | " + " | ".join(f"at{b:x}" for _, b, _ in WINDOWS),
             "  deriving DecidableEq, Repr", "", "def region : Body → Region", *regions,
             "", "def pair : Nat → Option Symbol", *labels, "  | _ => none", "",
             *stub_rows(linked, indices)]
    return counts, ("\n".join(table), "\n".join(proof))


def check(obj, linked, source, proof):
    """Reject stale Lean captures, including unused nlist fields and raw record offsets."""
    counts, captures = capture(obj, linked)
    for code, expected in zip((source, proof), captures, strict=True):
        header = expected.splitlines()[0]
        if code.count(header) != 1 or f"\n{expected}\n" not in f"\n{code}":
            raise ValueError(f"stale Lean cleanup capture starting at {header}")
    return counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare both Lean captures (default)")
    parser.add_argument("rlib", type=Path)
    parser.add_argument("bundle", type=Path)
    args = parser.parse_args()
    words, calls = check(inner.native.object_bytes(args.rlib), args.bundle.read_bytes(),
                         TARGET.read_text(encoding="utf-8"), LINK.read_text(encoding="utf-8"))
    print(f"Checked {words} instructions and {calls} calls in {len(BODIES)} cleanup routines, "
          f"{len(STUBS)} imported stubs and lazy bindings, four calls from two verifier closures.")


if __name__ == "__main__":
    main()
