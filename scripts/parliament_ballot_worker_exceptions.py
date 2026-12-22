#!/usr/bin/env python3
"""Compare ordinary and landing-pad control coverage on four retained ARM64 workers.

Use the same campaign --root as parliament_ballot_worker_tls.py. This checks
table mappings and direct control in the supplied images without executing
workers or assuming an unwind register state. No graph is a stack limit.
"""

from __future__ import annotations

import argparse
from collections import Counter
import json
from pathlib import Path
import re
import struct
import sys

import parliament_ballot_exception_coverage as eh
import parliament_ballot_worker_tls as tls
from parliament_ballot_exception_coverage import digest, require


TOOLS = (*tls.TOOLS, "parliament_ballot_worker_exceptions.py")
# In LLVM output a demangled name may include array lengths such as [u8; 64].
# Remove a complete trailing annotation after a numeric branch destination
# before the general instruction parser sees a semicolon as a comment.
ANNOTATION = re.compile(
    r"^([ \t]*[0-9a-fA-F]+:[ \t]+(?:b|bl|b\.\w+|[ct]bn?z)[ \t]+"
    r"(?:[^;<>\n]*,[ \t]*)?0x[0-9a-fA-F]+) <[^\n]+>[ \t]*$", re.MULTILINE)
REGISTER_BRANCH = {0xD61F0000: "br", 0xD63F0000: "blr", 0xD65F0000: "ret"}
BRANCH_NAMES = eh.CONDITIONAL | {"b", "bl", "braa", "brab", "blraa", "blrab", "retaa", "retab",
                                 *REGISTER_BRANCH.values()}
CONDITIONS = "eq ne hs lo mi pl vs vc hi ls ge lt gt le al nv".split()


def check_branches(text: bytes, start: int, instructions: dict, reached: list[int]) -> dict:
    """Check text control transfers and signed branch displacements against image words."""
    require(len(text) == 4 * len(instructions), "instruction extent changed")
    kinds = Counter()
    # __text can contain inline data in unreached regions. Only decode
    # the union of the ordinary and landing-pad traversals as instructions.
    for pc in reached:
        word, = eh.unpack(text, pc - start, "<I")
        op, args = instructions[pc]
        if word & 0x7C000000 == 0x14000000:
            name, bits, shift = ("bl" if word >> 31 else "b"), 26, 0
        elif word & 0xFF000010 == 0x54000000:
            name, bits, shift = "b.cond", 19, 5
        elif word & 0x7E000000 == 0x34000000:
            name, bits, shift = ("cbnz" if word & (1 << 24) else "cbz"), 19, 5
        elif word & 0x7E000000 == 0x36000000:
            name, bits, shift = ("tbnz" if word & (1 << 24) else "tbz"), 14, 5
        elif (name := REGISTER_BRANCH.get(word & 0xFFFFFC1F)) is not None:
            require(op == name, "register branch kind differs")
            if name == "ret":
                require((word >> 5) & 31 == 30 and args in ("", "x30"), "unreviewed return")
            kinds[name] += 1
            continue
        else:
            require(op not in BRANCH_NAMES and word & 0xFE000000 != 0xD6000000
                    and word >> 24 != 0x54, "unreviewed branch encoding")
            continue
        if name == "b.cond":
            expected = "b." + CONDITIONS[word & 15]
            require({"b.cs": "b.hs", "b.cc": "b.lo"}.get(op, op) == expected, "branch condition differs")
        else:
            require(op == name, "immediate branch kind differs")
        sign = 1 << (bits - 1)
        value = word >> shift
        displacement = (value & (sign - 1)) - (value & sign)
        require(eh.direct_target(args) == pc + 4 * displacement, "branch target differs")
        kinds[name] += 1
    return dict(kinds)


def checked_tables(binary: bytes, image: dict, functions: dict, unwind: str) -> tuple[dict, int]:
    """Join raw compact and FDE records to the captured descriptors and LSDA bytes."""
    compact = eh.parse_unwind(binary, image)
    frame = image["sections"]["__TEXT", "__eh_frame"]
    require(not frame["zerofill"], "unbacked unwind records")
    parsed = eh.parse_eh_frame(eh.section_bytes(binary, image, "__eh_frame"), frame["address"])
    resolved = eh.resolve_unwind(compact, parsed, image, functions)
    rows = re.findall(r"function offset=(0x[0-9a-f]+), LSDA offset=(0x[0-9a-f]+)", unwind)
    captured = {image["base"] + int(a, 16): image["base"] + int(b, 16) for a, b in rows}
    require(captured and len(rows) == len(captured) and captured == resolved["descriptors"],
            "captured descriptors differ from unwind records")
    section = image["sections"]["__TEXT", "__gcc_except_tab"]
    positions = sorted(captured.values())
    require(len(set(positions)) == len(positions), "shared LSDA unsupported")
    limits = dict(zip(positions, positions[1:] + [section["address"] + section["size"]], strict=True))
    tables = {}
    for region in resolved["mappings"]:
        pos, owner = region["lsda"], region["start"]
        if pos is None:
            continue
        data = eh.bounded_range(binary, section["offset"] + pos - section["address"], limits[pos] - pos)
        # Check offsets against the possibly shorter FDE before associating
        # the table with the full function extent (including trailing padding).
        table = eh.parse_lsda(data, owner, region["end"])
        table["owner_end"] = functions[owner]["end"]
        tables[owner] = table
    return tables, resolved["checked_fde_count"]


def summarize(instructions: dict, functions: dict, stubs: dict, tables: dict, root: int,
              text: bytes, start: int) -> dict:
    """Expose the additional frontiers without dropping any ordinary path."""
    before, after = (eh.coverage_graph(instructions, functions, stubs, tables, [root], seed)
                     for seed in (False, True))
    summary = {}
    for label, graph in (("ordinary", before), ("with_landing_pads", after)):
        summary[label] = {
            "instructions": len(graph["reachable_instructions"]),
            "functions": len(graph["reachable_functions"]),
            "frontiers": graph["frontier_counts"],
            "graph_sha256": digest(json.dumps(graph, sort_keys=True, separators=(",", ":")).encode()),
        }
    for key in ("reachable_instructions", "reachable_functions"):
        require(set(before[key]) <= set(after[key]), "ordinary coverage lost")
    existing = {(f["address"], f["kind"], f["detail"]) for f in before["frontiers"]}
    additional = [f for f in after["frontiers"] if (f["address"], f["kind"], f["detail"]) not in existing]
    require(len(existing) + len(additional) == len(after["frontiers"]), "ordinary frontier lost")
    reached = set(after["reachable_functions"]) & tables.keys()
    rows = [row for owner in reached for row in tables[owner]["rows"]]
    seeds = {(owner, row["landing_pad"]) for owner in reached
             for row in tables[owner]["rows"] if row["landing_pad"] is not None}
    require(seeds and sorted(seeds) == [tuple(s) for s in after["landing_pad_seeds"]]
            and {pad for _, pad in seeds} <= set(after["reachable_instructions"]), "missing landing pads")
    return {
        **summary, "reached_branch_counts": check_branches(text, start, instructions, after["reachable_instructions"]),
        "reached_lsda_owners": len(reached), "landing_pad_seeds": len(seeds),
        "protected_rows_by_first_action": dict(Counter(row["rust_action"] for row in rows)),
        "additional_frontiers": dict(Counter(f["kind"] for f in additional)),
        "additional_native_sites": dict(Counter(f["detail"] for f in additional if f["kind"] == "native_edge")),
    }


def inspect_worker(root: Path, family: str, mode: str, inputs: dict) -> dict:
    """Require a single exact family-specific root bound to its image and stack capture."""
    identity = tls.inspect_worker(root, family, mode, inputs)
    binary = tls.read_bound(root / family / mode / tls.WORKERS[family], inputs)
    folder = root / "stack" / family / mode / "raw"
    raw = {f: tls.read_bound(folder / (f + ".txt"), inputs).decode()
           for f in ("disassembly", "starts", "stubs", "unwind")}
    image = eh.parse_macho(binary)
    code, functions, stubs = eh.parse_text(ANNOTATION.sub(r"\1", raw["disassembly"]),
                                           raw["starts"], raw["stubs"], image)
    address = int(identity["worker_address"], 16)
    require([pc for pc, fn in functions.items() if fn["name"] == identity["worker_root"]] == [address],
            "disassembled worker and audited root differ")
    stub = image["sections"]["__TEXT", "__stubs"]
    require(not stub["zerofill"] and stub["flags"] & 255 == 8 and stub["size"] % 12 == 0
            and set(stubs) == set(range(stub["address"], stub["address"] + stub["size"], 12)),
            "native stub inventory differs")
    tables, fdes = checked_tables(binary, image, functions, raw["unwind"])
    return {
        **{k: identity[k] for k in ("binary_sha256", "build_record_sha256", "stack_audit_sha256",
                                    "image_binding_sha256", "worker_root", "worker_address")},
        "raw_sha256": {f: inputs[folder / (f + ".txt")] for f in raw},
        "lsda_owners": len(tables), "fde_count": fdes,
        **summarize(code, functions, stubs, tables, address, eh.section_bytes(binary, image, "__text"),
                    image["sections"]["__TEXT", "__text"]["address"]),
    }


def report(root: Path) -> dict:
    """Bind the four distinct images to their tools, captures and control graphs."""
    inputs = {}
    for name in TOOLS:
        tls.read_bound(Path(__file__).with_name(name), inputs)
    workers = {f"{family}/{mode}": inspect_worker(root, family, mode, inputs)
               for family in tls.WORKERS for mode in tls.MODES}
    require(len({w["binary_sha256"] for w in workers.values()}) == 4, "duplicate worker image")
    for path in inputs:
        tls.read_bound(path, inputs)
    return {
        "schema": "parliament-arm64-worker-exceptions-v1",
        "tool_sha256": {name: inputs[Path(__file__).with_name(name)] for name in TOOLS},
        "workers": workers, "inputs_unchanged": True, "worker_executed": False,
        "scope": "Direct control in the retained executable images. Seed all listed landing pads "
                 "of reached owners, retaining ordinary continuations even after failures.",
        "assumptions": ["Trusted local disassembler labels, native stub names and nonbranch decoding.",
                        "First-action names describe the parsed Rust LSDA encoding only."],
        "excluded": ["Indirect targets and unsupported instructions", "actual unwind and trap behavior",
                     "CFI execution, loaded personalities and landing-pad registers",
                     "native and runtime costs, live allocation bounds and wall time"],
        "complete_exception_semantics": False, "complete_stack_certificate": False,
        "complete_native_cost_certificate": False, "complete_workspace_certificate": False,
        "independent_review": False, "profile_qualified": False, "production_qualified": False,
    }


def main(argv: list[str] | None = None) -> int:
    """Write one fresh receipt only after all four image checks succeed."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        tls.save_json(args.output, report(args.root))
    except (OSError, KeyError, ValueError, TypeError, struct.error) as error:
        print(f"worker exception measurement unavailable: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
