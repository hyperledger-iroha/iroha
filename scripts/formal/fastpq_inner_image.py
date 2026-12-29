#!/usr/bin/env python3
"""Extract complete arm64 functions for the q77 verifier body.

The two monomorphizations must have identical unlinked instructions and
matching callee roles. Every linked call must resolve to its exact object
symbol. Lean reads both linked displacements and all local branches.
"""
from __future__ import annotations

import argparse
from pathlib import Path
import re
import struct
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import fastpq_link as link
import fastpq_native as native

TARGET = native.TARGET.with_name("BodyImage.lean")
FUNCTIONS = {
    "closure": ("__RNCINvNtNt", "16verify_committed", 128),
    "decoded": ("__RINvNtNt", "14verify_decoded", 69),
    "bound": ("__RINvNtNt", "12verify_bound", 1353),
}
KINDS = ("21AxtTransferSegmentAir", "25ExecutionEffectSegmentAir")
INPUTS = {
    "closure": {24: ("policy", "9preflight"), 62: ("decoder", "12DecodedProof6decode")},
    "decoded": {10: ("binding", "7Context12for_relation")},
    "bound": {
        25: ("first", "10Transcript9challenge"), 79: ("dummy", "9PartialEq2ne"),
        111: ("row", "10Transcript11commit_root"), 150: ("alpha", "11deep_engine6fields"),
        211: ("quotient", "10Transcript11commit_root"), 251: ("z", "11deep_engine6fields"),
        340: ("answers", "10Transcript10commit_ood"), 380: ("lambda", "11deep_engine6fields"),
        539: ("last", "10Transcript11commit_root"), 584: ("challenge", "10Transcript9challenge"),
        677: ("plans", "12DecodedProof9plans_for"), 717: ("geometry", "12DeepGeometry3new"),
        826: ("ood", "12DeepGeometry9check_ood"), 881: ("authenticate", "11deep_engine12authenticate"),
        954: ("chains", "11deep_engine12check_chains"),
        1199: ("root", "10Transcript11commit_root"), 1246: ("beta", "11deep_engine6fields"),
    },
}
FORWARD = {("closure", 108): "decoded", ("decoded", 50): "bound"}
RESULTS = {("bound", 1103): "true", ("bound", 1169): "false", ("bound", 1348): "false"}


def role(owner, i, name):
    if i in INPUTS[owner]:
        site, phrase = INPUTS[owner][i]
        if phrase not in name:
            raise ValueError(f"{owner}+{i}: wrong call for {site}")
        return ".input ." + site
    if site := FORWARD.get((owner, i)):
        if FUNCTIONS[site][1] not in name:
            raise ValueError(f"wrong callee for {site}")
        return ".forward ." + site
    for marker, value in (
        ("13from_residual", ".residual"), ("3Try6branch", ".branch"),
        ("8Iterator4next", ".advance"), ("panic_const", ".panic"),
        ("panic_in_cleanup", ".panic"), ("__Unwind_Resume", ".panic"),
    ):
        if marker in name:
            return value
    return ".silent"


def body(symbols, owner, kind):
    start, marker, length = FUNCTIONS[owner]
    hits = [name for name in symbols if name.startswith(start) and kind in name
            and "13fastpq_prover7backend11deep_engine" + marker in name
            and (owner != "closure" or name.endswith("E0B8_"))]
    if len(hits) != 1:
        raise ValueError(f"expected one {owner} for {kind}")
    base = symbols[hits[0]]
    size = min(p for p in symbols.values() if p > base) - base
    if size != 4 * length:
        raise ValueError(f"unexpected extent for {owner}")
    return hits[0]


def displacement(value, bits):
    sign = 1 << (bits - 1)
    return (value & (sign - 1)) - (value & sign)


def page_only(before, after):
    return (
        before >> 24 == 0x90 and after & 0x9f000000 == 0x90000000
        and (before ^ after) & 31 == 0
    ) or (
        before >> 22 == after >> 22 == 0x244 and (before ^ after) & 1023 == 0
    )


def projection(i, word):
    if word >> 26 == 5:
        return f".jump {i + displacement(word, 26)}"
    if word >> 19 == 0x6e0 and word & 31 == 8:
        tag = {70: "niche", 838: "niche", 90: "different", 506: "present"}.get(i, "tag16")
        return f".{tag} {i + displacement(word >> 5, 14)}"
    if word >> 24 == 0x54:
        tag = {0: "query", 1: "fill", 3: "carry"}.get(word & 31)
        if tag is None:
            raise ValueError("unexpected branch condition")
        return f".{tag} {i + displacement(word >> 5, 19)}"
    if word == 0xd65f03c0:
        return ".ret"
    if word == 0xd4200020:
        return ".trap"
    if (word >> 26) & 7 == 5:
        raise ValueError(f"unexpected control transfer {word:x}")
    return None


# ReportCode.lean executes the two local helpers. Check their full symbol
# extents and exact words in addition to the caller's BL relocation.
ACCESSORS = {
    15: ("12DecodedProof5proof", 2147068, (0xd65f03c0,)),
    1053: ("15GoldilocksFp4V1E3len", 2131684, (0xf9400800, 0xd65f03c0)),
}


def check_try_object(data):
    """Compare the unpatched text and every relocation in the two symbol windows."""
    # RelocationBytes.object_layout proves these section offsets from the load commands.
    raw, _, rel, nrel = struct.unpack_from("<4I", data, 104 + 48)
    if (raw, rel, nrel) != (1192, 5733288, 134686):
        raise ValueError("unexpected Try object layout")
    windows = (("pair", 3802820, 43), ("triple", 3803156, 47))
    lines = ["def objectWords : Tuple → List Nat"]
    for tag, start, size in windows:
        words = struct.unpack_from(f"<{size}I", data, raw + start)
        lines.append(f"  | .{tag} => [" + ",".join(map(hex, words)) + "]")
    entries = []
    for off in range(rel, rel + 8 * nrel, 8):
        pos, = struct.unpack_from("<I", data, off)
        if any(start <= pos < start + 4 * size for _, start, size in windows):
            entries.append(f"({off},[" + ",".join(map(str, data[off:off+8])) + "])")
    lines.extend(["", "def relocations : Records :=", "  [" + ",\n   ".join(entries) + "]"])
    proof = TARGET.parents[2] / "tools/FastpqReportLink.lean"
    source = proof.read_text(encoding="utf-8")
    if len(entries) != 6 or source.count("\n".join(lines) + "\n") != 1:
        raise ValueError("Try object or relocation capture differs")


def check_try(text, syms, calls, image, start):
    """Replay the two Result::branch relocations against ReportTry.body."""
    source = TARGET.with_name("ReportTry.lean").read_text(encoding="utf-8")
    for index, address, original_base, arity, size in (
        (895, 3773984, 3802820, 2, 43), (960, 3774320, 3803156, 3, 47)
    ):
        marker = "6ResultT" + "j" * arity + "E"
        name = calls.get(start + 4 * index, "")
        if (marker not in name or "3Try6branch" not in name or syms.get(name) != original_base
                or image.local.get(name) != address):
            raise ValueError(f"wrong Try callee at word {index}")
        base = syms[name]
        found = re.findall(rf"^  [|] {address} => \[([0-9a-fx, ]+)\]$", source, re.M)
        if (len(found) != 1 or min(v for v in syms.values() if v > base) != base + 4 * size
                or min(v for v in image.local.values() if v > address) != address + 4 * size):
            raise ValueError(f"unexpected Try extent at word {index}")
        words = tuple(int(w, 16) for w in found[0].split(","))
        if words != struct.unpack_from(f"<{size}I", image.text, address - image.base):
            raise ValueError(f"unexpected linked Try body at word {index}")
        for i, word in enumerate(words):
            pos = base + 4 * i
            original, = struct.unpack_from("<I", text, pos)
            if i in (19, 24, 28):
                if (calls.get(pos) != "_memcpy" or original != 0x94000000
                        or word >> 26 != 37
                        or address + 4 * (i + displacement(word, 26)) != image.stubs.get("_memcpy")):
                    raise ValueError(f"wrong Try relocation at word {index}+{i}")
            elif original != word or pos in calls:
                raise ValueError(f"unexpected Try instruction at word {index}+{i}")


def check_helpers(text, syms, calls, image, start):
    for index, (marker, address, words) in ACCESSORS.items():
        symbol = calls.get(start + index * 4, "")
        if marker not in symbol or syms.get(symbol) is None or image.local.get(symbol) != address:
            raise ValueError(f"wrong accessor at word {index}")
        original = syms[symbol]
        data = struct.pack(f"<{len(words)}I", *words)
        offset = address - image.base
        if (min(p for p in syms.values() if p > original) != original + len(data)
                or min(p for p in image.local.values() if p > address) != address + len(data)
                or text[original:original+len(data)] != data
                or image.text[offset:offset+len(data)] != data):
            raise ValueError(f"unexpected accessor body at word {index}")
    for index in (1095, 1101):
        if calls.get(start + index * 4) != "_memcpy" or image.stubs.get("_memcpy") != 3924864:
            raise ValueError(f"wrong report copy at word {index}")
    for index in (1017, 1029, 1039, 1049, 1058):
        symbol = calls.get(start + index * 4, "")
        if not symbol.endswith("24panic_const_add_overflow") or image.stubs.get(symbol) != 3915600:
            raise ValueError(f"wrong overflow handler at word {index}")


def rows(data, linked):
    text, syms, calls = native.text_section(data)
    image = link.linked(linked)
    for owner, (_, _, length) in FUNCTIONS.items():
        labels = [body(syms, owner, k) for k in KINDS]
        starts = [syms[name] for name in labels]
        bases = [image.target(name) for name in labels]
        if owner == "bound":
            for start in starts:
                check_helpers(text, syms, calls, image, start)
                check_try(text, syms, calls, image, start)
        records, marks, seen = [], [], set()
        for i in range(length):
            loc = [s + 4*i for s in starts]
            pcs = [b + 4*i for b in bases]
            before = [struct.unpack_from("<I", text, p)[0] for p in loc]
            after = [struct.unpack_from("<I", image.text, p-image.base)[0] for p in pcs]
            w = before[0]
            if before[1] != w:
                raise ValueError("object bodies differ")
            a, b = after
            if any(x in calls for x in loc) or w >> 26 == 37:
                if w != 0x94000000 or any(x not in calls for x in loc):
                    raise ValueError("missing branch relocation")
                names = [calls[x] for x in loc]
                targets = [image.target(name) for name in names]
                op = role(owner, i, names[0])
                if role(owner, i, names[1]) != op:
                    raise ValueError("mismatched call roles")
                for pc, word, name, target, kind in zip(pcs, after, names, targets, KINDS, strict=True):
                    if any(k in name for k in KINDS) and kind not in name:
                        raise ValueError("wrong relation")
                    if site := FORWARD.get((owner, i)):
                        if name != body(syms, site, kind):
                            raise ValueError("wrong inner function")
                    if word >> 26 != 37 or pc + 4*((word & 0x3ffffff) - (1 << 26 if word & 0x2000000 else 0)) != target:
                        raise ValueError(f"bad linked call {owner}+{i}")
                records.append(f".call {a:#x} {b:#x} {targets[0]} {targets[1]} ({op})")
                seen.add(i)
                mark = {".residual": ".result false", ".panic": ".trap", ".silent": None}.get(op, op)
            else:
                if w == a == b:
                    records.append(f".same {w:#x}")
                elif page_only(w, a) and page_only(w, b):
                    records.append(f".page {w:#x} {a:#x} {b:#x}")
                else:
                    raise ValueError(f"unexpected patched instruction {owner}+{i}")
                mark = projection(i, w)
                if tag := RESULTS.get((owner, i)):
                    mark = ".result " + tag
            if mark:
                marks.append(f"({i},{mark})")
        if not INPUTS[owner].keys() <= seen:
            raise ValueError("missing verifier input")
        yield owner, labels, bases, records, marks, len(seen)


def block(values, group):
    return "[\n  " + ",\n  ".join(", ".join(values[i:i+group])
                                  for i in range(0, len(values), group)) + "]"


def render(data, linked):
    check_try_object(data)
    lines = ["""import Fastpq.Security.BodyDecoder

/-! Generated by scripts/formal/fastpq_inner_image.py.
Each row joins two monomorphizations at the same word index.
The tables include cleanup paths on both sides of the first RET. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(

namespace Fastpq.Security.BodyImage
open BodyDecoder
set_option maxRecDepth 16384
set_option maxHeartbeats 24000000
"""]
    for owner, labels, bases, records, marks, count in rows(data, linked):
        for label in labels:
            lines.append("-- " + label)
        lines += [
            f"def {owner}Base : Bases := ⟨{bases[0]},{bases[1]}⟩",
            f"def {owner}Words : List Record := " + block(records, 4),
            f"def {owner}Code : Table := " + block(marks, 4),
            f"theorem {owner}_scan : scan {owner}Base 0 [] {owner}Words = {owner}Code := by rfl",
            "",
        ]
    return "\n".join(lines) + "\nend Fastpq.Security.BodyImage\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rlib", type=Path)
    parser.add_argument("bundle", type=Path)
    parser.add_argument("--emit", type=Path)
    args = parser.parse_args()
    source = render(native.object_bytes(args.rlib), args.bundle.read_bytes())
    if args.emit:
        args.emit.write_text(source, encoding="utf-8")
    elif source != TARGET.read_text(encoding="utf-8"):
        raise SystemExit("body capture differs")
    print(f"Verified {2 * sum(v[2] for v in FUNCTIONS.values())} linked instructions and "
          f"{2 * source.count('.call ')} calls in six complete arm64 verifier functions.")


if __name__ == "__main__":
    main()
