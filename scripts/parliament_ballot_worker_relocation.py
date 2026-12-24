#!/usr/bin/env python3
"""Compare canonical ARM64 TLS and thread windows against the retained 537c images.

Pass the original integrated capture as --reference, the new capture as
--root and a fresh --output path. Both captures include review/worker-routing.json.
This static check never patches the images, reruns workers or qualifies costs.
"""

from __future__ import annotations

import argparse
from collections import defaultdict
import json
from pathlib import Path
import struct
import sys

import parliament_ballot_worker_replay as replay
from parliament_ballot_exception_coverage import digest, require
from parliament_ballot_worker_replay import registration as reg, release, routing, thread
from parliament_ballot_worker_routing import eh, paths, tls


PRIOR = replay.FOLDER / "worker-replay.json"
PRIOR_SHA = "e1a3ecb5ee02c851744ed507f793e7e455e67e16236be836d571d627ed3b03bc"
VERIFIER = routing.VERIFIER["canonical"]
CALLBACK = (reg.REGISTER, 0x6c)
# Offsets are relative to the function entry, including the cleanup in
# Thread::new. Only these B/BL displacements and one ADD immediate moved.
MOVED = {
    (reg.ONCE, 0x48): reg.WAIT, (reg.ONCE, 0xc4): reg.WAIT,
    (reg.REGISTER, 0x74): "__tlv_atexit", (reg.REGISTER, 0xc4): reg.GROW,
    (reg.REGISTER, 0xe4): replay.GROW_ONE,
    (thread.NEW, 0x68): "_malloc", (thread.NEW, 0xa8): "_posix_memalign",
    (thread.NEW, 0xd4): "_dispatch_semaphore_create", (thread.NEW, 0x180): "__Unwind_Resume",
    (thread.UNINIT, 0x24): "_free", (thread.READY, 0x28): thread.DEALLOC,
    (thread.READY, 0x30): "_dispatch_release", (thread.READY, 0x60): "_free",
}
CALLS = {
    **MOVED, (thread.NEW, 0x48): thread.LAYOUT, (thread.NEW, 0x178): thread.UNINIT,
    (reg.GROW, 0x40): reg.FINISH, (reg.FINISH, 0x44): "_realloc", (reg.FINISH, 0x58): "_malloc",
}
WINDOWS = ([(name, 0, size) for name, (size, _) in reg.WINDOWS.items()]
           + [(reg.REGISTER, 0, 0xec)] + [w[:3] for w in thread.WINDOWS])


def destinations(labels: dict, code: dict, words: dict, stubs: dict, graph: dict) -> dict:
    """Decode every reviewed transfer from its actual word in each image."""
    native = {f["address"]: f["detail"] for f in graph["frontiers"] if f["kind"] == "native_edge"}
    register = labels[reg.REGISTER]
    routing.check_address(words, register + 0x68, 0, labels[replay.RUN_DTORS])
    resolved = {hex(register + 0x6c): {"kind": "adrp/add", "target": hex(labels[replay.RUN_DTORS]),
                                      "name": replay.RUN_DTORS}}
    for (owner, offset), name in CALLS.items():
        pc = labels[owner] + offset
        op, args = code[pc]
        word = words[pc]
        dest = pc + 4 * ((word & 0x1ffffff) - (word & 0x2000000))
        tail = name == "_free"
        require(word >> 26 == (5 if tail else 37) and op == ("b" if tail else "bl")
                and eh.direct_target(args) == dest, "wrong branch kind or destination")
        if name in labels:
            require(dest == labels[name] and [pc, dest] in graph["direct_calls"], "wrong runtime callee")
        else:
            require(stubs.get(dest) == native.get(pc) == name, "wrong native callee")
        if (owner, offset) in MOVED:
            resolved[hex(pc)] = {"kind": op, "target": hex(dest), "name": name}
    return resolved


def checked_windows(labels: dict, functions: dict, words: dict, graph: dict) -> tuple[dict, dict]:
    """Require full coverage and reject alternate entries on the unprojected graph."""
    reached = set(graph["reachable_instructions"])
    pads = {p for _, p in graph["landing_pad_seeds"]}
    pred = defaultdict(set)
    for src, dst, _ in graph["edges"]:
        pred[dst].add(src)
    new = labels[thread.NEW]
    require(pred[labels[thread.UNINIT]] == {new + 0x178}
            and [new, new + 0x15c] in graph["landing_pad_seeds"]
            and pred[new + 0x15c] == {new, new + 0x158}, "thread cleanup entries changed")
    flat, hashes = {}, {}
    for name, offset, size in WINDOWS:
        start = labels[name] + offset
        span = range(start, start + size, 4)
        require(span.stop <= functions[labels[name]]["end"] and reached.issuperset(span),
                "incomplete runtime window")
        require((offset != 0 or start not in pads)
                and all(p not in pads and pred[p] and all(src in span for src in pred[p])
                        for p in span[1:]), "alternate runtime entry")
        hashes[hex(start)] = digest(b"".join(struct.pack("<I", words[p]) for p in span))
        flat.update({(name, p - labels[name]): words[p] for p in span})
    return flat, hashes


def compare(reference: dict, current: dict) -> None:
    """Reject any extra or missing move. Never normalize or overwrite words."""
    expected = {(name, pc) for name, offset, size in WINDOWS for pc in range(offset, offset + size, 4)}
    require(reference.keys() == current.keys() == expected and
            {k for k, word in reference.items() if word != current[k]} == MOVED.keys() | {CALLBACK},
            "window differences do not match the reviewed relocation sites")


def inspect(root: Path, mode: str, binding: dict, inputs: dict, reference: dict | None) -> tuple[dict, dict]:
    """Bind the release graph, registration guards and thread accounting to one executable."""
    identity = tls.inspect_worker(root, "canonical", mode, inputs)
    require(all(identity[k] == binding[k] for k in release.IDENTITY), "canonical identity changed")
    routing.match_source(root, "canonical", mode, reg.SOURCES, inputs)
    freed = release.inspect_worker(root, mode, binding, inputs)
    if reference is not None:
        require(freed == reference["release"] and replay.runtime(root, mode, binding, inputs) == reference["runtime"],
                "original release or runtime replay changed")
    binary = tls.read_bound(root / "canonical" / mode / tls.WORKERS["canonical"], inputs)
    folder = root / "stack" / "canonical" / mode / "raw"
    raw = {k: tls.read_bound(folder / (k + ".txt"), inputs).decode()
           for k in ("disassembly", "starts", "stubs", "unwind")}
    image = eh.parse_macho(binary)
    code, functions, stubs = eh.parse_text(paths.ANNOTATION.sub(r"\1", raw["disassembly"]),
                                           raw["starts"], raw["stubs"], image)
    tables, _ = paths.checked_tables(binary, image, functions, raw["unwind"])
    labels = {}
    for name in (VERIFIER, reg.WAIT, reg.DESTROY, replay.RUN_DTORS, replay.GROW_ONE,
                 thread.DEALLOC, *dict.fromkeys(w[0] for w in WINDOWS)):
        entries = [pc for pc, fn in functions.items() if fn["name"] == name]
        require(len(entries) == 1, "missing or ambiguous runtime label")
        labels[name] = entries[0]
    graph = eh.coverage_graph(code, functions, stubs, tables, [labels[VERIFIER]], True)
    text = eh.section_bytes(binary, image, "__text")
    base = image["sections"]["__TEXT", "__text"]["address"]
    paths.check_branches(text, base, code, graph["reachable_instructions"])
    words = {base + 4 * i: w for i, (w,) in enumerate(struct.iter_unpack("<I", text))}
    flat, hashes = checked_windows(labels, functions, words, graph)
    resolved = destinations(labels, code, words, stubs, graph)
    pred, scope = reg.projected_graph(graph, binding)
    require(labels[reg.REGISTER] + 0xe4 in pred[labels[replay.GROW_ONE]], "missing growth call")
    native = {s["address"]: s["detail"] for s in graph["frontiers"]
              if s["kind"] == "native_edge" and s["address"] in scope}
    landing = {q for _, q in graph["landing_pad_seeds"]}
    desc = replay.descriptors(binary, image)
    bound = reg.runtime_bound(words, labels, desc, pred, native, landing)
    frees = {hex(labels[thread.UNINIT] + 0x24): thread.UNINIT, hex(labels[thread.READY] + 0x60): thread.READY}
    observed = {hex(s["address"]): s["owner_name"] for s in graph["frontiers"] if s["kind"] == "native_edge"
                and s["detail"] == "_free" and s["owner_name"] in {thread.UNINIT, thread.READY}}
    require(freed["system_drops_outside_guard"] == observed == frees, "System thread frees differ")
    return flat, {
        "release": freed, "template_bytes": identity["template_bytes"],
        "descriptor_addresses": {k: hex(v) for k, v in desc.items()}, "windows_sha256": hashes,
        "relocation_targets": resolved, **bound,
        "per_constructor_reaching_arc_allocation": thread.arc_layout(words, labels[thread.NEW]),
    }


def report(reference: Path, root: Path) -> dict:
    """Require the original pins and freshly recompute the candidate routing receipt."""
    inputs = {}
    pinned = tls.read_bound(PRIOR, inputs)
    require(digest(pinned) == PRIOR_SHA, "reference receipt changed")
    prior = tls.strict_json(pinned.decode())
    for name, sha in prior["tool_sha256"].items():
        require(digest(tls.read_bound(Path(__file__).with_name(name), inputs)) == sha,
                "reference tool changed")
    for relative, sha in reg.SOURCES.items():
        require(digest(tls.read_bound(reg.ROOT / relative, inputs)) == sha, "runtime source changed")
    tool = digest(tls.read_bound(Path(__file__), inputs))
    old = tls.read_bound(reference / "review/worker-routing.json", inputs)
    require(digest(old) == prior["component_sha256"]["routing"], "reference routing changed")
    original = tls.strict_json(old.decode())
    current = tls.read_bound(root / "review/worker-routing.json", inputs)
    fresh = routing.report(root)
    require(current == (json.dumps(fresh, sort_keys=True, indent=2, allow_nan=False) + "\n").encode(),
            "fresh routing differs from capture")
    modes = {}
    for mode in tls.MODES:
        key = "canonical/" + mode
        first, before = inspect(reference, mode, original["workers"][key], inputs, prior["workers"][key])
        second, after = inspect(root, mode, fresh["workers"][key], inputs, None)
        compare(first, second)
        for term in ("template_bytes", "ordinary_conditional_max", "per_constructor_reaching_arc_allocation"):
            require(before[term] == after[term], "conditional runtime accounting changed")
        modes[mode] = {"reference_binary_sha256": before["release"]["binary_sha256"],
                       "reference_windows_sha256": before["windows_sha256"],
                       "reference_targets": before["relocation_targets"], "checked_words": len(first),
                       "changed_instructions": len(MOVED) + 1, **after}
    for path in inputs:
        tls.read_bound(path, inputs)
    return {
        "schema": "parliament-arm64-canonical-relocation-v1", "tool_sha256": tool,
        "reference_receipt_sha256": PRIOR_SHA, "reference_routing_sha256": digest(old),
        "routing_sha256": digest(current), "modes": modes, "inputs_unchanged": True,
        "assumptions": [
            "Trusted compilation, ABI, relocation, disassembly, descriptor resolution and valid Arc state.",
            "Fresh thread, empty destructor list, no competing initialization, reentry or exceptional transfer.",
        ],
        "excluded": [
            "Loader, native and allocator overhead, actual unwind and pointer provenance.",
            "Invocation counts, complete stack and memory bounds, physical latency and qualification.",
        ],
        "worker_executed": False, "complete_workspace_certificate": False, "complete_native_cost_certificate": False,
        "profile_qualified": False, "production_qualified": False, "independent_review": False,
    }


def main(argv: list[str] | None = None) -> int:
    """Write a fresh comparison only after all source and image checks pass."""
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("--reference", "--root", "--output"):
        parser.add_argument(flag, type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        tls.save_json(args.output, report(args.reference, args.root))
    except (OSError, ValueError, TypeError, KeyError, IndexError, struct.error) as error:
        print(f"canonical relocation comparison unavailable: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
