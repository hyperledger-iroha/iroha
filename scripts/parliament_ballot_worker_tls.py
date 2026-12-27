#!/usr/bin/env python3
"""Measure the static TLS template in four retained ARM64 ballot workers.

Use the common parent of canonical/, charged/ and stack/ as --root. The
build and stack records bind the images. No worker, compiler or external
tool runs. The output measures main-image sections only. It cannot certify
native allocations, stack depth, production readiness or signature validity.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import sys

from check_parliament_ballot_canonical_resources import save_json, strict_json
from parliament_ballot_current_correspondence import macho
from parliament_ballot_exception_coverage import digest, parse_macho, require


WORKERS = {"canonical": "canonical_resource_probe", "charged": "resource_contract"}
MODES = ("accel", "portable")
TLS_TYPES = {"__thread_data": 0x11, "__thread_bss": 0x12, "__thread_vars": 0x13}
TOOLS = ("parliament_ballot_worker_tls.py", "parliament_ballot_current_correspondence.py",
         "parliament_ballot_exception_coverage.py", "check_parliament_ballot_canonical_resources.py")


def measure_image(data: bytes, worker: str, address: int) -> dict:
    """Check function identity and the contiguous initialized and zero-fill spans."""
    require(worker in WORKERS.values(), "unknown worker")
    image = parse_macho(data)
    metadata = macho(data)
    # The reviewed Rust v0 symbol must be a defined __text function in
    # the expected worker crate, at the exact audited function start.
    name = rf"__RNvNtCs[0-9A-Za-z]+_{len(worker)}{worker}9workspace6worker"
    matches = [symbol for symbol in metadata["symbols"] if re.fullmatch(name, symbol[0])]
    require(len(matches) == 1 and address in image["function_starts"], "missing or ambiguous worker")
    _, kind, section, _, location, _, _ = matches[0]
    require(kind in (0x0E, 0x0F, 0x1E) and location == address
            and 1 <= section <= len(metadata["sections"])
            and metadata["sections"][section - 1][:2] == ("__TEXT", "__text"),
            "worker symbol and audited root differ")

    sections = image["sections"]
    # Other TLS representations, including variable pointers or initializer
    # function tables, need a separate layout review.
    for (segment, key), item in sections.items():
        if key.startswith("__thread") or 0x11 <= (item["flags"] & 255) <= 0x15:
            require(segment == "__DATA" and TLS_TYPES.get(key) == item["flags"],
                    "unreviewed TLS section or flags")
    require(all(("__DATA", key) in sections for key in TLS_TYPES), "missing TLS section")
    initial, zero, descriptors = (sections["__DATA", key] for key in TLS_TYPES)
    require(all(value["size"] > 0 and (value["address"] | value["size"]) % 8 == 0
                for value in (initial, zero, descriptors)), "unaligned or empty TLS extent")
    require(initial["address"] + initial["size"] == zero["address"] and zero["offset"] == 0,
            "noncontiguous or file-backed TLS zero fill")
    require(descriptors["size"] % 24 == 0, "partial three-word TLS descriptor")
    # File ranges have already been checked. Include virtual-only __thread_bss
    # in the overlap check as well.
    ranges = sorted((v["address"], v["address"] + v["size"]) for v in sections.values() if v["size"])
    require(all(a[1] <= b[0] for a, b in zip(ranges, ranges[1:])), "overlapping VM sections")
    start = initial["offset"]
    return {
        "initialized_bytes": initial["size"], "zero_fill_bytes": zero["size"],
        "template_bytes": initial["size"] + zero["size"],
        "initialized_sha256": digest(data[start:start + initial["size"]]),
        "descriptor_bytes_separate": descriptors["size"],
        "descriptor_count": descriptors["size"] // 24,
    }


def read_bound(path: Path, inputs: dict[Path, str]) -> bytes:
    """Refuse a changed digest on repeated reads, including the final check."""
    data = path.read_bytes()
    value = digest(data)
    require(inputs.setdefault(path, value) == value, "input changed during TLS measurement")
    return data


def inspect_worker(root: Path, family: str, mode: str, inputs: dict[Path, str]) -> dict:
    """Match one build, stack capture, binary and family-specific worker root."""
    require(family in WORKERS and mode in MODES, "unknown worker family or mode")
    worker = WORKERS[family]
    path = root / family / mode / worker
    build_path = (path.parent if family == "canonical" else root / family) / "build.json"
    audit_path = root / "stack" / family / mode / "audit.json"
    binary = read_bound(path, inputs)
    build = strict_json(read_bound(build_path, inputs).decode())
    audit = strict_json(read_bound(audit_path, inputs).decode())
    sha = inputs[path]
    require(build["qualification"] is False, "unexpected qualification claim")
    if family == "canonical":
        require(build["profile"] == "release" and build["mode"] == mode and build["worker_sha256"] == sha,
                "canonical release worker and build record differ")
    else:
        entry = build["binaries"][mode]
        require(build["build_passed"] is True and build["failure"] is None and build["source_changes"] == {}
                and entry["sha256"] == sha
                and entry["features"] == ("diagnostics,accel" if mode == "accel" else "diagnostics"),
                "charged worker and build record differ")

    identity, binding = audit["identity"], audit["image_binding"]
    binding_sha = digest(json.dumps(binding, sort_keys=True, separators=(",", ":")).encode())
    require(all(re.fullmatch("[0-9a-f]{64}", binding[key]) for key in ("analyzer_sha256", "objdump_sha256")),
            "malformed audit tool identity")
    require(audit["format"] == "parliament-arm64-stack-audit-v1"
            and audit["profile_qualified"] is False and audit["complete_workspace_certificate"] is False
            and identity["binary_tool_and_analyzer_unchanged_during_capture"] is True
            and identity["binary_sha256"] == binding["binary_sha256"] == sha
            and identity["script_sha256"] == binding["analyzer_sha256"]
            and identity["objdump_sha256"] == binding["objdump_sha256"]
            and binding_sha == audit["image_binding_sha256"], "inconsistent stack audit binding")
    # Always read files under the supplied root. Capture paths in an audit
    # may refer to its original machine and never supply a path to open.
    artifacts = (("disassembly", "disassembly"), ("starts", "function_starts"),
                 ("stubs", "native_stubs"), ("unwind", None))
    for (filename, key), command in zip(artifacts, identity["commands"], strict=True):
        raw = audit_path.parent / "raw" / f"{filename}.txt"
        read_bound(raw, inputs)
        require(inputs[raw] == command["sha256"] and (key is None or inputs[raw] == binding[key + "_sha256"]),
                "stack capture member changed")
    symbol = worker + "::workspace::worker"
    roots = [row for row in audit["roots"] if row["root"] == symbol]
    require(len(roots) == 1, "missing or duplicate audited worker root")
    address = roots[0]["address"]
    require(re.fullmatch("0x[0-9a-f]+", address) is not None
            and [fn["address"] for fn in audit["functions"] if fn["name"] == symbol] == [address],
            "worker root absent from function inventory")
    return {
        "binary_sha256": sha, "build_record_sha256": inputs[build_path],
        "stack_audit_sha256": inputs[audit_path], "image_binding_sha256": binding_sha,
        "worker_root": symbol, "worker_address": address,
        **measure_image(binary, worker, int(address, 16)),
    }


def report(root: Path) -> dict:
    """Measure all four distinct workers without combining their TLS sizes."""
    inputs = {}
    for name in TOOLS:
        read_bound(Path(__file__).with_name(name), inputs)
    workers = {f"{family}/{mode}": inspect_worker(root, family, mode, inputs)
               for family in WORKERS for mode in MODES}
    require(len({row["binary_sha256"] for row in workers.values()}) == 4, "duplicate worker image")
    for path in inputs:
        read_bound(path, inputs)
    return {
        "schema": "parliament-arm64-worker-tls-v1",
        "tool_sha256": {name: inputs[Path(__file__).with_name(name)] for name in TOOLS},
        "workers": workers, "inputs_unchanged": True, "worker_executed": False,
        "scope": "Main executable TLS initialization template per image. Descriptors are separate.",
        "excluded": ["other images", "loader and thread storage", "System allocator and metadata",
                     "TLS destructors and registration", "stack, heap and runtime costs"],
        "external_allocations_covered": False, "complete_native_cost_certificate": False,
        "complete_workspace_certificate": False, "independent_review": False,
        "complete_stack_certificate": False, "profile_qualified": False, "production_qualified": False,
    }


def main(argv: list[str] | None = None) -> int:
    """Publish a fresh receipt only after all inputs and measurements agree."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        save_json(args.output, report(args.root))
    except (OSError, KeyError, TypeError, ValueError) as error:
        print(f"worker TLS measurement unavailable: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
