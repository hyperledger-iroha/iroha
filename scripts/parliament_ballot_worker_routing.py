#!/usr/bin/env python3
"""Check conditional allocator routing in the four retained ARM64 worker images.

Use the parent of canonical/, charged/ and stack/ as --root. No process is
launched. The unrestricted inventories include failures and conservatively
seeded landing pads. Guard checks apply at ordinary entries only.
"""

from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import re
import struct
import sys

import parliament_ballot_allocator_activation as activation
import parliament_ballot_worker_exceptions as paths
from parliament_ballot_worker_provider import match_source
from parliament_ballot_worker_exceptions import eh, tls
from parliament_ballot_exception_coverage import digest, require


TOOLS = (*paths.TOOLS, "parliament_ballot_allocator_activation.py",
         "parliament_ballot_worker_provider.py", "parliament_ballot_worker_routing.py")
SOURCES = {
    "canonical": ("crates/iroha_parliament_ballot/examples/canonical_resource_probe/workspace.rs",
                  "46f806c22267c2e57c70769d6d830f97ed57f6c7be1df0b42331f978192d2604"),
    "charged": ("crates/iroha_parliament_ballot_proof/examples/resource_contract/workspace.rs",
                "875e767119f2f462bf0608c57dcadfd3838cbea1e8c7585c1bdb5605cbaa0dca"),
}
VERIFIER = {"canonical": "canonical_resource_probe::verify::cold",
            "charged": "<resource_contract::budget::Reservation>::verify"}
ROUTED = "<canonical_resource_probe::workspace::Routed as core::alloc::global::GlobalAlloc>::alloc"
SYSTEM = "<std::alloc::System as core::alloc::global::GlobalAlloc>::alloc"
SHIMS = {"__rustc::__rust_" + name for name in ("alloc", "alloc_zeroed", "realloc")}
ALLOC = {"_malloc", "_posix_memalign", "_realloc"}
NATIVE = ALLOC | {"_free", "_mmap", "_munmap"}
FAILURES = ("core::panicking::panic_fmt", "core::panicking::panic_nounwind_fmt",
            "alloc::alloc::handle_alloc_error")
RUNTIME = ("std::sys::sync::once::queue::wait", "std::sys::thread_local::destructors::list::register")


def flag_location(binary: bytes, family: str) -> tuple[str, int]:
    """Require the local symbol and zero-fill region of this compiler's private byte."""
    metadata = tls.macho(binary)
    canonical = family == "canonical"
    pattern = (r"__RNvNtCs[0-9A-Za-z]+_24canonical_resource_probe9workspace6ACTIVE\.0"
               if canonical else "__MergedGlobals")
    symbols = [s for s in metadata["symbols"] if re.fullmatch(pattern, s[0])]
    require(len(symbols) == 1, "ambiguous activation storage")
    name, kind, section, _, flag, _, _ = symbols[0]
    require(kind in (14, 30) and 1 <= section <= len(metadata["sections"]), "nonlocal activation")
    seg, key, start, size, _, zero = metadata["sections"][section - 1]
    require(zero and seg == "__DATA" and key == ("__common" if canonical else "__bss")
            and start <= flag and flag + (1 if canonical else 24) <= start + size,
            "unexpected activation storage")
    return name, flag


def check_address(words: dict, pc: int, register: int, flag: int) -> None:
    """Independently decode a signed ADRP page plus an unshifted ADD immediate."""
    page, add = words[pc], words[pc + 4]
    require(page & 0x9F00001F == 0x90000000 | register
            and add & 0xFFC003FF == 0x91000000 | (register << 5) | register, "flag address pair changed")
    imm = ((page >> 29) & 3) | (((page >> 5) & 0x7ffff) << 2)
    pages = (imm & 0xfffff) - (imm & 0x100000)
    require((pc & ~4095) + pages * 4096 + ((add >> 10) & 4095) == flag, "wrong activation byte")


def checked_accesses(code: dict, words: dict, graph: dict, entry: int, flag: int, owner: str) -> list:
    """Resolve ordinary flag-derived uses, checking merged globals at their exact offsets."""
    states, problems = activation.propagate(graph, code, entry, flag)
    # These four STRs write the two independent eight-byte charge fields.
    # The earlier single-byte checker rejects *all* offset references. Check
    # exactly this disjoint subset here. No unknown use is discarded.
    disjoint = {
        "resource_contract::workspace::run": {0xf9000abf: "xzr, [x21, #0x10]", 0xf90006bf: "xzr, [x21, #0x8]"},
        "resource_contract::workspace::worker": {0xf9000ad5: "x21, [x22, #0x10]", 0xf90006d4: "x20, [x22, #0x8]"},
    }.get(owner, {})
    for issue in problems:
        pc = int(issue["address"], 16)
        expected = disjoint.pop(words[pc], None)
        require(expected is not None and code[pc] == ("str", expected)
                and issue["reason"] == "unsupported flag-derived memory offset/writeback"
                and states[pc][0].get((words[pc] >> 5) & 31) == flag, "unresolved flag-derived access")
        del states[pc]
    require(not disjoint, "merged charge stores changed")
    accesses = activation.flag_accesses(code, states, flag)
    for item in accesses:
        pc = int(item["address"], 16)
        op, args = code[pc]
        reg, base = args.split(", ")
        rt = 31 if reg == "wzr" else int(reg[1:])
        rn = int(base[2:-1])
        require(op in ("ldaprb", "stlrb") and words[pc] ==
                (0x38bfc000 if op == "ldaprb" else 0x089ffc00) | (rn << 5) | rt, "atomic byte mismatch")
        if op == "stlrb":
            if item["value"] == 1:
                origin = pc - (12 if owner.startswith("resource_contract::") else 16)
                require(words[origin] == 0x52800020 | rt and not activation.reaches(graph, entry, pc, {origin}),
                        "activation value is not the dominating move of one")
            else:
                require(rt == 31, "clear changed")
    return accesses


def checked_guard(entry: int, graph: dict, code: dict, words: dict, functions: dict,
                  stubs: dict, load: int, worker: int) -> dict:
    """Require the acquired byte's zero arm to dominate each ordinary System path."""
    branch = load + 4
    if functions[entry]["name"] == "__rustc::__rust_realloc":
        # This allocator schedules ARENA's ADRP/ADD before testing w8.
        require(words[branch] & 0x9F00001F == 0x90000018 and words[branch + 4] & 0xFFC003FF == 0x91000318,
                "unexpected instructions between acquire and zero test")
        branch += 8
    require(code[load][1].startswith("w8, ") and code[branch][0] == "cbz" and code[branch][1].startswith("w8, ")
            and words[branch] & 0xff00001f == 0x34000008, "zero test does not consume acquired byte")
    zero = activation.target(code[branch][1])
    sites, stops = {}, {}
    for pc in graph:
        if code[pc][0] not in ("bl", "b"):
            continue
        dest = activation.target(code[pc][1])
        label = stubs.get(dest) or functions.get(dest, {}).get("name")
        if label in ALLOC | {SYSTEM}:
            sites[pc] = label
        if label in ("__exit", "resource_contract::workspace::exhausted") and code[pc][0] == "bl":
            stops[pc] = label
    expected = [SYSTEM] if entry == worker else ["_malloc", "_posix_memalign"]
    require(sorted(sites.values()) == expected and not activation.reaches(graph, entry, branch, {load}),
            "allocator sites or guard domination changed")
    conditions = {}
    for pc in sites:
        require(activation.reaches(graph, entry, pc) and not activation.reaches(graph, entry, pc, {branch})
                and activation.reaches(graph, zero, pc), "unguarded System site")
        if activation.reaches(graph, branch + 4, pc):
            required = [s for s in stops if not activation.reaches(graph, branch + 4, pc, {s})]
            require(len(required) == 1, "System reachable from active arm")
            conditions[hex(required[0])] = stops[required[0]]
    return {"load": hex(load), "branch": hex(branch), "inactive_target": hex(zero),
            "ordinary_sites": {hex(k): v for k, v in sorted(sites.items())},
            "requires_no_normal_return": conditions}


def inspect_activation(code: dict, text: bytes, base: int, functions: dict, stubs: dict, tables: dict,
                       worker: int, verifier: int, family: str, flag: int) -> dict:
    """Check the release stores, their dominance and the recognized allocation guards."""
    words = {base + 4 * i: word for i, (word,) in enumerate(struct.iter_unpack("<I", text))}
    root = tls.WORKERS[family]
    fn = {pc: {"name": f["name"], "address": hex(pc), "end": hex(f["end"])} for pc, f in functions.items()}
    refs = activation.references(code, flag, fn)
    owners = sorted({int(r["function_address"], 16) for r in refs})
    canonical = family == "canonical"
    expected = {root + "::workspace::" + n for n in ("worker", "run")}
    expected |= {ROUTED} if canonical else SHIMS | {root + "::main"}
    require(worker in owners and functions[worker]["name"] == root + "::workspace::worker"
            and len(refs) == (5 if canonical else 6) and len(owners) == len(expected)
            and {functions[x]["name"] for x in owners} == expected, "flag reference inventory changed")
    guards, stores, uses = {}, [], {}
    for entry in owners:
        owner = functions[entry]["name"]
        local, _ = activation.cfg(entry, functions[entry]["end"], code, eh.STRAIGHT | {"ldumax"})
        paths.check_branches(text, base, code, list(local))
        accesses = checked_accesses(code, words, local, entry, flag, owner)
        for ref in (r for r in refs if int(r["function_address"], 16) == entry):
            pc = int(ref["address"], 16)
            check_address(words, pc, int(ref["register"][1:]), flag)
            require(pc in local and any(activation.reaches(local, pc + 8, int(a["address"], 16)) for a in accesses),
                    "unresolved activation reference")
        uses[owner] = accesses
        stores.extend((entry, int(a["address"], 16), a["value"]) for a in accesses if a["kind"] == "store")
        if owner in SHIMS | {ROUTED} or (entry == worker and not canonical):
            loads = [int(a["address"], 16) for a in accesses if a["kind"] == "load"]
            require(len(loads) == 1 and (entry == worker or entry not in tables), "allocator entry or acquire changed")
            guards[owner] = checked_guard(entry, local, code, words, functions, stubs, loads[0], worker)
        if entry == worker:
            worker_graph = local
    require(len(stores) == 3 and sorted((pc == worker, value) for pc, _, value in stores) ==
            [(False, 0), (True, 0), (True, 1)] and all(pc == worker or functions[pc]["name"].endswith("::run")
                                                       for pc, _, _ in stores), "flag writer changed")
    armed = next(pc for _, pc, value in stores if value)
    clear = next(pc for start, pc, value in stores if start == worker and not value)
    calls = [p for p in worker_graph if code[p][0] == "bl" and activation.target(code[p][1]) == verifier]
    require(len(calls) == 1 and not activation.reaches(worker_graph, worker, calls[0], {armed})
            and not activation.reaches(worker_graph, clear, calls[0]), "verification outside activation")
    return {"flag_accesses": uses, "guards": guards, "worker_activation": hex(armed),
            "worker_clear": hex(clear), "verification_call": hex(calls[0]),
            "known_writers": sorted({hex(pc) for pc, _, _ in stores})}


def reachable(edges: dict, root: int, stop: set, blocked: set) -> set:
    """Remove only named entries and exact edges. Other call continuations remain."""
    reached, pending = set(), [root]
    while pending:
        pc = pending.pop()
        if pc in reached or pc in stop:
            continue
        reached.add(pc)
        pending.extend(q for q in edges.get(pc, ()) if (pc, q) not in blocked)
    return reached


def conditional_sites(graph: dict, labels: dict, verifier: int, inventory: dict) -> dict:
    """Partition static verifier sites. Never infer a value for a landing-pad register."""
    edges = defaultdict(set)
    for pc, q, _ in graph["edges"]:
        edges[pc].add(q)
    unrestricted = reachable(edges, verifier, set(), set())
    require(unrestricted == set(graph["reachable_instructions"]), "graph reconstruction lost coverage")
    require(set(inventory["known_writers"]).isdisjoint(map(hex, graph["reachable_functions"])),
            "known flag writer reachable inside verification")
    calls = {s["address"]: s for s in graph["frontiers"] if s["kind"] == "native_edge" and s["detail"] in ALLOC}
    blocked, guarded = set(), set()
    for owner, row in inventory["guards"].items():
        # No claim about the initial record-copy call outside the verifier,
        # nor any guard in a function that has its own LSDA landing pads.
        if owner not in SHIMS | {ROUTED}:
            continue
        branch, zero = (int(row[k], 16) for k in ("branch", "inactive_target"))
        require(zero in edges[branch] and branch + 4 in edges[branch], "guard missing from verifier")
        blocked.add((branch, zero))
        for key, symbol in row["requires_no_normal_return"].items():
            pc = int(key, 16)
            require(symbol == "__exit" and pc + 4 in edges[pc], "unreviewed verifier termination")
            blocked.add((pc, pc + 4))
        for key, stub in row["ordinary_sites"].items():
            pc = int(key, 16)
            require(pc in calls and calls[pc]["owner_name"] == owner and calls[pc]["detail"] == stub,
                    "guarded allocation site changed")
            guarded.add(pc)
    active = reachable(edges, verifier, set(), blocked)
    require(set(calls) - active == guarded, "guarded-site partition changed")
    failures = {labels[name] for name in FAILURES}
    outside = reachable(edges, verifier, failures, blocked)
    # Test each runtime dependency separately with the same three failure
    # entries removed. Sites needing these routines stay in the reported total.
    dependencies = {name: reachable(edges, verifier, failures | {labels[name]}, blocked) for name in RUNTIME}
    return {
        "unrestricted": len(calls), "ordinary_guarded": len(guarded),
        "remaining_if_active": len(calls.keys() & active),
        "remaining_if_active_outside_failure_entries": len(calls.keys() & outside),
        "remaining_sites_if_active": [
            {"address": hex(pc), "stub": calls[pc]["detail"], "owner": calls[pc]["owner_name"],
             "requires_failure_entry": pc not in outside,
             "required_runtime_entries_outside_failures": [k for k, reachable_set in dependencies.items()
                                                            if pc in outside and pc not in reachable_set]}
            for pc in sorted(calls.keys() & active)],
    }


def native_inventory(code: dict, text: bytes, base: int, functions: dict, stubs: dict, tables: dict,
                     root: int, labels: dict, inventory: dict, *, verifier: bool) -> dict:
    """Recompute both independent traversals and retain every additional native allocation edge."""
    result, prior = {}, set()
    for label, seed in (("ordinary", False), ("with_landing_pads", True)):
        graph = eh.coverage_graph(code, functions, stubs, tables, [root], seed)
        paths.check_branches(text, base, code, graph["reachable_instructions"])
        sites = {(s["address"], s["detail"]) for s in graph["frontiers"]
                 if s["kind"] == "native_edge" and s["detail"] in NATIVE}
        require(prior <= sites, "ordinary native site lost")
        row = {"graph_sha256": digest(json.dumps(graph, sort_keys=True, separators=(",", ":")).encode()),
               "unrestricted_sites": dict(Counter(symbol for _, symbol in sites)),
               "frontiers": graph["frontier_counts"]}
        if seed:
            row["additional_sites"] = [[hex(pc), symbol] for pc, symbol in sorted(sites - prior)]
        if verifier:
            row["conditional_allocation"] = conditional_sites(graph, labels, root, inventory)
        prior = sites
        result[label] = row
    return result


def inspect_worker(root: Path, family: str, mode: str, inputs: dict) -> dict:
    """Bind symbol, reviewed workspace source and checkable graph entries to a timed image."""
    identity = tls.inspect_worker(root, family, mode, inputs)
    path, expected = SOURCES[family]
    require(digest(tls.read_bound(Path(__file__).resolve().parents[1] / path, inputs)) == expected,
            "reviewed worker source changed")
    match_source(root, family, mode, {path: expected}, inputs)
    binary = tls.read_bound(root / family / mode / tls.WORKERS[family], inputs)
    folder = root / "stack" / family / mode / "raw"
    raw = {f: tls.read_bound(folder / (f + ".txt"), inputs).decode()
           for f in ("disassembly", "starts", "stubs", "unwind")}
    image = eh.parse_macho(binary)
    code, functions, stubs = eh.parse_text(paths.ANNOTATION.sub(r"\1", raw["disassembly"]),
                                           raw["starts"], raw["stubs"], image)
    stub = image["sections"]["__TEXT", "__stubs"]
    require(not stub["zerofill"] and stub["flags"] & 255 == 8 and stub["size"] % 12 == 0
            and set(stubs) == set(range(stub["address"], stub["address"] + stub["size"], 12))
            and {s for s in stubs.values() if re.search("alloc|align|free|mmap|munmap", s)} == NATIVE,
            "native allocators or stub geometry changed")
    labels = {}
    for name in (*FAILURES, *RUNTIME, VERIFIER[family], identity["worker_root"]):
        matches = [addr for addr, fn in functions.items() if fn["name"] == name]
        require(len(matches) == 1, "missing or ambiguous control entry")
        labels[name] = matches[0]
    worker, verifier = labels[identity["worker_root"]], labels[VERIFIER[family]]
    require(worker == int(identity["worker_address"], 16), "worker differs from audited entry")
    tables, _ = paths.checked_tables(binary, image, functions, raw["unwind"])
    symbol, flag = flag_location(binary, family)
    args = (code, eh.section_bytes(binary, image, "__text"), image["sections"]["__TEXT", "__text"]["address"],
            functions, stubs, tables)
    inventory = inspect_activation(*args, worker, verifier, family, flag)
    return {
        **{k: identity[k] for k in ("binary_sha256", "build_record_sha256", "stack_audit_sha256",
                                    "image_binding_sha256", "worker_root", "worker_address")},
        "workspace_sha256": expected, "flag_location": hex(flag), "flag_symbol": symbol,
        "merged_byte_inferred": family == "charged", "activation": inventory,
        "entries": {k: hex(v) for k, v in labels.items()},
        "worker": native_inventory(*args, worker, labels, inventory, verifier=False),
        "verifier": native_inventory(*args, verifier, labels, inventory, verifier=True),
    }


def report(root: Path) -> dict:
    """Separate conditional ordinary routing from native calls and exceptional paths."""
    inputs = {}
    for name in TOOLS:
        tls.read_bound(Path(__file__).with_name(name), inputs)
    workers = {f"{family}/{mode}": inspect_worker(root, family, mode, inputs)
               for family in tls.WORKERS for mode in tls.MODES}
    require(len({w["binary_sha256"] for w in workers.values()}) == 4, "duplicate worker image")
    for path in inputs:
        tls.read_bound(path, inputs)
    return {
        "schema": "parliament-arm64-worker-routing-v1",
        "tool_sha256": {name: inputs[Path(__file__).with_name(name)] for name in TOOLS},
        "workers": workers, "inputs_unchanged": True, "worker_executed": False,
        "scope": "Static direct sites for the named stubs. Counts measure distinct sites, not invocations or bytes.",
        "tracked_stubs": sorted(NATIVE), "allocation_stubs": sorted(ALLOC), "failure_entries": list(FAILURES),
        "assumptions": [
            "Trusted local disassembly, symbol names, ABI and reviewed source compilation.",
            "The zero-offset byte of the charged image's merged storage corresponds to private ACTIVE.",
            "Ordinary verifier entry follows worker activation. No alias, callback or concurrent clear changes "
            "the byte before completion. The conditional graph uses nonzero acquire results at ordinary "
            "entries of the listed allocators and no normal return at the listed fatal calls.",
            "Removing failure entries is a separate projection. All their callers retain ordinary continuations.",
        ],
        "excluded": ["Indirect targets, callbacks, unsupported instructions, register restoration and actual unwinds",
                     "Noninterference proof, unrecognized aliases, free provenance and actual runtime allocation",
                     "Native, thread and TLS costs, stack depth, time and all-input completion"],
        "unconditional_activation": False, "complete_allocation_coverage": False,
        "complete_native_cost_certificate": False, "complete_workspace_certificate": False,
        "independent_review": False, "profile_qualified": False, "production_qualified": False,
    }


def main(argv: list[str] | None = None) -> int:
    """Publish a new receipt after all four comparisons."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        tls.save_json(args.output, report(args.root))
    except (OSError, KeyError, ValueError, TypeError, struct.error) as error:
        print(f"worker routing measurement unavailable: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
