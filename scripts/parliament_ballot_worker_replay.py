#!/usr/bin/env python3
"""Reconcile the integrated ARM64 ballot measurements and replay the native path checks.

Use the same capture root as parliament_ballot_worker_routing.py. The output
records the failed time check even when the static comparisons succeed.
"""

from __future__ import annotations

import argparse
from collections import Counter
import json
from pathlib import Path
import re
import struct
import sys

import parliament_ballot_worker_dispatch as dispatch
import parliament_ballot_worker_registration as registration
import parliament_ballot_worker_release as release
import parliament_ballot_worker_routing as routing
import parliament_ballot_worker_thread as thread
from parliament_ballot_exception_coverage import digest, require
from parliament_ballot_worker_routing import eh, paths, tls


FOLDER = registration.PRIOR.parent.parent / "integrated"
TIMING = "7a8a27e343f0b53b30b36acfc02e659f4977fc2f10a73db4852e7fdc55f4ac73"
LIMIT_NS = 250_000_000
# Hash each regenerated JSON file, including the tool and image bindings.
CHECKS = {
    "routing": (routing, "5255f6914dec46a6b4a90a4db99278253fb416db9302677fc39a7d40a869480a"),
    "provider": (dispatch.provider, "76322bcbafd2e4e96bd41ea54dfe928bda94d5a1982df70fe72b7e30d84cb656"),
    "expansion": (dispatch.expansion, "86595e085abfd3896a6b1642dfd737adaf86270a7f9d3e04a019e2ab15ac534c"),
    "tls": (tls, "639e492d40dd91e74f23b945182a57ee67128e2ae5c5fada6a2de82f67fedcf7"),
    "exceptions": (paths, "e767be6caa4e6e07a4e3eeb0e9901c58f5e9900621c65a90360decf67b206f6f"),
}
RUN_DTORS = "std::sys::thread_local::guard::apple::enable::run_dtors"
GROW_ONE = ('<alloc::raw_vec::RawVec<(*mut u8, unsafe extern "C" fn(*mut u8)), '
            'std::alloc::System>>::grow_one')
# The two wait BLs, the callback ADD and three registration BLs moved.
# Pin every byte and additionally check all six relocated destinations.
ONCE = "2112457ca81a3d34e0831b88b016165442c9fe5d4f9e795d4cf0945181351b0e"
REGISTER = {
    "accel": "7ff1e70515819e753dabc9cdc2368058f68eeb07660a55154abe5ba403c51aca",
    "portable": "2d60b3e50cb9775d2b27ef721f32e8a2f7f71e79457f9b24bd85f4853aeb35ab",
}


def elapsed(record: dict) -> dict:
    """Count every cold observation once, keeping launch-inclusive latency separate."""
    runs = record["runs"]
    require(record["limit_exclusive_ns"] == LIMIT_NS
            and [r["name"] for r in runs] == ["accelerated", "deploy", "rep-2", "rep-3"],
            "campaign or limit changed")
    series = {}
    for run in runs:
        cases = run["cases"]
        require(set(cases) == {"registration", "vote3", "vote500", "vote1000"}
                and all(set(pair) == {"cold_input_valid", "cold_input_late_invalid"}
                        and all(len(samples) == 31 for samples in pair.values()) for pair in cases.values()),
                "missing standalone series")
        values = [(case, phase, index, ns) for case, pair in cases.items()
                  for phase, samples in pair.items() for index, ns in enumerate(samples)]
        require(run["sample_count"] == len(values) and run["maximum_ns"] == max(v[3] for v in values)
                and sorted(run["misses"]) == sorted(list(v) for v in values if v[3] >= LIMIT_NS),
                "standalone misses differ")
        series[run["name"]] = [v[3] for v in values]
    previous = record["positions"]
    require(len(previous) == len({tuple(row[:4]) for row in previous}) == 14
            and all(1 <= n <= 3 and 0 <= i < 31 and old >= LIMIT_NS
                    and runs[n]["cases"][case][phase][i] == current
                    for n, case, phase, i, old, _, current in previous), "prior miss comparison changed")
    canonical = record["canonical_cases"]
    require(Counter(row[0] for row in canonical) == {f"s{seats}-{case}": 31
            for seats in (3, 500, 1000) for case in ("valid", "late-invalid")}
            and all(ns <= wall for _, ns, wall in canonical), "canonical observations changed")
    series["canonical"] = [ns for _, ns, _ in canonical]
    series["charged"] = record["charged"]["times_ns"]
    require(len(series["charged"]) == 248, "charged observations missing")
    series["including_launch"] = [wall for _, _, wall in canonical]
    require(all(type(n) is int and n > 0 for samples in series.values() for n in samples), "invalid elapsed time")
    groups = {k: {"count": len(v), "maximum_ns": max(v), "misses": sum(n >= LIMIT_NS for n in v)}
              for k, v in series.items()}
    for key, field in (("canonical", "cold_verification_ns"), ("including_launch", "supervised_ns")):
        summary = record["canonical"][field]
        require((summary["count"], summary["max"], summary["misses"]) ==
                (groups[key]["count"], groups[key]["maximum_ns"], groups[key]["misses"]),
                "canonical summary differs")
    misses = sum(v["misses"] for k, v in groups.items() if k != "including_launch")
    require(record["observations"] == 1426 and record["misses"] == misses
            and record["strict_time_pass"] is (misses == 0), "wrong time verdict")
    return {"groups": groups, "misses": misses, "observations": 1426, "strict_time_pass": misses == 0,
            "previous_14_maximum_ns": max(row[-1] for row in previous)}


def descriptors(binary: bytes, image: dict) -> dict:
    """Locate the relocated observer and check initial contents in this TLS template."""
    metadata = tls.macho(binary)
    sections = image["sections"]
    table, initial, zero = (sections["__DATA", name] for name in ("__thread_vars", "__thread_data", "__thread_bss"))
    require(initial["size"] == 0x118 and initial["address"] + 0x118 == zero["address"]
            and zero["zerofill"] and zero["size"] == 6208
            and eh.unpack(binary, initial["offset"] + 0x88 + 0x48, "<B") == (1,)
            and eh.unpack(binary, initial["offset"] + 0xf8, "<4Q") == (0, 0, 8, 0),
            "unexpected initial TLS state")
    result = {}
    for key, pattern, offset in (
        ("observer", r"__RNvNCNKNvNtNtCs\w+_6norito4core14decode_attempt8OBSERVER0023___RUST_STD_INTERNAL_VAL", 0x88),
        ("list", r"__RNvNtNtNtNtCs\w+_3std3sys12thread_local11destructors4list5DTORS", 0xf8),
        ("registered", r"__RNvNvNtNtNtNtCs\w+_3std3sys12thread_local5guard5apple6enable10REGISTERED", 0x118),
    ):
        rows = [s for s in metadata["symbols"] if re.fullmatch(pattern, s[0])]
        require(len(rows) == 1 and rows[0][1] in (14, 15, 30), "ambiguous TLS symbol")
        address = rows[0][4]
        pos = address - table["address"]
        require(0 <= pos <= table["size"] - 24 and pos % 24 == 0
                and eh.unpack(binary, table["offset"] + pos, "<3Q") == (0, 0, offset),
                "unexpected TLS descriptor")
        result[key] = address
    return result


def windows(mode: str, labels: dict, functions: dict, text: bytes, base: int,
            pred: dict, landing: set, words: dict, native: dict) -> dict:
    """Check all runtime windows and prove that the moved instructions still target the named entries."""
    checks = {**registration.WINDOWS, registration.ONCE: (0xe0, ONCE),
              registration.REGISTER: (0xec, REGISTER[mode])}
    for name, (length, sha) in checks.items():
        pc = labels[name]
        end = pc + length
        require(end <= functions[pc]["end"] and digest(eh.bounded_range(text, pc - base, length)) == sha,
                "runtime window changed")
        require(all(q not in landing and (q == pc or all(pc <= p < end for p in pred[q]))
                    for q in range(pc, end, 4)), "alternate runtime entry")
    register, once = labels[registration.REGISTER], labels[registration.ONCE]
    routing.check_address(words, register + 0x68, 0, labels[RUN_DTORS])
    require(pred[labels[registration.WAIT]] == {once + 0x48, once + 0xc4}
            and native.get(register + 0x74) == "__tlv_atexit"
            and register + 0xc4 in pred[labels[registration.GROW]]
            and register + 0xe4 in pred[labels[GROW_ONE]], "runtime destination changed")
    return {name: sha for name, (_, sha) in checks.items()}


def runtime(root: Path, mode: str, binding: dict, inputs: dict) -> dict:
    """Follow the observer state tests and separate thread drops on the same verifier graph."""
    routing.match_source(root, "canonical", mode, registration.SOURCES, inputs)
    binary = tls.read_bound(root / "canonical" / mode / tls.WORKERS["canonical"], inputs)
    require(digest(binary) == binding["binary_sha256"], "canonical image changed")
    folder = root / "stack" / "canonical" / mode / "raw"
    raw = {f: tls.read_bound(folder / (f + ".txt"), inputs).decode()
           for f in ("disassembly", "starts", "stubs", "unwind")}
    image = eh.parse_macho(binary)
    code, functions, stubs = eh.parse_text(paths.ANNOTATION.sub(r"\1", raw["disassembly"]),
                                           raw["starts"], raw["stubs"], image)
    tables, _ = paths.checked_tables(binary, image, functions, raw["unwind"])
    verifier = routing.VERIFIER["canonical"]
    labels = {}
    for name in (verifier, registration.WAIT, registration.REGISTER, registration.DESTROY,
                 *registration.WINDOWS, RUN_DTORS, GROW_ONE):
        matches = [addr for addr, fn in functions.items() if fn["name"] == name]
        require(len(matches) == 1, "missing or ambiguous runtime entry")
        labels[name] = matches[0]
    graph = eh.coverage_graph(code, functions, stubs, tables, [labels[verifier]], True)
    text = eh.section_bytes(binary, image, "__text")
    base = image["sections"]["__TEXT", "__text"]["address"]
    paths.check_branches(text, base, code, graph["reachable_instructions"])
    pred, scope = registration.projected_graph(graph, binding)
    landing = {q for _, q in graph["landing_pad_seeds"]}
    native = {s["address"]: s["detail"] for s in graph["frontiers"]
              if s["kind"] == "native_edge" and s["address"] in scope}
    words = {base + 4 * i: w for i, (w,) in enumerate(struct.iter_unpack("<I", text))}
    checked = windows(mode, labels, functions, text, base, pred, landing, words, native)
    desc = descriptors(binary, image)
    template = sum(image["sections"]["__DATA", name]["size"] for name in ("__thread_data", "__thread_bss"))
    return {"binary_sha256": binding["binary_sha256"], "template_bytes": template,
            "descriptor_addresses": {k: hex(v) for k, v in desc.items()}, "runtime_windows_sha256": checked,
            "thread": thread.inspect(code, functions, stubs, words, graph),
            **registration.runtime_bound(words, labels, desc, pred, native, landing)}


def report(root: Path) -> dict:
    """Require the four timed images and reproduce the five underlying static analyses."""
    inputs = {}
    tools = set(dispatch.TOOLS + release.TOOLS + registration.TOOLS) | {Path(__file__).name, Path(thread.__file__).name}
    hashes = {key: digest(tls.read_bound(Path(__file__).with_name(key), inputs)) for key in sorted(tools)}
    for relative, expected in registration.SOURCES.items():
        require(digest(tls.read_bound(registration.ROOT / relative, inputs)) == expected, "source changed")
    timing = tls.read_bound(FOLDER / "timing.json", inputs)
    require(digest(timing) == TIMING, "measurement changed")
    timing = tls.strict_json(timing.decode())
    history = tls.read_bound(FOLDER.parent / "cold.json", inputs)
    require(digest(history) == timing["compared"]
            and tls.strict_json(history.decode())["previous_deploy_misses_replayed"] ==
            [v[:-1] for v in timing["positions"]], "original deploy positions changed")
    results = elapsed(timing)
    peaks = tls.read_bound(FOLDER / "charged-peaks.json", inputs)
    require(digest(peaks) == timing["charged_peaks_sha256"], "charged peaks changed")
    peaks = tls.strict_json(peaks.decode())
    images = {family + "/" + mode: (timing["builds"][mode]["build"]["worker_sha256"] if family == "canonical"
                                    else peaks["workers"][mode]["charged_binary_sha256"])
              for family in tls.WORKERS for mode in tls.MODES}
    require(len(set(images.values())) == 4 and timing["charged"]["worker_sha256"] == images["charged/accel"],
            "timed image mismatch")
    records = {}
    for name, (analysis, expected) in CHECKS.items():
        result = analysis.report(root)
        raw = (json.dumps(result, indent=2, sort_keys=True, allow_nan=False) + "\n").encode()
        require(digest(raw) == expected and {k: v["binary_sha256"] for k, v in result["workers"].items()} == images,
                f"{name} capture or analyzer changed")
        records[name] = result
    workers = {}
    for key, sha in images.items():
        family, mode = key.split("/")
        row = {"dispatch": dispatch.inspect(root, family, mode, records, inputs)}
        if family == "canonical":
            bound = records["routing"]["workers"][key]
            row["release"] = release.inspect_worker(root, mode, bound, inputs)
            row["runtime"] = runtime(root, mode, bound, inputs)
            account = row["runtime"]["thread"]
            require(row["runtime"]["template_bytes"] == records["tls"]["workers"][key]["template_bytes"]
                    and set(row["release"]["system_drops_outside_guard"]) ==
                    {account["uninitialized_free_site"], account["initialized_free_site"]},
                    "release or TLS scope differs")
        require(all(value["binary_sha256"] == sha for value in row.values()), "worker changed")
        workers[key] = row
    for path in inputs:
        tls.read_bound(path, inputs)
    return {
        "schema": "parliament-arm64-integrated-replay-v1", "head": timing["head"], "timing_sha256": TIMING,
        "elapsed": results, "tool_sha256": hashes, "workers": workers,
        "component_sha256": {key: sha for key, (_, sha) in CHECKS.items()},
        "assumptions": [
            "Trusted local compilation, disassembly, ABI, relocations and TLS resolver for the named images.",
            "Ordinary provider and allocator paths with stable activation, mapping, frame and disjoint locals.",
            "Initial TLS on a fresh thread, no competing Once, reentry, unwind, teardown or opaque mutation.",
        ],
        "excluded": [
            "Actual provider selection, indirect or exceptional execution, provenance and native bodies.",
            "Process memory, stack depth, loader and allocator overhead, all-input bounds and platform latency.",
        ],
        "inputs_unchanged": True, "worker_executed": False, "complete_native_cost_certificate": False,
        "complete_workspace_certificate": False, "profile_qualified": False, "production_qualified": False,
        "independent_review": False,
    }


def main(argv: list[str] | None = None) -> int:
    """Save a fresh static comparison and return failure for a missed time limit."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        result = report(args.root)
        tls.save_json(args.output, result)
        if not result["elapsed"]["strict_time_pass"]:
            print("static comparisons complete, cold verification exceeded the time limit", file=sys.stderr)
            return 1
    except (OSError, KeyError, ValueError, TypeError, struct.error, IndexError) as error:
        print(f"integrated replay unavailable: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
