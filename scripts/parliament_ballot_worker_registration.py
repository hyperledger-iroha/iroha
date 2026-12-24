#!/usr/bin/env python3
"""Bound two ordinary runtime paths of the retained ARM64 canonical ballot verifiers.

Use the same --root as parliament_ballot_worker_routing.py. Check both
canonical worker images without running them. Count System requests to grow
the destructor list separately from TLS, allocator and loader overhead.
"""

from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import re
import struct
import sys

import parliament_ballot_worker_routing as routing
from parliament_ballot_worker_routing import eh, paths, tls
from parliament_ballot_exception_coverage import digest, require


TOOLS = (*routing.TOOLS, "parliament_ballot_worker_registration.py")
ROOT = Path(__file__).resolve().parents[1]
PRIOR = ROOT / "docs/validation/parliament_ballot_resource_bindings_20261222/recheck/worker-routing.json"
PRIOR_SHA256 = "6701e5f3c902c97888546325fbcc652fdcaf030ca81924abfe0402820a12ad62"
SOURCES = {
    routing.SOURCES["canonical"][0]: routing.SOURCES["canonical"][1],
    "crates/norito/src/core/decode_attempt.rs": "f2361e8ffec9f0b62c705e24ec90608d9d71e408adc7d50be10b67ff37f5709d",
}
WAIT, REGISTER = routing.RUNTIME
ONCE = "<std::sys::sync::once::queue::Once>::call"
DESTROY = ("std::sys::thread_local::native::eager::destroy::<core::cell::RefCell<"
           "core::option::Option<norito::core::decode_attempt::Observer>>>")
GROW = "<alloc::raw_vec::RawVecInner<std::alloc::System>>::grow_amortized"
FINISH = "<alloc::raw_vec::RawVecInner<std::alloc::System>>::finish_grow"
# Exact ordinary instruction windows reviewed for rustc 1.99.1. The register
# code's ADRPs vary with mode. Retain all encodings including local branches,
# bypasses, lengths, allocation sizes and direct calls. Check destinations too.
WINDOWS = {
    ONCE: (0xe0, "1941d98298f528787e733b3c55c72d28ef7648ccec279b7482fe8826bd69b764"),
    GROW: (0x70, "1767d4aa4a91501708c8a237c6766f6e7784326b4a103f78f41ec82c1be66f58"),
    FINISH: (0x94, "3b5c3e8f4adcadaf57217cff98b20e350c7ce7c1f7421086be442eea3e5c3424"),
}
REGISTER_SHA256 = {
    "accel": "e6c9cbb9c4f6ac95b73f7a8ec6de9eaa86f2eafdd116336e39a56bab8b6a2831",
    "portable": "1385cef2cab6fecf00f17b3d54ae079de6bdcc7d340bfb6a2e2e4c47efa319c7",
}


def descriptors(binary: bytes, image: dict) -> dict:
    """Bind the three unslid variable descriptors to initial template contents."""
    symbols = tls.macho(binary)["symbols"]
    section = image["sections"]["__DATA", "__thread_vars"]
    initial = image["sections"]["__DATA", "__thread_data"]
    result = {}
    for key, pattern, offset in (
        ("observer", r"__RNvNCNKNvNtNtCs\w+_6norito4core14decode_attempt8OBSERVER0023___RUST_STD_INTERNAL_VAL", 0x50),
        ("list", r"__RNvNtNtNtNtCs\w+_3std3sys12thread_local11destructors4list5DTORS", 0xf8),
        ("registered", r"__RNvNvNtNtNtNtCs\w+_3std3sys12thread_local5guard5apple6enable10REGISTERED", 0x118),
    ):
        rows = [s for s in symbols if re.fullmatch(pattern, s[0])]
        require(len(rows) == 1 and rows[0][1] in (14, 15, 30), "missing or ambiguous TLS symbol")
        address = rows[0][4]
        pos = address - section["address"]
        require(0 <= pos <= section["size"] - 24 and pos % 24 == 0
                and eh.unpack(binary, section["offset"] + pos, "<3Q") == (0, 0, offset),
                "TLS descriptor changed")
        result[key] = address
    require(initial["size"] == 0x118 and image["sections"]["__DATA", "__thread_bss"]["size"] >= 1
            and eh.unpack(binary, initial["offset"] + 0x50 + 0x48, "<B") == (1,)
            and eh.unpack(binary, initial["offset"] + 0xf8, "<4Q") == (0, 0, 8, 0),
            "unexpected initial observer, destructor vector or guard")
    return result


def registration_site(pc: int, words: dict, pred: dict, observer: int, destructor: int,
                      landing: set[int]) -> int:
    """Follow the TLS accessor, byte guard and successful store around one registration BL."""
    # Each direct predecessor chain starts by materializing the same TLS
    # descriptor. No interior instruction may also be a landing pad or target
    # of any other traversed edge. BLR must obey the ordinary TLV ABI.
    require(len(pred[pc - 20]) == 1, "registration compare bypass")
    test = next(iter(pred[pc - 20]))
    for lo, hi in ((test - 20, test), (pc - 20, pc + 8)):
        require(landing.isdisjoint(range(lo, hi + 1, 4)), "landing pad inside registration guard")
        require(all(pred[q] == {q - 4} for q in range(lo + 4, hi + 1, 4)), "guard interior entry")
    routing.check_address(words, test - 20, 0, observer)
    require([words[q] for q in range(test - 12, test, 4)] == [0xf9400008, 0xd63f0100, 0x39412008]
            and words[test] & 0xff00001f == 0x35000008 and test + 4 != pc - 20,
            "unreviewed observer state load")
    # cbnz w8, compare ; cmp w8, #1 ; b.ne away. The skipped path cannot
    # enter the BL sequence. A successful registration resets this byte to 0.
    require(words[pc - 20] == 0x7100051f and words[pc - 16] in (0x540001e1, 0x54000101)
            and words[pc] >> 26 == 0b100101, "registration state test changed")
    routing.check_address(words, pc - 12, 1, destructor)
    saved = words[pc - 4] & 31
    require(saved in (19, 25) and words[pc - 4] == 0xaa0003e0 | saved
            and words[pc + 4] == 0xaa0003e0 | (saved << 16)
            and words[pc + 8] == 0x3901201f | (saved << 5), "observer reset changed")
    return test


def checked_windows(mode: str, labels: dict, functions: dict, text: bytes, base: int, pred: dict,
                    landing: set) -> dict:
    """Refuse changed instructions and alternate entries into the four reviewed windows."""
    windows = {**WINDOWS, REGISTER: (0xec, REGISTER_SHA256[mode])}
    for name, (size, expected) in windows.items():
        start = labels[name]
        stop = start + size
        require(stop <= functions[start]["end"] and digest(eh.bounded_range(text, start - base, size)) == expected,
                "runtime instruction window changed")
        require(all(q not in landing and (q == start or all(start <= p < stop for p in pred[q]))
                    for q in range(start, stop, 4)), "alternate runtime entry")
    return {name: sha for name, (_, sha) in windows.items()}


def projected_graph(graph: dict, binding: dict) -> tuple[dict, set]:
    """Use the exact verifier and failure boundary from the prior routing comparison."""
    expected = binding["verifier"]["with_landing_pads"]
    require(digest(json.dumps(graph, sort_keys=True, separators=(",", ":")).encode()) == expected["graph_sha256"],
            "verifier graph and routing receipt differ")
    labels = {name: int(addr, 16) for name, addr in binding["entries"].items()}
    edges = defaultdict(set)
    for pc, q, _ in graph["edges"]:
        edges[pc].add(q)
    verifier = labels[routing.VERIFIER["canonical"]]
    partition = routing.conditional_sites(graph, labels, verifier, binding["activation"])
    require(partition == expected["conditional_allocation"]
            and partition["remaining_if_active_outside_failure_entries"] == 4, "runtime site partition changed")
    # Keep all ordinary continuations here, including the inactive allocator
    # arms. The prior routing argument for those two sites stays separate.
    scope = routing.reachable(edges, verifier, {labels[k] for k in routing.FAILURES}, set())
    pred = defaultdict(set)
    for pc in scope:
        for target in edges[pc]:
            if target in scope:
                pred[target].add(pc)
    return pred, scope


def runtime_bound(words: dict, labels: dict, desc: dict, pred: dict, native: dict,
                  landing: set[int]) -> dict:
    """Compute the ordinary registered-list bound under the explicit worker assumptions."""
    wait, once, register = labels[WAIT], labels[ONCE], labels[REGISTER]
    # Once::call offsets 0x28 and 0xa0 mask the low two state bits. Both
    # dispatches compare with RUNNING (1). A second test at 0xcc follows a
    # previous wait, so cannot be the first wait. Other states do not wait.
    require(pred[wait] == {once + 0x48, once + 0xc4}, "new wait caller")
    calls = sorted(pred[register])
    require(len(calls) == 4, "new or missing destructor registration caller")
    checks = {hex(pc): hex(registration_site(pc, words, pred, desc["observer"], labels[DESTROY], landing))
              for pc in calls}
    routing.check_address(words, register + 0x20, 0, desc["list"])
    routing.check_address(words, register + 0x48, 0, desc["registered"])
    require(words[labels[DESTROY] + 8] == 0x52800048 and words[labels[DESTROY] + 12] == 0x39012008,
            "observer destructor state changed")
    finish, grow = labels[FINISH], labels[GROW]
    require(register + 0xc4 in pred[grow] and pred[finish] == {grow + 0x40}
            and native.get(finish + 0x44) == "_realloc" and native.get(finish + 0x58) == "_malloc"
            and native.get(register + 0x74) == "__tlv_atexit", "destructor growth calls changed")
    # The four sites share an eager slot. The first successful call consumes
    # its only unregistered state. Starting at len=capacity=0, the checked
    # register +0x84 branch takes try_reserve(1). grow +0x14..+0x30 selects
    # max(len+1, 2*capacity, 4). finish +0x10 scales by 16 and +0x38 selects
    # malloc for old capacity zero. On success len < capacity, so the
    # redundant grow_one at register +0xe4 is not taken.
    require(words[grow + 0x28] == 0x5280008a and words[finish + 0x10] == 0xd37cec74,
            "destructor vector layout changed")
    capacity = (words[grow + 0x28] >> 5) & 0xffff  # MOVZ w10, #4 on initial growth
    stride = 1 << (64 - ((words[finish + 0x10] >> 16) & 63))  # LSL x20, x3, #4
    return {
        "registration_calls_and_state_tests": checks, "wait_callers": sorted(map(hex, pred[wait])),
        "ordinary_conditional_max": {"observer_registrations": 1, "destructor_capacity": capacity,
                                     "list_malloc_calls": 1, "list_realloc_calls": 0,
                                     "list_requested_bytes": capacity * stride, "list_guard_tlv_atexit_calls": 1,
                                     "once_wait_calls": 0, "thread_new_via_wait": 0},
    }


def inspect_worker(root: Path, mode: str, binding: dict, inputs: dict) -> dict:
    """Recompute the captured graph and bind the machine checks to its timed worker."""
    identity = tls.inspect_worker(root, "canonical", mode, inputs)
    routing.match_source(root, "canonical", mode, SOURCES, inputs)
    keys = ("worker_address", "worker_root", "image_binding_sha256", "stack_audit_sha256",
            "binary_sha256", "build_record_sha256")
    require(all(identity[k] == binding[k] for k in keys), "wrong canonical worker")
    binary = tls.read_bound(root / "canonical" / mode / tls.WORKERS["canonical"], inputs)
    folder = root / "stack" / "canonical" / mode / "raw"
    raw = {f: tls.read_bound(folder / (f + ".txt"), inputs).decode()
           for f in ("disassembly", "starts", "stubs", "unwind")}
    image = eh.parse_macho(binary)
    code, functions, stubs = eh.parse_text(paths.ANNOTATION.sub(r"\1", raw["disassembly"]),
                                           raw["starts"], raw["stubs"], image)
    tables, _ = paths.checked_tables(binary, image, functions, raw["unwind"])
    labels = {}
    for name in (WAIT, REGISTER, ONCE, GROW, FINISH, DESTROY, routing.VERIFIER["canonical"]):
        matches = [addr for addr, fn in functions.items() if fn["name"] == name]
        require(len(matches) == 1, "missing or ambiguous runtime function")
        labels[name] = matches[0]
    graph = eh.coverage_graph(code, functions, stubs, tables, [labels[routing.VERIFIER["canonical"]]], True)
    text = eh.section_bytes(binary, image, "__text")
    base = image["sections"]["__TEXT", "__text"]["address"]
    paths.check_branches(text, base, code, graph["reachable_instructions"])
    pred, scope = projected_graph(graph, binding)
    landing = {q for _, q in graph["landing_pad_seeds"]}
    windows = checked_windows(mode, labels, functions, text, base, pred, landing)
    desc = descriptors(binary, image)
    native = {s["address"]: s["detail"] for s in graph["frontiers"]
              if s["kind"] == "native_edge" and s["address"] in scope}
    words = {base + 4 * i: w for i, (w,) in enumerate(struct.iter_unpack("<I", text))}
    return {
        **{k: identity[k] for k in keys}, "template_bytes": identity["template_bytes"],
        "descriptor_addresses": {k: hex(v) for k, v in desc.items()}, "runtime_windows_sha256": windows,
        "verifier_graph_sha256": binding["verifier"]["with_landing_pads"]["graph_sha256"],
        "unrestricted_native_sites": graph["native_symbols"],
        "native_sites_outside_failure_entries": dict(Counter(native.values())),
        **runtime_bound(words, labels, desc, pred, native, landing),
    }


def report(root: Path) -> dict:
    """Produce one source-bound conditional result for each canonical mode."""
    inputs = {}
    for name in TOOLS:
        tls.read_bound(Path(__file__).with_name(name), inputs)
    for relative, expected in SOURCES.items():
        require(digest(tls.read_bound(ROOT / relative, inputs)) == expected, "canonical source changed")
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
        "schema": "parliament-arm64-worker-registration-v1", "workers": workers, "routing_sha256": PRIOR_SHA256,
        "source_sha256": SOURCES, "tool_sha256": {name: inputs[Path(__file__).with_name(name)] for name in TOOLS},
        "scope": "Conditional System requests for the Rust destructor list from canonical verifier entry. "
                 "Static native site counts retain unrestricted and failure-separated direct traversals.",
        "failure_entries": list(routing.FAILURES),
        "assumptions": [
            "Rust 1.99.1 ARM64 code paths in the named images, trusted local capture, ABI and TLS resolver.",
            "Fresh thread with initial template, empty destructor vector and no other registrations or aliases. "
            "Ordinary success without reentry, unwind, early teardown or opaque mutation of TLS state.",
            "Synchronous worker with no competing or recursive initialization of the same Once and no "
            "preexisting RUNNING state. Unknown calls preserve these premises.",
        ],
        "excluded": ["Native TLV registration, loader, System metadata and actual resident memory",
                     "Other callbacks, indirect targets, exceptions, failure handling, teardown and stack costs"],
        "worker_executed": False, "inputs_unchanged": True, "complete_native_cost_certificate": False,
        "complete_workspace_certificate": False, "unconditional_runtime_bound": False,
        "independent_review": False, "profile_qualified": False, "production_qualified": False,
    }


def main(argv: list[str] | None = None) -> int:
    """Write one fresh receipt only after both comparisons succeed."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        tls.save_json(args.output, report(args.root))
    except (OSError, KeyError, ValueError, TypeError, struct.error) as error:
        print(f"worker registration measurement unavailable: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
