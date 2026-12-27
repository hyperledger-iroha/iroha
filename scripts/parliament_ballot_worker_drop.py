#!/usr/bin/env python3
"""Check the Prg box drop wrappers of four captured ARM64 Parliament workers.

Use --root with the original integrated capture (including review/worker-*.json)
and a fresh --output. For a different capture use --recompute to reproduce
all three component receipts and dispatch from the supplied images. Neither
operation executes the workers or establishes a timing verdict.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import struct
import sys

import parliament_ballot_worker_replay as replay
from parliament_ballot_exception_coverage import digest, require
from parliament_ballot_worker_routing import eh, paths, tls


PRIOR = replay.FOLDER / "worker-replay.json"
PRIOR_SHA = "e1a3ecb5ee02c851744ed507f793e7e455e67e16236be836d571d627ed3b03bc"
WRAPPER = "core::ptr::drop_glue::<iroha_zkp_vole::prg::Prg>"
DEALLOC = "__rustc::__rust_dealloc"
RESUME = "__Unwind_Resume"
# First 30 instructions up to and including BL __Unwind_Resume. Retain
# all register fields and local branches. Only the three checked B/BL
# displacements vary by placement.
BODY = "5f9b64609f6eba812919a1a4d44ef154230b988464f1f3df00193b5968f2d15f"


def target(pc: int, word: int, link: bool) -> int:
    """Resolve an ARM64 B or BL, checking the link bit before masking."""
    require(word >> 26 == (37 if link else 5), "unexpected transfer kind")
    return pc + 4 * ((word & 0x1ffffff) - (word & 0x2000000))


def checked_wrapper(entry: int, words: dict, table: dict, graph: dict,
                    dealloc: int, resume: int) -> dict:
    """Check both exclusive exits of a drop with non-null glue and nonzero size."""
    extent = range(entry, entry + 0x78, 4)
    body = [words[pc] for pc in extent]
    for index, dest in ((17, dealloc), (27, dealloc), (29, resume)):
        require(target(entry + 4 * index, body[index], index != 17) == dest,
                "drop exit target changed")
        body[index] &= 0xfc000000
    require(digest(struct.pack("<30I", *body)) == BODY, "drop wrapper bytes changed")
    # The protected interval includes the entire indirect call. The cleanup
    # must not itself dispatch another local cleanup if deallocation fails.
    rows = [(row["start"] - entry, row["end"] - entry, row["landing_pad"],
             row["action_offset"], row["rust_action"]) for row in table["rows"]]
    require(table["owner_start"] == entry and table["owner_end"] >= extent.stop
            and rows == [(32, 40, entry + 88, 0, "cleanup"), (40, 120, None, 0, "none")],
            "drop cleanup interval changed")
    # Check the direct graph separately, including a possible independent
    # landing-pad entry even where the ordinary predecessor also exists.
    require(set(extent) <= set(graph["reachable_instructions"])
            and [(a, b) for a, b in graph["landing_pad_seeds"] if b in extent] == [(entry, entry + 88)],
            "drop coverage changed")
    incoming = {(a - entry, b - entry) for a, b, _ in graph["edges"] if b in extent and b != entry}
    expected = {(4 * i, 4 * (i + 1)) for i in range(29) if i not in (17, 21)}
    expected.update({(28, 40), (44, 72), (96, 112), (0, 88)})
    require(incoming == expected, "alternate entry to drop wrapper")
    sites = {(row["address"] - entry, row["kind"], row["detail"]) for row in graph["frontiers"]
             if row["address"] in extent and not (
                 row["address"] == entry + 116 and row["kind"] == "function_fallthrough")}
    require(sites == {(36, "indirect_call", "x8"), (116, "native_edge", RESUME)},
            "drop frontier differs")
    # X19 retains the data pointer and X20 retains the table. Slot zero
    # supplies BLR X8. Both deallocation transfers read size and alignment
    # from slots +8 and +16. Count the call itself, never its target body.
    return {"entry": hex(entry), "drop_call": hex(entry + 36), "normal_dealloc": hex(entry + 68),
            "cleanup_entry": hex(entry + 88), "cleanup_dealloc": hex(entry + 108),
            "unwind_resume": hex(entry + 116), "normalized_sha256": BODY,
            "normal_instructions": 18, "instructions_through_drop_call": 10,
            "cleanup_instructions_through_resume_call": 8}


def fill_cleanup(kind: str, index: int, mode: str, pad: int, words: dict, functions: dict) -> int:
    """Follow the exact cleanup load of the pair through its wrapper BL."""
    if kind == "fold":
        # X0 and X1 from SP+136 and SP+160, as saved before fill.
        sequence = (0xaa0003f8, 0xf94047e0, 0xf94053e1)
    elif kind == "node":
        # Reload from SP+32 or use the preserved X19 and X20.
        sequence = ((0xaa0003f3, 0xa94207e0) if mode == "accel"
                    else (0xaa0003f5, 0xaa1303e0, 0xaa1403e1))
    else:
        # The three leaf cases converge on LDP X0,X1,[SP,#16].
        require(kind == "leaf" and index in (0, 1, 2) and words[pad] == 0xaa0003f3,
                "unexpected leaf cleanup")
        if index == 0:
            pad = target(pad + 4, words[pad + 4], False)
        else:
            size = 144 if index == 1 else 128
            helper = target(pad + 8, words[pad + 8], True)
            name = f"<zeroize::Zeroizing<[u8; {size}]> as core::ops::drop::Drop>::drop"
            require(words[pad + 4] == 0x9100c3e0 and functions[helper]["name"] == name,
                    "leaf scratch cleanup changed")
            pad = pad + 12 if index == 1 else target(pad + 12, words[pad + 12], False)
        sequence = (0xa94107e0,)
    require(all(words[pad + 4 * i] == word for i, word in enumerate(sequence)),
            "cleanup pair load changed")
    return pad + 4 * len(sequence)


def check_graph(mode: str, callers: dict, graph: dict, words: dict, functions: dict,
                stubs: dict, tables: dict) -> dict:
    """Bind five fill call sites to three cleanup calls and one ordinary leaf drop."""
    wrappers = {p for p, f in functions.items() if f["name"] == WRAPPER}
    allocators = [p for p, f in functions.items() if f["name"] == DEALLOC]
    resumes = [p for p, name in stubs.items() if name == RESUME]
    require(mode in tls.MODES and len(wrappers) == (2 if mode == "accel" else 1)
            and len(allocators) == len(resumes) == 1, "drop inventory differs")
    calls = {a: b for a, b, kind in graph["edges"] if b in wrappers and kind == "call"}
    require(len(calls) == 4 and set(calls.values()) == wrappers
            and all(kind == "call" and target(a, words[a], True) == b
                    for a, b, kind in graph["edges"] if b in wrappers), "drop callers differ")
    routes = {}
    leaf = None
    for kind, count in (("fold", 1), ("leaf", 3), ("node", 1)):
        sites = sorted(int(v, 16) for v in callers[kind]["caller_instructions_through_fill_call"])
        require(len(sites) == count, "fill site count changed")
        owner = max(p for p in functions if p <= sites[0])
        require(sites[-1] < functions[owner]["end"], "fill caller range differs")
        for index, site in enumerate(sites):
            rows = [r for r in tables[owner]["rows"] if r["start"] <= site and site + 4 <= r["end"]]
            require(len(rows) == 1 and rows[0]["rust_action"] == "cleanup" and rows[0]["action_offset"] == 0
                    and [owner, rows[0]["landing_pad"]] in graph["landing_pad_seeds"],
                    "missing fill cleanup")
            pad = rows[0]["landing_pad"]
            call = fill_cleanup(kind, index, mode, pad, words, functions)
            require(call in calls and owner <= call < functions[owner]["end"], "wrong cleanup wrapper")
            routes[site] = call
        if kind == "leaf":
            leaf = owner
    ordinary = calls.keys() - set(routes.values())
    require(len(routes) == 5 and len(ordinary) == 1, "drop route count differs")
    normal = next(iter(ordinary))
    require(leaf is not None and leaf <= normal < functions[leaf]["end"] and words[normal - 4] == 0xa94107e0,
            "ordinary leaf drop changed")
    return {
        "wrappers": [checked_wrapper(pc, words, tables[pc], graph, allocators[0], resumes[0])
                     for pc in sorted(wrappers)],
        "fill_to_cleanup_call": {hex(src): hex(dst) for src, dst in routes.items()},
        "ordinary_leaf_call": hex(normal), "direct_calls": {hex(a): hex(b) for a, b in calls.items()},
    }


def release_counts(provider: dict, expansion: dict) -> dict:
    """Reconcile scheduled wipe stores and box layouts without counting the same release twice."""
    require(provider.keys() == expansion.keys() and provider, "different provider cases")
    cases = {}
    for name, row in provider.items():
        constructor = expansion[name]
        count = constructor["box_requests"]
        require(type(count) is int and count > 0 and count == constructor["keys"]
                and count * 960 == constructor["box_requested_bytes"] == row["drop_byte_stores"]
                and row["normal_drop_instructions"] == count * (1 + 4 * 960 + 1),
                "box construction and release disagree")
        # Each successful constructor yields one box. On the ordinary
        # source paths, its one consuming drop can use at most one of
        # the checked wrappers. Inlined drops use none. A cleanup exits
        # through a distinct edge of the same wrapper.
        cases[name] = {"source_boxes_upper": count, "released_payload_bytes_upper": 960 * count,
                       "ordinary_wrapper_instructions_upper": 18 * count}
    return cases


def inspect(root: Path, family: str, mode: str, records: dict, inputs: dict, prior: dict | None) -> dict:
    """Recheck the earlier provider transfers and compare both root graphs."""
    key = family + "/" + mode
    binding = replay.dispatch.inspect(root, family, mode, records, inputs)
    if prior is not None:
        require(binding == prior, "dispatch receipt changed")
    folder = root / "stack" / key / "raw"
    raw = {k: tls.read_bound(folder / (k + ".txt"), inputs).decode()
           for k in ("disassembly", "starts", "stubs", "unwind")}
    binary = tls.read_bound(root / key / tls.WORKERS[family], inputs)
    image = eh.parse_macho(binary)
    code, functions, stubs = eh.parse_text(paths.ANNOTATION.sub(r"\1", raw["disassembly"]),
                                           raw["starts"], raw["stubs"], image)
    tables, _ = paths.checked_tables(binary, image, functions, raw["unwind"])
    base = image["sections"]["__TEXT", "__text"]["address"]
    text = eh.section_bytes(binary, image, "__text")
    words = {base + 4 * i: w for i, (w,) in enumerate(struct.iter_unpack("<I", text))}
    routing = records["routing"]["workers"][key]
    results = []
    for scope, start in (("worker", routing["worker_address"]),
                         ("verifier", routing["entries"][replay.routing.VERIFIER[family]])):
        graph = eh.coverage_graph(code, functions, stubs, tables, [int(start, 16)], True)
        require(digest(json.dumps(graph, sort_keys=True, separators=(",", ":")).encode()) ==
                binding["graph_sha256"][scope], "drop graph changed")
        results.append(check_graph(mode, binding["callers"], graph, words, functions, stubs, tables))
    require(results[0] == results[1], "worker and verifier drop paths differ")
    counts = release_counts(*(records[name]["workers"][key]["ordinary_case_ceilings"]
                              for name in ("provider", "expansion")))
    return {**results[0], "binary_sha256": binding["binary_sha256"], "graph_sha256": binding["graph_sha256"],
            "case_ceilings": counts,
            "provider_table": binding["provider_table"],
            "conditional_drop_target": records["provider"]["workers"][key]["entries"]["drop"]}


def report(root: Path, *, recompute: bool = False) -> dict:
    """Check the pinned capture or regenerate every input receipt on the supplied images."""
    inputs = {}
    prior = tls.read_bound(PRIOR, inputs)
    require(digest(prior) == PRIOR_SHA, "integrated receipt changed")
    prior = tls.strict_json(prior.decode())
    for name, expected in prior["tool_sha256"].items():
        require(digest(tls.read_bound(Path(__file__).with_name(name), inputs)) == expected,
                "prior analysis tool changed")
    tool_sha = digest(tls.read_bound(Path(__file__), inputs))
    records, hashes = {}, {}
    for name in ("routing", "provider", "expansion"):
        raw = tls.read_bound(root / "review" / f"worker-{name}.json", inputs)
        hashes[name] = digest(raw)
        if recompute:
            regenerated = replay.CHECKS[name][0].report(root)
            expected = (json.dumps(regenerated, sort_keys=True, indent=2, allow_nan=False) + "\n").encode()
            require(raw == expected, "recomputed component receipt differs")
        else:
            require(hashes[name] == prior["component_sha256"][name], "component receipt changed")
        records[name] = tls.strict_json(raw.decode())
    workers = {key: inspect(root, *key.split("/"), records, inputs, None if recompute else record["dispatch"])
               for key, record in prior["workers"].items()}
    require(len({w["binary_sha256"] for w in workers.values()}) == 4, "duplicate worker image")
    for path in inputs:
        tls.read_bound(path, inputs)
    return {
        "schema": "parliament-arm64-provider-drop-v1", "tool_sha256": tool_sha, "workers": workers,
        "component_sha256": hashes, "components_recomputed": recompute,
        "retained_reference": {"head": prior["head"], "receipt_sha256": PRIOR_SHA, "elapsed": prior["elapsed"]},
        "assumptions": [
            "The pinned images, disassembly, ABI and relocations apply. The supplied provider pair is intact.",
            "A taken cleanup receives the expected restored registers and stack. Scratch drops return normally.",
            "Ordinary source ceilings assume one consuming drop per constructed box. Wrapper visits exclude "
            "the called provider, allocator, cleanup helpers and any inlined drops.",
        ],
        "excluded": [
            "Actual path selection, call counts, pointer provenance and allocator or unwind runtime costs.",
            "CFI restoration, exceptional reentry, indirect transfers outside these paths and full stack bounds.",
        ],
        "inputs_unchanged": True, "worker_executed": False, "complete_native_cost_certificate": False,
        "complete_workspace_certificate": False, "profile_qualified": False, "production_qualified": False,
        "independent_review": False,
    }


def main(argv: list[str] | None = None) -> int:
    """Write a new static report without altering the prior timing verdict."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--recompute", action="store_true", help="rebuild all component reports from a new capture")
    args = parser.parse_args(argv)
    try:
        tls.save_json(args.output, report(args.root, recompute=args.recompute))
    except (OSError, ValueError, KeyError, TypeError, IndexError, struct.error) as error:
        print(f"provider drop comparison unavailable: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
