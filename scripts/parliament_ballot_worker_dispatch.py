#!/usr/bin/env python3
"""Check the ordinary caller-to-provider handoff on the four measured ARM64 workers.

Pass the same --root as parliament_ballot_worker_routing.py. This is a read-only
check of bound image bytes and direct control flow, including incoming edges
from conservatively seeded landing pads. It neither executes the workers nor
establishes general indirect call coverage.
"""

from __future__ import annotations

import argparse
from collections import defaultdict
import json
from pathlib import Path
import struct
import sys

import parliament_ballot_worker_expansion as expansion
import parliament_ballot_worker_provider as provider
import parliament_ballot_worker_routing as routing
from parliament_ballot_worker_routing import eh, paths, tls
from parliament_ballot_exception_coverage import digest, require


FOLDER = Path(__file__).resolve().parents[1] / "docs/validation/parliament_ballot_resource_bindings_20261222/recheck"
TIMING = "e544d0e6dceb5cd1ce986e45af5754d6c3cb8e57cffe75fd504a6ab2aad3d6fd"
TOOLS = (*routing.TOOLS, "parliament_ballot_worker_expansion.py", "parliament_ballot_worker_dispatch.py")
# All local branches and operands are fixed. Only the direct calls to the
# constructor and fill vary by placement. Check their targets before masking.
WINDOWS = {
    "fold": {
        "accel": "b9b06f7a089f18f5b3259a9aabd3d778d6f5b1f0ba8c3e6b217e9bbaac44db7c",
        "portable": "4dd18c6077ebeb624f1cd9fe94624d3ba9602571e5392bd8557a17d7554d383a",
    },
    "leaf": dict.fromkeys(tls.MODES, "316a717553f02126bdef6c49e63b4c764bfc39f56cdf8319aef2fcc208c6cb29"),
    "node": {
        "accel": "da189f79281116be1507298fc72a28fb0c12a833ff22b85b4eecf445fae5d2cd",
        "portable": "0b49c77a8fc4e3a8f12236c75955f2b45cfcd1cfc524d12cc45cb779cd760401",
    },
}


def handoffs(mode: str, kind: str) -> tuple[tuple[tuple[int, int], ...], ...]:
    """Inclusive byte spans relative to the constructor BL, through each fill BL."""
    require(mode in tls.MODES and kind in WINDOWS, "unknown provider path")
    if kind == "fold":
        # X8 = FP-120. Copy the pair from result+8 to FP-144, then pass
        # FP-144 in X0. A failed constructor or length check leaves the path.
        return (((-16, 0x54),),)
    if kind == "node":
        # X8 = SP+96 or SP+64. Move the pair via SP+64 or SP+32 to SP+32.
        # The 32-bit index and output slice checks must both succeed.
        if mode == "accel":
            return (((-12, 0x1c), (0x38, 0x4c), (0x68, 0x88)),)
        return (((-12, 0x1c), (0x38, 0x40), (0x58, 0x78)),)
    # X8 = SP+48. Copy the pair via FP-128 to SP+16 before the
    # mode split. No destination for zeroing starts below SP+48.
    return (
        ((-12, 0x1c), (0x94, 0xd0)),
        ((-12, 0x1c), (0x94, 0xa8), (0xec, 0x11c)),
        ((-12, 0x1c), (0x94, 0xb4), (0x138, 0x168)),
    )


def checked_caller(mode: str, kind: str, pc: int, words: dict, pred: dict, ctor: int, fill: int) -> dict:
    """Check the complete window, then require a single predecessor along each selected path."""
    paths_to_fill = handoffs(mode, kind)
    targets = {pc: ctor, **{pc + path[-1][1]: fill for path in paths_to_fill}}
    window = bytearray()
    for q in range(pc + paths_to_fill[0][0][0], max(targets) + 4, 4):
        word = words[q]
        if q in targets:
            displacement = (word & 0x1ffffff) - (word & 0x2000000)
            require(word >> 26 == 37 and q + displacement * 4 == targets[q], "caller target changed")
            word = 0x94000000
        window.extend(struct.pack("<I", word))
    require(digest(window) == WINDOWS[kind][mode], "caller instructions changed")
    visits = {}
    for path in paths_to_fill:
        steps = [pc + off for lo, hi in path for off in range(lo, hi + 1, 4)]
        require(all(pred.get(b) == {a} for a, b in zip(steps, steps[1:])), "alternate entry to handoff")
        visits[hex(steps[-1])] = len(steps)
    return {"constructor_call": hex(pc), "caller_instructions_through_fill_call": visits,
            "normalized_sha256": digest(window)}


def check_graph(mode: str, graph: dict, words: dict, ctor: int, fill: int) -> dict:
    """Require the same direct callers and the two reviewed, loop-aware indirect transfers."""
    pred = defaultdict(set)
    for source, target, _ in graph["edges"]:
        pred[target].add(source)
    # A seed is an independent entry even when its owner also supplies
    # an ordinary predecessor. Do not let set deduplication conceal it.
    for _, landing in graph["landing_pad_seeds"]:
        pred[landing].add(None)
    require(len(pred[ctor]) == 3 and len(pred[fill]) == 5 and None not in pred[ctor] | pred[fill],
            "provider caller count changed")
    callers = {name: checked_caller(mode, name, pc, words, pred, ctor, fill)
               for name, pc in zip(WINDOWS, sorted(pred[ctor]), strict=True)}
    calls = {int(address, 16) for result in callers.values()
             for address in result["caller_instructions_through_fill_call"]}
    require(calls == pred[fill], "fill caller set changed")
    # provider.checked_body verifies all 232 instructions. LDP X21,X9
    # reads the pair. X21 is callee-saved. Full blocks load slot 24 into
    # X26 before the loop. The tail reloads the saved table from [SP]
    # and reads the same slot into X8. Both pass X21 in X0. Check every
    # predecessor through the second BLR, including both loop back edges.
    joins = {26: {25, 59}, 60: {24, 59}, 74: {73, 80}, 81: {69, 80}}
    for i in range(1, 86):
        expected = {fill + 4 * j for j in joins.get(i, {i - 1})}
        require(pred.get(fill + 4 * i) == expected, "alternate entry to encryption")
    indirect = {s["address"]: s["detail"] for s in graph["frontiers"]
                if fill <= s["address"] <= fill + 4 * 85 and s["kind"] == "indirect_call"}
    require(indirect == {fill + 4 * 56: "x26", fill + 4 * 85: "x8"}, "encryption transfer changed")
    return callers


def inspect(root: Path, family: str, mode: str, records: dict, inputs: dict) -> dict:
    """Join the constructor, table and fill checks to both direct graphs of one worker."""
    key = family + "/" + mode
    bound, ctor, prior = (records[k]["workers"][key] for k in ("routing", "expansion", "provider"))
    identity = tls.inspect_worker(root, family, mode, inputs)
    binary = tls.read_bound(root / key / tls.WORKERS[family], inputs)
    image_hash = digest(binary)
    require(all(item["binary_sha256"] == image_hash for item in (identity, bound, ctor, prior)),
            "provider image mismatch")
    raw = {name: tls.read_bound(root / "stack" / key / "raw" / (name + ".txt"), inputs).decode()
           for name in ("disassembly", "starts", "stubs", "unwind")}
    checked, slices = provider.inspect_paths(binary, raw["disassembly"], raw["stubs"], mode)
    require(all(prior[k] == v for k, v in checked.items()) and slices == prior["slice_lengths_1_to_8"],
            "provider instruction path differs")
    require(expansion.inspect(binary, raw["disassembly"], raw["stubs"], prior, mode) == ctor["per_key"],
            "constructor path differs")
    image = eh.parse_macho(binary)
    code, functions, stubs = eh.parse_text(paths.ANNOTATION.sub(r"\1", raw["disassembly"]),
                                           raw["starts"], raw["stubs"], image)
    tables, _ = paths.checked_tables(binary, image, functions, raw["unwind"])
    text = eh.section_bytes(binary, image, "__text")
    base = image["sections"]["__TEXT", "__text"]["address"]
    words = {base + 4 * i: word for i, (word,) in enumerate(struct.iter_unpack("<I", text))}
    entries = checked["entries"]
    graphs, callers = {}, {}
    for scope, start in (("worker", identity["worker_address"]), ("verifier", bound["entries"][routing.VERIFIER[family]])):
        graph = eh.coverage_graph(code, functions, stubs, tables, [int(start, 16)], True)
        graphs[scope] = digest(json.dumps(graph, sort_keys=True, separators=(",", ":")).encode())
        require(graphs[scope] == bound[scope]["with_landing_pads"]["graph_sha256"], "graph identity differs")
        paths.check_branches(text, base, code, graph["reachable_instructions"])
        result = check_graph(mode, graph, words, int(entries["ctor"], 16), int(entries["fill"], 16))
        require(not callers or callers == result, "worker and verifier dispatch differ")
        callers = result
    return {"binary_sha256": image_hash, "graph_sha256": graphs, "callers": callers,
            "indirect_fill_sites": checked["indirect_fill_sites"], "encrypt_target": entries[mode],
            "provider_table": checked["provider_table"]}


def report(root: Path) -> dict:
    """Accept all four original images only with the reviewed captures and analyzer dependencies."""
    inputs = {}
    tools = {name: digest(tls.read_bound(Path(__file__).with_name(name), inputs)) for name in TOOLS}
    data = tls.read_bound(FOLDER / "timing.json", inputs)
    require(digest(data) == TIMING, "timing receipt changed")
    timing = tls.strict_json(data.decode())
    records = {}
    for component in ("routing", "provider", "expansion"):
        raw = tls.read_bound(FOLDER / ("worker-" + component + ".json"), inputs)
        require(digest(raw) == timing["workers_sha256"][component], "component receipt changed")
        records[component] = tls.strict_json(raw.decode())
    require(all(tools[name] == sha for name, sha in records["routing"]["tool_sha256"].items()),
            "routing tools changed")
    require(tools["parliament_ballot_worker_expansion.py"] ==
            records["expansion"]["tool_sha256"]["parliament_ballot_worker_expansion.py"], "expansion tool changed")
    workers = {family + "/" + mode: inspect(root, family, mode, records, inputs)
               for family in tls.WORKERS for mode in tls.MODES}
    require(len({w["binary_sha256"] for w in workers.values()}) == 4, "duplicate image")
    for path in inputs:
        tls.read_bound(path, inputs)
    return {
        "schema": "parliament-arm64-provider-handoff-v1", "workers": workers,
        "timing_sha256": TIMING, "tool_sha256": tools, "inputs_unchanged": True,
        "assumptions": [
            "Ordinary successful 32-byte construction and the specified provider path on the named images.",
            "ABI-conforming calls, disjoint stack locals and outputs, stable mapping and correct relocation.",
            "Execution follows the reviewed graph, without indirect or exceptional entry into a handoff.",
        ],
        "exclusions": [
            "Seed provenance, runtime branch selection, dynamic reachability, frequency and exceptional execution.",
            "Other indirect calls, native bodies, stack and wall-clock limits.",
        ],
        "worker_executed": False, "actual_dispatch_verified": False, "complete_native_cost_certificate": False,
        "complete_workspace_certificate": False, "independent_review": False, "production_qualified": False,
    }


def main(argv: list[str] | None = None) -> int:
    """Save a fresh report only on success."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        tls.save_json(args.output, report(args.root))
    except (KeyError, ValueError, OSError, TypeError, struct.error) as err:
        print(f"provider handoff unverified: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
