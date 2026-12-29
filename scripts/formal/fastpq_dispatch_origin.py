#!/usr/bin/env python3
"""Replay the two trigger lifecycle origin selectors and three closures.

Pass --mir FILE for a Core dump or the five-item --extract selection.
--lean FILE checks ordered function labels, block numbers, successors
and unwind targets from Lean. This pins the MIR of one build. State
storage, hash computations and the validity of references are external.
"""
from __future__ import annotations

import argparse
import hashlib
import mmap
from pathlib import Path

from fastpq_transfer_dispatch_mir import Function, PREFIX, require

BASE = "trigger_lifecycle::<impl at crates/iroha_core/src/state/trigger_lifecycle.rs:8:1: 8:30>::"
DIRECT = BASE + "direct_trigger_lifecycle_origin"
PINS = {
    "derived": (BASE + "derived_trigger_lifecycle_origin",
                "ccd4bced42ca648d5b08118c537b97b245a42abba414d75c9b56144d6ff7db70"),
    "direct": (DIRECT, "2904bc528ce7ada4133c26cb10b1ece841f8e7464df0d66b1c168fcf6e45c8ef"),
    "batch": (DIRECT + "::{closure#0}", "12b92ffd0090fafc7846603ec64561b2589fcaf3bc351db11c2a96b2ac1a0845"),
    "ptr": (DIRECT + "::{closure#1}", "fc6b5a83d7fcea15d452921c1b84d12908474f7e5f14c565247800ec335acd8f"),
    "item": (DIRECT + "::{closure#2}", "4a8cb6fb870e0f0902bc1b42d93259511f9e73d548a8ee433b81ee35041b8185"),
}
OWNERS = {name: key for key, (name, _) in PINS.items()}


def items(data: bytes | mmap.mmap) -> dict[str, str]:
    """Read exact compiler owners without copying unrelated parts of the dump."""
    seen = {}
    start = 0
    while (start := data.find(b"fn trigger_lifecycle::<impl at ", start)) >= 0:
        end = data.find(b"\n", start)
        require(end >= 0, "truncated function header")
        if start == 0 or data[start-1:start] == b"\n":
            owner = PREFIX.sub("", data[start+3:end].split(b"(", 1)[0].decode())
            if owner in OWNERS:
                key = OWNERS[owner]
                require(key not in seen, f"duplicate compiler item {key}")
                stop = data.find(b"\n}", end)
                require(stop >= 0 and data[stop+2:stop+3] in (b"", b"\n"), f"truncated item {key}")
                body = data[start:stop+2].decode()
                require("\nfn " not in body, f"nested function in {key}")
                seen[key] = PREFIX.sub("", body)
        start = end
    require(seen.keys() == PINS.keys(), f"missing compiler items {sorted(PINS.keys() - seen.keys())}")
    return seen


def read(path: Path) -> dict[str, str]:
    with path.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
        return items(data)


def selection(parts: dict[str, str]) -> bytes:
    return ("\n\n".join(parts[key] for key in PINS) + "\n").encode()


def operands(g: dict[str, Function]) -> None:
    """Follow the original index through both slices and the captured reference."""
    d = g["derived"]
    d.expect(0, "_10 = no_retag copy ((*_1).18:", "_11 = copy (_10.0:", "BoxDerefTransmute")
    d.expect(8, "_4 = &((*_11).166:", "_3 =", "::lifecycle_origin(move _4)")
    d.expect(1, "_6 = discriminant(_3)", "switchInt(move _6) -> [1: bb3, 0: bb2, otherwise: bb9]")
    d.expect(3, "_5 = discriminant(((_3 as Some).0:", "switchInt(move _5) -> [1: bb5, 2: bb4, 0: bb2, otherwise: bb9]")
    d.expect(2, "_2 = std::option::Option::<u32>::None")
    d.expect(4, "_8 = copy ((((_3 as Some).0:", "as InvocationPolicy).0: u32)", "_2 =", "::Some(copy _8)")
    d.expect(5, "_7 = copy ((((_3 as Some).0:", "as Derived).0:", "_2 = copy _7")
    d.expect(6, "_9 = copy _2;", "::Derived { callback_index: move _9 }")

    f = g["direct"]
    f.order(0, 1, 32, 33, 2, 3, 4, 5, 7, 8, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 29, 30)
    f.expect(0, "_6 =", "::derived_trigger_lifecycle_origin(copy _1)")
    f.expect(1, "_39 = no_retag copy ((*_1).18:", "_40 = copy (_39.0:", "BoxDerefTransmute")
    f.expect(33, "_8 = &((*_40).166:", "_7 =", "::lifecycle_enabled(move _8)")
    f.expect(2, "switchInt(move _7) -> [0: bb6, otherwise: bb3]")
    f.expect(3, "switchInt(copy _5) -> [0: bb6, otherwise: bb4]")
    f.expect(4, "_9 =", "::execution_callback_active(copy _1)")
    f.expect(5, "switchInt(move _9) -> [0: bb7, otherwise: bb6]")
    for i in (6, 28):
        f.expect(i, "_0 = copy _6; goto -> bb31;")
    f.expect(7, "_11 =", "::instructions(copy _2)")
    f.expect(8, "_12 = discriminant((*_11)); switchInt(move _12) -> [0: bb11, 4: bb10, otherwise: bb9]")
    f.expect(9, "_10 =", "::None;")
    f.expect(11, "_13 = &(((*_11) as Instructions).0:", "_14 =", "::deref(copy _13)")
    f.expect(12, "_10 =", "InstructionBox]>::get::<usize>(copy _14, copy _4)")
    f.expect(10, "_15 = &(((*_11) as Batch).0:", "_17 =", "::deref(copy _15)")
    f.expect(13, "_16 =", "ExecutableBatchItem]>::get::<usize>(copy _17, copy _4)")
    f.expect(14, "_10 =", "::and_then::<", "trigger_lifecycle.rs:59:67:", ">(move _16, const ZeroSized:")
    g["batch"].expect(0, "_3 = discriminant((*_2)); switchInt(move _3) -> [0: bb2, 1: bb1, otherwise: bb4]")
    g["batch"].expect(1, "_0 =", "::None;")
    g["batch"].expect(2, "_4 = &(((*_2) as Instruction).0:", "_0 =", "::Some(copy _4)")
    f.expect(15, "_18 =", "::hash_as_entrypoint(copy _2)")
    f.expect(16, "_20 = copy _10; _21 =", "trigger_lifecycle.rs:68:35:", "instruction: copy _3",
             "_19 =", "::is_some_and::<", ">(move _20, move _21)")
    g["ptr"].expect(0, "_3 = &raw const (*_2); _5 = no_retag copy (_1.0:", "_4 = &raw const (*_5);",
                    "_0 = std::ptr::eq::<iroha_data_model::isi::InstructionBox>(move _3, move _4)")
    f.expect(17, "switchInt(move _19) -> [0: bb28, otherwise: bb18]")
    f.expect(18, "_23 = &((*_1).97:", "_25 =", "::Some(copy _18); _24 = &_25; _22 =", "::ne(move _23, move _24)")
    f.expect(20, "_27 = &((*_1).96:", "_30 =", "::from(copy _18)")
    f.expect(21, "_29 =", "::Some(move _30); _28 = &_29; _26 =", "::ne(move _27, move _28)")
    f.expect(23, "_32 = &((*_1).102:", "_35 =", "::hash(copy _2)")
    f.expect(24, "_34 =", "::Some(move _35); _33 = &_34; _31 =", "::ne(move _32, move _33)")
    f.expect(26, "_37 = &((*_1).119:", "_36 =", "::is_none(move _37)")
    for bb, flag, yes in ((19, 22, 20), (22, 26, 23), (25, 31, 26), (27, 36, 29)):
        f.expect(bb, f"switchInt(move _{flag}) -> [0: bb{yes}, otherwise: bb28]")
    f.expect(29, "_38 = <u32 as std::convert::TryFrom<usize>>::try_from(copy _4)")
    f.expect(30, "_0 =", "::map_or::<", "trigger_lifecycle.rs:76:46:", ">(move _38, copy _6, const ZeroSized:")
    g["item"].expect(0, "_0 = DirectNetworkInstruction { item_index: copy _2 };")


def check(parts: dict[str, str]) -> bytes:
    """All five items use only unwind continue or unwind unreachable."""
    require(parts.keys() == PINS.keys(), "different set of compiler items")
    graphs = {k: Function(k, parts[k]) for k in PINS}
    operands(graphs)
    rows = []
    for key, graph in graphs.items():
        require(hashlib.sha256(parts[key].encode()).hexdigest() == PINS[key][1], f"unreviewed MIR in {key}")
        require("(cleanup):" not in parts[key] and "unwind: bb" not in parts[key], f"unexpected cleanup in {key}")
        for bb, edges in graph.edges.items():
            targets = ",".join(map(str, edges)) or "-"
            rows.append(f"{key} {bb} {targets} -\n")
    return "".join(rows).encode("ascii")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--mir", required=True, type=Path)
    ap.add_argument("--lean", type=Path, help="output of FastpqDispatchOriginReplay.lean")
    ap.add_argument("--extract", type=Path, help="write the checked selection")
    args = ap.parse_args()
    parts = read(args.mir)
    rows = check(parts)
    if args.lean:
        require(args.lean.read_bytes() == rows, "Lean lifecycle origin edges differ from Core MIR")
    if args.extract:
        for source in (args.mir, args.lean):
            if source and args.extract.exists():
                require(not args.extract.samefile(source), "do not replace input")
        args.extract.write_bytes(selection(parts))
    print(f"Checked {len(parts)} lifecycle origin items and {len(rows.splitlines())} MIR blocks.")
    if args.lean:
        print("Matched Lean lifecycle origin edges to Core MIR.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        raise SystemExit(f"Lifecycle origin replay failed: {error}") from error
