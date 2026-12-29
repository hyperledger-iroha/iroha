#!/usr/bin/env python3
"""Check the external transaction borrow through fee input and the Initial meter.

--mir accepts full Core MIR or the --extract selection. --lean compares
the rows executed by FastpqDispatchFeeMir. Each row names its defining
block and local transfers. Loads and calls outside this projection are
covered by the item fingerprints, not executed by the model.
"""
from __future__ import annotations

import argparse
import hashlib
import mmap
from pathlib import Path
import re

from fastpq_transfer_dispatch_mir import Function, PINS, PREFIX, require

KEYS = ("external", "signed", "fee_input", "transaction", "validate", "execute_fee", "body", "original", "meter")
OWNERS = {PINS[k][0]: k for k in KEYS}


def items(data: bytes | mmap.mmap) -> dict[str, str]:
    """Slice only the selected top-level compiler owners."""
    out = {}
    start = 0
    while (start := data.find(b"fn ", start)) >= 0:
        if start and data[start-1:start] != b"\n":
            start += 3
            continue
        end = data.find(b"\n", start)
        require(end >= 0, "truncated function header")
        name = data[start+3:end].split(b"(", 1)[0]
        if name.startswith((b"tx::<impl at ", b"executor::<impl at ", b"executable_source::<impl at ")):
            owner = PREFIX.sub("", name.decode())
            if owner in OWNERS:
                key = OWNERS[owner]
                require(key not in out, f"duplicate compiler item {key}")
                stop = data.find(b"\n}", end)
                require(stop >= 0 and data[stop+2:stop+3] in (b"", b"\n"), f"truncated item {key}")
                body = data[start:stop+2].decode()
                require("\nfn " not in body, f"nested function in {key}")
                out[key] = PREFIX.sub("", body)
        start = end
    require(out.keys() == set(KEYS), f"missing compiler items {sorted(set(KEYS)-out.keys())}")
    return out


def read(path: Path) -> dict[str, str]:
    with path.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
        return items(data)


def selection(parts: dict[str, str]) -> bytes:
    return ("\n\n".join(parts[key] for key in KEYS) + "\n").encode()


def project(parts: dict[str, str]) -> bytes:
    """Read local numbers from MIR in call order, including callee return places."""
    g = {key: Function(key, parts[key]) for key in KEYS}
    g["external"].order(23, 24, 26)
    g["external"].expect(24, "discriminant((*_27))", "[0: bb26,")
    g["signed"].order(45, 46, 47, 48, 49, 127)
    g["signed"].expect(46, "::validate_stateful_admission(copy _55, copy _2,")
    g["signed"].expect(48, "discriminant(_58)", "[0: bb49, 1: bb50,")
    g["fee_input"].order(0, 1, 2)
    g["validate"].order(0, 1, 3, 4)
    g["validate"].expect(3, "_8 = <executor::Executor as Clone>::clone(copy _9)")
    g["validate"].expect(4, "_7 = &_8;")
    g["body"].order(0, 41, 42, 43, 337, 338, 339, 340, 349, 351, 352)
    g["body"].expect(41, "_59 =", "::authority(copy _6)")
    g["body"].expect(42, "_58 = &_59; _60 = &_3;", "::ne(move _58, move _60)")
    g["body"].expect(43, "[0: bb46, otherwise: bb44]")
    require(not g["body"].reaches(44, 352), "authority mismatch reaches meter")
    g["body"].expect(339, "discriminant((_492.1:", "[0: bb340,")
    g["body"].expect(340, "discriminant((*_773))", "[0: bb349, 1: bb349,")
    g["body"].expect(349, "switchInt(copy _19) -> [0: bb351, otherwise: bb350]")
    g["original"].expect(0, "discriminant((*_1))", "[0: bb6,")
    g["meter"].order(0, 39, 40, 41, 42, 43, 44, 45, 84, 86)
    g["meter"].expect(44, "discriminant(_79)", "[0: bb46, 1: bb45,")
    rows = []

    def match(fn, bb, pattern):
        found = list(re.finditer(pattern.replace("@", r"_(\d+)"), g[fn].nodes[bb]))
        require(len(found) == 1, f"{fn} bb{bb}: expected {pattern}")
        return found[0].groups()

    def assign(fn, bb, pattern, op="pass"):
        dest, src = match(fn, bb, pattern)
        rows.append(f"{fn} {bb} {op} {fn} {src} {fn} {dest}")

    def call(fn, bb, pattern, to, params):
        args = match(fn, bb, pattern)
        rows.append(f"{fn} {bb} pass {fn} {','.join(args)} {to} {params}")

    def accessor(fn, bb, method, to):
        result, arg = match(fn, bb, rf"@ = [^;]*::{method}\(copy @\)")
        rows.append(f"{fn} {bb} pass {fn} {arg} {to} 1")
        if to == "fee_input":
            assign(to, 2, r"@ = executor::ExecutionFeeInput::<'_> \{ transaction: copy @, bytes: move _2,"
                           r" global_fees: move _4 \}", "new")
        elif to == "transaction":
            assign(to, 0, field, "field")
        else:
            # Collapse the intermediate borrow only if as_ref uses that local.
            tmp, source, dest, borrow = match(to, 6, r"@ = &\(\(\(\*@\) as Instructions\)\.0:"
                                             r"[^;]+; @ = [^;]*::as_ref\(copy @\)")
            require(tmp == borrow, "unexpected as_ref argument")
            rows.append(f"original 6 pass original {source} original {dest}")
            assign(to, 7, r"@ = executable_source::Body::<'_>::Instructions\(copy @\)")
        rows.append(f"{fn} {bb} pass {to} 0 {fn} {result}")

    field = r"@ = copy \(\(\*@\)\.0: &iroha_data_model::transaction::SignedTransaction\)"
    first, dest = match("external", 23, r"_28 = &@; @ = [^;]*::entrypoint\(move _28\)")
    rows.append(f"external 23 pass external {first} external {dest}")
    assign("external", 26, r"@ = &\(\(\(\*@\) as External\)\.0:", "external")
    call("external", 26, r"::execute_signed_transaction_in_overlay\(copy @, copy @,", "signed", "1,2")
    accessor("signed", 45, "new", "fee_input")
    assign("signed", 46, r"@ = &@;")
    accessor("signed", 49, "transaction", "transaction")
    call("signed", 127, r"::validate_transaction_with_runtime_executor\(copy @, copy @,", "validate", "1,2")
    accessor("validate", 0, "transaction", "transaction")
    assign("validate", 1, r"@ = [^;]*::authority\(copy @\)", "authority")
    call("validate", 4, r"::execute_transaction_with_fee_input\(move _7, copy @, copy @, copy @,", "execute_fee", "2,3,4")
    call("execute_fee", 7, r"::execute_transaction_body\(copy _1, copy @, copy @, copy @,", "body", "2,3,4")
    assign("body", 0, field, "field")
    assign("body", 337, r"@ = [^;]*::instructions\(copy @\)", "instructions")
    accessor("body", 338, "original", "original")
    assign("body", 339, r"@ = \(copy _1, move @\)")
    assign("body", 349, r"@ = copy \(\(\(@\.1: [^;]* as Instructions\)\.0:")
    call("body", 352, r"::execute_metered_instructions\(copy _1, copy @, copy @, copy @, copy @,", "meter", "2,3,4,5")
    assign("meter", 0, field, "field")
    assign("meter", 39, r"@ = [^;]*::iter\(copy @\)", "iter")
    assign("meter", 40, r"@ = [^;]*::enumerate\(move @\)")
    assign("meter", 41, r"@ = [^;]*::into_iter\(move @\)")
    assign("meter", 42, r"@ = move @;")
    assign("meter", 43, r"@ = &mut @;")
    pair, ref = match("meter", 43, r"@ = [^;]*::next\(copy @\)")
    idx, item = match("meter", 45, rf"@ = copy \(\(\(_{pair} as Some\)[^;]+\.0: usize\); "
                      rf"@ = copy \(\(\(_{pair} as Some\)[^;]+\.1: &iroha_data_model::isi::InstructionBox\)")
    rows.append(f"meter 45 next meter {ref} meter {idx},{item}")
    assign("meter", 84, r"@ = &\(\*@\);")
    out, state, tx, isi, index = match("meter", 84,
        r"@ = [^;]*::direct_trigger_lifecycle_origin\(move @, copy @, copy @, copy @, const true\)")
    actor, captured = match("meter", 86, r"authority: copy @, isi: copy @, index: move _139")
    g["meter"].expect(86, f"_139 = &_{index};", f"(copy _2, copy _{out}, move _137)")
    require(captured == isi, "closure instruction differs from origin")
    rows.append(f"meter 84 originTrue meter {state},{tx},{isi},{index},{actor} meter {out}")
    return ("\n".join(rows) + "\n").encode()


def check(parts: dict[str, str]) -> bytes:
    require(parts.keys() == set(KEYS), "different set of compiler items")
    rows = project(parts)
    for key, body in parts.items():
        require(hashlib.sha256(body.encode()).hexdigest() == PINS[key][1], f"unreviewed MIR in {key}")
    return rows


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--mir", type=Path, required=True)
    ap.add_argument("--lean", type=Path, help="output of FastpqDispatchFeeMirReplay.lean")
    ap.add_argument("--extract", type=Path, help="write the checked selection")
    args = ap.parse_args()
    parts = read(args.mir)
    rows = check(parts)
    if args.lean:
        require(rows == args.lean.read_bytes(), "Lean fee projection differs from Core MIR")
    if args.extract:
        for path in (args.mir, args.lean):
            if path and args.extract.exists():
                require(not args.extract.samefile(path), "do not replace input")
        args.extract.write_bytes(selection(parts))
    print(f"Checked {len(parts)} fee-input items and {len(rows.splitlines())} projection rows.")
    if args.lean:
        print("Matched Lean fee projection to Core MIR.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        raise SystemExit(f"Fee projection failed: {error}") from error
