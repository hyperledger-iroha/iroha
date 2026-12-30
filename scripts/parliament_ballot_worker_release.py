#!/usr/bin/env python3
"""Check native free arguments in the two retained canonical ARM64 worker images.

Use the same --root as parliament_ballot_worker_routing.py. Retain the full
direct graph including landing pads. No worker is run. The local exclusion
of heap addresses is conditional on the live mapping and stable bounds.
"""

from __future__ import annotations

import argparse
from collections import defaultdict
import json
from pathlib import Path
import re
import struct
import sys

import parliament_ballot_worker_routing as routing
from parliament_ballot_worker_routing import eh, paths, tls
from parliament_ballot_exception_coverage import digest, require


TOOLS = (*routing.TOOLS, "parliament_ballot_worker_release.py")
ROOT = Path(__file__).resolve().parents[1]
PRIOR = ROOT / "docs/validation/parliament_ballot_resource_bindings_20261222/recheck/worker-routing.json"
PRIOR_SHA256 = "6701e5f3c902c97888546325fbcc652fdcaf030ca81924abfe0402820a12ad62"
SOURCES = {routing.SOURCES["canonical"][0]: routing.SOURCES["canonical"][1]}
IDENTITY = ("binary_sha256", "build_record_sha256", "image_binding_sha256",
            "stack_audit_sha256", "worker_address", "worker_root")
THREAD = "std::thread::thread::Inner"
SYSTEM_DROPS = {f"<alloc::sync::Arc<{item}, std::alloc::System>>::drop_slow"
                for item in (THREAD, f"core::mem::maybe_uninit::MaybeUninit<{THREAD}>")}


def arena_location(binary: bytes) -> int:
    """Resolve the distinct published pointer, independent of the ACTIVE byte."""
    metadata = tls.macho(binary)
    rows = [s for s in metadata["symbols"] if re.fullmatch(
        r"__RNvNtCs[0-9A-Za-z]+_24canonical_resource_probe9workspace5ARENA", s[0])]
    require(len(rows) == 1, "missing or ambiguous ARENA")
    _, kind, index, _, address, _, _ = rows[0]
    require(kind in (14, 30) and 1 <= index <= len(metadata["sections"]), "nonlocal ARENA")
    segment, section, start, size, _, zero = metadata["sections"][index - 1]
    require((segment, section) == ("__DATA", "__common") and zero and address % 8 == 0
            and start <= address and address + 8 <= start + size, "unexpected ARENA storage")
    return address


def range_guard(words: dict, pc: int, arena: int) -> tuple[int, int, bool]:
    """Match the acquire, null check, lock, two field loads and unsigned range predicate."""
    # pc is the LDAPR. The three temporaries for the CAS loop become heap
    # base, length and dead scratch respectively on successful acquisition.
    address, obj, heap = (words[pc] >> 5) & 31, words[pc] & 31, words[pc + 0x34] & 31
    require((address, obj, heap) in {(9, 9, 11), (9, 9, 10), (8, 8, 9), (8, 8, 10), (8, 0, 8)},
            "unreviewed arena registers")
    routing.check_address(words, pc - 8, address, arena)
    size, lock = heap + 1, heap + 2
    stacked = words[pc + 0x40] == 0xf94007ea  # LDR X10,[SP,#8]
    compare = pc + (0x44 if stacked else 0x40)
    pointer = (words[compare] >> 5) & 31
    if stacked:
        require(pointer == 10 and heap == 8, "stack load aliases range or changes argument")
    else:
        require(pointer not in {address, obj, heap, size, lock, 31}, "compared pointer clobbered")
    zero, offset = 0x52800000 | size, 0x91014000 | (obj << 5) | lock
    cas = 0x08e07c00 | (size << 16) | (lock << 5) | heap
    # The only loop writes the lock byte at offset 80. The two LDRs
    # read [arena] and [arena+16], then STLURB releases the lock.
    expected = (
        0xf8bfc000 | (address << 5) | obj, 0xb4000240 | (int(stacked) << 5) | obj,
        zero, offset, 0x52800020 | heap, cas, 0x7100001f | (size << 5), 0x540000c0,
        0xd5033fdf, zero, offset, cas, 0x35ffff80 | size,
        0xf9400000 | (obj << 5) | heap, 0xf9400800 | (obj << 5) | size, 0x1905001f | (obj << 5),
    )
    require(all(words[pc + i * 4] == word for i, word in enumerate(expected)), "arena load or lock changed")
    # SUBS D,P,H sets carry iff P >= H. CCMP D,N,#2,HS sets carry iff
    # D >= N on that arm, or forces C=1 on underflow. B.LO skips _free
    # exactly when P >= H and P-H < N. No potentially wrapping H+N is used.
    require(words[compare] == 0xeb000000 | (heap << 16) | (pointer << 5) | heap
            and words[compare + 4] == 0xfa402002 | (size << 16) | (heap << 5)
            and words[compare + 8] & 0xff00001f == 0x54000003, "unsigned range comparison changed")
    return compare + 8, pointer, stacked


def checked_site(site: int, words: dict, pred: dict, landing: set, arena: int, stub: int) -> dict:
    """Require the guarded argument at the native edge and exclude alternate direct entries."""
    loads = [q for q in range(site - 0x5c, site - 0x48, 4)
             if words.get(q, 0) & 0xfffffc00 == 0xf8bfc000]
    require(len(loads) == 1, "missing or ambiguous acquire")
    pc = loads[0]
    skip, pointer, stacked = range_guard(words, pc, arena)
    displacement = (words[skip] >> 5) & 0x7ffff
    require(0 < displacement < 0x40000 and skip + 4 * displacement > site, "range branch misses bypass")
    # CBZ and B.LO's fallthrough meet at the argument preparation.
    # The only other joins are the CAS retry and successful acquisition.
    joins = {pc + 0x20: {pc + 0x1c, pc + 0x30}, pc + 0x34: {pc + 0x1c, pc + 0x30},
             skip + 4: {pc + 4, skip}}
    for q in range(pc - 4, site + 4, 4):
        require(q not in landing and pred.get(q) == joins.get(q, {q - 4}), "alternate entry to range guard")
    suffix = tuple(words[q] for q in range(skip + 4, site, 4))
    # Restore saved registers only after preserving the compared pointer in X0.
    argument = (0xf94007e0,) if stacked else ((0xaa0003e0 | (pointer << 16),) if pointer else ())
    restores = ((), (0xa8c17bfd,), (0xa9427bfd, 0xa9414ff4, 0xa8c357f6))
    require(any(suffix == argument + tail for tail in restores), "native free argument changed")
    branch = words[site]
    delta = (branch & 0x1ffffff) - (branch & 0x2000000)
    require(branch & 0x7c000000 == 0x14000000 and site + 4 * delta == stub, "wrong native free target")
    return {"acquire": hex(pc), "argument": "[sp+8]" if stacked else f"x{pointer}",
            "range_branch": hex(skip), "bypass": hex(skip + 4 * displacement),
            "native_transfer": "bl" if branch >> 31 else "b"}


def free_inventory(graph: dict, ordinary: set, verifier: set, words: dict, arena: int, stub: int) -> dict:
    """Partition the worker sites without assigning a value to any landing-pad register."""
    pred = defaultdict(set)
    for source, target, _ in graph["edges"]:
        pred[target].add(source)
    landing = {target for _, target in graph["landing_pad_seeds"]}
    sites = {s["address"]: s["owner_name"] for s in graph["frontiers"]
             if s["kind"] == "native_edge" and s["detail"] == "_free"}
    require(len(sites) == 16 and len(ordinary) == 14 and len(verifier) == 8
            and verifier <= ordinary <= sites.keys(), "unexpected free partition")
    system = {pc: name for pc, name in sites.items() if name in SYSTEM_DROPS}
    require(len(system) == 2 and set(system.values()) == SYSTEM_DROPS
            and system.keys() <= verifier, "System drop sites changed")
    guarded = {hex(pc): {"owner": sites[pc], **checked_site(pc, words, pred, landing, arena, stub)}
               for pc in sorted(sites.keys() - system.keys())}
    return {"guarded_sites": guarded, "system_drops_outside_guard": {hex(k): v for k, v in system.items()},
            "additional_worker_sites": sorted(map(hex, sites.keys() - ordinary)),
            "verifier_sites": sorted(map(hex, verifier))}


def inspect_worker(root: Path, mode: str, binding: dict, inputs: dict) -> dict:
    """Reconstruct both worker traversals and the verifier subset from bound captures."""
    identity = tls.inspect_worker(root, "canonical", mode, inputs)
    require(all(identity[k] == binding[k] for k in IDENTITY), "wrong canonical worker")
    routing.match_source(root, "canonical", mode, SOURCES, inputs)
    binary = tls.read_bound(root / "canonical" / mode / tls.WORKERS["canonical"], inputs)
    folder = root / "stack" / "canonical" / mode / "raw"
    raw = {f: tls.read_bound(folder / (f + ".txt"), inputs).decode()
           for f in ("disassembly", "starts", "stubs", "unwind")}
    image = eh.parse_macho(binary)
    code, functions, stubs = eh.parse_text(paths.ANNOTATION.sub(r"\1", raw["disassembly"]),
                                           raw["starts"], raw["stubs"], image)
    tables, _ = paths.checked_tables(binary, image, functions, raw["unwind"])
    targets = [q for q, name in stubs.items() if name == "_free"]
    require(len(targets) == 1, "missing or ambiguous free stub")
    text = eh.section_bytes(binary, image, "__text")
    base = image["sections"]["__TEXT", "__text"]["address"]
    words = {base + 4 * i: w for i, (w,) in enumerate(struct.iter_unpack("<I", text))}
    arena = arena_location(binary)
    free, hashes = {}, {}
    for kind, name, seed in (("verifier", routing.VERIFIER["canonical"], True),
                             ("worker", identity["worker_root"], False),
                             ("worker", identity["worker_root"], True)):
        start = int(binding["entries"][name], 16)
        require(functions[start]["name"] == name, "wrong traversal root")
        graph = eh.coverage_graph(code, functions, stubs, tables, [start], seed)
        traversal = "with_landing_pads" if seed else "ordinary"
        sha = digest(json.dumps(graph, sort_keys=True, separators=(",", ":")).encode())
        require(sha == binding[kind][traversal]["graph_sha256"], "routing graph changed")
        hashes[kind + "/" + traversal] = sha
        free[kind, seed] = {s["address"] for s in graph["frontiers"]
                            if s["kind"] == "native_edge" and s["detail"] == "_free"}
    # The last graph is the full worker graph with all landing-pad seeds.
    paths.check_branches(text, base, code, graph["reachable_instructions"])
    result = free_inventory(graph, free["worker", False], free["verifier", True], words, arena, targets[0])
    require([[pc, "_free"] for pc in result["additional_worker_sites"]]
            == binding["worker"]["with_landing_pads"]["additional_sites"], "new cleanup sites differ")
    return {**{k: identity[k] for k in IDENTITY}, "arena_address": hex(arena), "free_stub": hex(targets[0]),
            "graph_sha256": hashes, **result}


def report(root: Path) -> dict:
    """Require the reviewed workspace, routing analysis and both distinct timed images."""
    inputs = {}
    for name in TOOLS:
        tls.read_bound(Path(__file__).with_name(name), inputs)
    for relative, sha in SOURCES.items():
        require(digest(tls.read_bound(ROOT / relative, inputs)) == sha, "canonical workspace source changed")
    prior = tls.read_bound(PRIOR, inputs)
    require(digest(prior) == PRIOR_SHA256, "reviewed routing receipt changed")
    routing_record = tls.strict_json(prior.decode())
    require(all(inputs[Path(__file__).with_name(name)] == sha
                for name, sha in routing_record["tool_sha256"].items()), "routing analyzer changed")
    workers = {mode: inspect_worker(root, mode, routing_record["workers"]["canonical/" + mode], inputs)
               for mode in tls.MODES}
    require(len({w["binary_sha256"] for w in workers.values()}) == 2, "duplicate worker image")
    for path in inputs:
        tls.read_bound(path, inputs)
    return {
        "schema": "parliament-arm64-worker-release-v1", "workers": workers, "routing_sha256": PRIOR_SHA256,
        "source_sha256": SOURCES, "tool_sha256": {name: inputs[Path(__file__).with_name(name)] for name in TOOLS},
        "scope": "Conditional exclusion of heap addresses at the guarded _free sites in each canonical "
                 "worker graph, including both sites added by conservatively seeding landing pads.",
        "assumptions": [
            "ARM64 execution of the named images with trusted ABI, symbols, stubs and captured control flow.",
            "ARENA is published, non-null and live. Its fields at offsets 0 and 16 hold stable heap base "
            "and byte length. Its lock at offset 80 and the stack slot at SP+8 do not alias.",
            "No interference with the published pointer, bounds, lock, argument, stack slot or instructions. "
            "Direct entries follow the checked graph without unmodeled transfers into a guard.",
        ],
        "excluded": ["Ownership or validity of pointers outside the heap, and both separate System thread drops",
                     "Indirect entries, actual unwinds, reachability, invocation counts, native costs and stack depth"],
        "inputs_unchanged": True, "worker_executed": False, "complete_allocation_coverage": False,
        "complete_workspace_certificate": False, "complete_native_cost_certificate": False,
        "independent_review": False, "profile_qualified": False, "production_qualified": False,
    }


def main(argv: list[str] | None = None) -> int:
    """Publish a new receipt only after the entire audit succeeds."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        tls.save_json(args.output, report(args.root))
    except (OSError, KeyError, ValueError, TypeError, struct.error) as error:
        print(f"worker release audit unavailable: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
