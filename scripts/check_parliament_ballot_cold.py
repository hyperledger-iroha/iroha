#!/usr/bin/env python3
"""Measure canonical ballot verification in fresh supervised processes.

Each round includes valid public fixtures for 3, 500 and 1,000 seats and
the late-invalid 1,000-seat fixture. Supply both smaller late-invalid cases
for six-case coverage. Both 1,000-seat cases must use --max-context fixtures.
The accelerated diagnostic requires every measured verification below 250 ms.
Portable timing is descriptive. Neither result qualifies a hardware baseline.
"""

from __future__ import annotations

import argparse
from dataclasses import replace
import math
from pathlib import Path
import platform
import statistics
import sys

if __package__:
    from . import check_parliament_ballot_canonical_resources as probe
else:
    import check_parliament_ballot_canonical_resources as probe


ROOT = Path(__file__).resolve().parents[1]
FEATURE_TARGETS = ("canonical_resource_probe", "iroha_parliament_ballot_proof", "iroha_zkp_vole")
REQUIRED_SOURCES = {
    "Cargo.lock", "Cargo.toml",
    "crates/iroha_parliament_ballot/examples/canonical_resource_probe.rs",
    "crates/iroha_parliament_ballot/examples/canonical_resource_probe/workspace.rs",
    *(f"crates/{name}/{path}" for name in ("iroha_parliament_ballot", *FEATURE_TARGETS[1:])
      for path in ("Cargo.toml", "src/lib.rs")),
}
LIMIT_NS = 250_000_000
REQUIRED = ("s3-valid", "s500-valid", "s1000-valid", "s1000-late-invalid")
FULL = REQUIRED + ("s3-late-invalid", "s500-late-invalid")
CONTEXT_BYTES = {3: 1_352, 500: 65_963, 1000: 130_995}
# V1 generator pair. The first coefficient follows the fixed proof prefix.
COEFFICIENT_OFFSET = 221_712
PROOF_START = 443


def distribution(values: list[int]) -> dict:
    """Summarize nanoseconds with nearest-rank p95 and an inclusive miss count."""
    if any(type(value) is not int or value <= 0 for value in values):
        raise ValueError("invalid timing sample")
    ordered = sorted(values)
    return {
        "count": len(values),
        "first": values[0] if values else None,
        "min": ordered[0] if values else None,
        "median": statistics.median(ordered) if values else None,
        "p95": ordered[(95 * len(values) - 1) // 100] if values else None,
        "max": ordered[-1] if values else None,
        "misses": sum(value >= LIMIT_NS for value in values),
    }


def measurements(rows: list[dict]) -> dict:
    """Include launch failures in counts and keep both clock domains separate."""
    checked = [row for row in rows if row["pass"]]
    return {
        "launches": len(rows),
        "failures": len(rows) - len(checked),
        "first_launch_pass": bool(rows) and rows[0]["pass"],
        "cold_verification_ns": distribution([row["cold_verification_ns"] for row in checked]),
        "supervised_ns": distribution([row["supervised_ns"] for row in rows if "supervised_ns" in row]),
        "max_block_end": max((row["arena_max_block_end"] for row in checked), default=None),
    }


def load_fixtures(paths: list[Path], originals: dict[Path, str]) -> dict:
    """Freeze public inputs once, checking the complete case set before launch."""
    fixtures, contexts, envelopes = {}, {}, set()
    for path in paths:
        raw = (path / "manifest.json").read_bytes()
        manifest = probe.strict_json(raw.decode())
        if not isinstance(manifest, dict) or manifest.get("public_fixture_only") is not True:
            raise ValueError("only public fixture directories are allowed")
        envelope = (path / "envelope.norito").read_bytes()
        context = (path / "context.norito").read_bytes()
        probe.validate_fixture(manifest, envelope, context)
        seats, variant = manifest["seats"], manifest["variant"]
        name = f"s{seats}-{variant}"
        role, target = ("confirmation-jury", 1000) if seats == 1000 else ("policy-jury", 500)
        if (manifest.get("body_role") != role or type(manifest.get("target_seats")) is not int
                or manifest["target_seats"] != target):
            raise ValueError(f"{name} does not match the generator jury and target")
        if (manifest.get("maximum_context") is not (seats == 1000)
                or len(context) != CONTEXT_BYTES[seats] or len(envelope) != 233_455):
            raise ValueError(f"{name} requires the exact public wire size and maximum-context marker")
        hashes = {"manifest.json": probe.digest(raw), "envelope.norito": probe.digest(envelope),
                  "context.norito": probe.digest(context)}
        if name in fixtures or hashes["envelope.norito"] in envelopes:
            raise ValueError(f"duplicate case or envelope for {name}")
        if contexts.setdefault(seats, hashes["context.norito"]) != hashes["context.norito"]:
            raise ValueError(f"context drift between paired cases for {seats} seats")
        envelopes.add(hashes["envelope.norito"])
        originals.update({path / key: value for key, value in hashes.items()})
        original = probe.cases(envelope, context, variant, manifest["alternate_network_id"])[0]
        fixtures[name] = (manifest, raw, hashes, original)
    order = FULL if len(paths) == len(FULL) else REQUIRED
    if set(fixtures) != set(order):
        raise ValueError("incomplete required fixture set")
    # The worker rejects invalid proofs generically. Verify that this is the
    # generator's precise paired control, even when manifests are reordered.
    # Only CRC64 and the separately mined nonce may also differ.
    for name in order:
        if name.endswith("-late-invalid"):
            meta, _, _, control = fixtures[name]
            honest = fixtures[f"s{meta['seats']}-valid"][3].envelope
            changed = bytearray(control.envelope)
            changed[PROOF_START + COEFFICIENT_OFFSET] ^= 1
            if (type(meta.get("mutation_offset_in_proof")) is not int
                    or meta["mutation_offset_in_proof"] != COEFFICIENT_OFFSET
                    or type(meta.get("mutation_xor_mask")) is not int
                    or meta["mutation_xor_mask"] != 1
                    or changed[:31] != honest[:31] or changed[39:408] != honest[39:408]
                    or changed[440:] != honest[440:]):
                raise ValueError(f"{name} differs from the paired coefficient control")
    return {key: fixtures[key] for key in order}


def unchanged(expected: dict[Path, str]) -> bool:
    """Reject missing, linked and modified inputs, including same-byte link substitutions."""
    try:
        return all(path.is_file() and path.resolve() == path.absolute()
                   and probe.digest(path.read_bytes()) == digest for path, digest in expected.items())
    except OSError:
        return False


def build_inputs(record: Path, build: dict, originals: dict[Path, str]) -> dict[str, bytes]:
    """Check reported Cargo feature selection and every listed local input before launch."""
    files = {}
    for name, key in (("features.json", "features_sha256"), ("source.sha256", "source_manifest_sha256")):
        path = record.with_name(name)
        data = path.read_bytes()
        if probe.digest(data) != build.get(key):
            raise ValueError(f"build record does not bind {name}")
        files[name] = data
        originals[path] = build[key]
    artifacts = probe.strict_json(files["features.json"].decode())
    if not isinstance(artifacts, list) or not all(isinstance(item, dict) for item in artifacts):
        raise ValueError("expected Cargo compiler artifact records")
    for target in FEATURE_TARGETS:
        flags = [item.get("features") for item in artifacts if item.get("target") == target]
        if flags != [["accel"] if build["mode"] == "accel" else []]:
            raise ValueError(f"missing or contradictory Cargo feature evidence for {target}")
    sources = {}
    for line in files["source.sha256"].decode().splitlines():
        digest, separator, relative = line.partition("  ")
        path = ROOT / relative
        if (not separator or not relative or Path(relative).is_absolute() or ".." in Path(relative).parts
                or Path(relative).as_posix() != relative or path in sources or path.resolve() != path):
            raise ValueError("invalid or duplicate local source path")
        sources[path] = digest
    if not all(ROOT / name in sources for name in REQUIRED_SOURCES) or not unchanged(sources):
        raise ValueError("missing or changed build inputs")
    originals.update(sources)
    return files


def progress(row: dict, samples: int) -> str:
    """Reproducible per-launch stdout, also checked when reconciling a complete run."""
    return f"{row['fixture']} {row['sample']}/{samples}  {row.get('cold_verification_ns', 'FAIL')}"


def campaign(args: argparse.Namespace) -> dict:
    """Retain every invocation and include the first launch in the decision."""
    # The build driver also imports this module for the cold case definitions.
    if __package__:
        from .prepare_parliament_ballot_workers import wait_for_idle
    else:
        from prepare_parliament_ballot_workers import wait_for_idle

    record = args.build_record.read_bytes()
    build = probe.strict_json(record.decode())
    binary = args.worker.read_bytes()
    if (not isinstance(build, dict) or not binary or build.get("worker_sha256") != probe.digest(binary)
            or build.get("mode") not in ("accel", "portable")
            or build.get("profile") != "release" or build.get("qualification") is not False):
        raise ValueError("build record and unqualified release worker must agree")
    originals = {args.worker: build["worker_sha256"], args.build_record: probe.digest(record)}
    inputs = build_inputs(args.build_record, build, originals)
    fixtures = load_fixtures(args.fixture, originals)
    if not unchanged(originals):
        raise ValueError("missing, linked or changed cold campaign input")
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    root = args.output.resolve()
    worker = root / "canonical_resource_probe"
    worker.write_bytes(binary)
    worker.chmod(0o500)
    (root / "build-record.json").write_bytes(record)
    retained = {worker: build["worker_sha256"], root / "build-record.json": probe.digest(record)}
    for name, content in inputs.items():
        (root / name).write_bytes(content)
        retained[root / name] = probe.digest(content)
    for script in (Path(__file__), Path(probe.__file__), Path(probe.supervisor.__file__)):
        content = script.read_bytes()
        copy = root / script.name
        copy.write_bytes(content)
        retained[copy] = originals[script] = probe.digest(content)
    for name, (_, raw, hashes, _) in fixtures.items():
        (root / name).mkdir()
        manifest_path = root / name / "manifest.json"
        manifest_path.write_bytes(raw)
        retained[manifest_path] = hashes["manifest.json"]
    rows = []
    for sample in range(1, args.samples + 1):
        for name, (manifest, _, hashes, original) in fixtures.items():
            # A build can begin between rounds or even between adjacent fixtures.
            # Check again before validating inputs and entering the supervisor.
            wait_for_idle()
            location = root / name / f"sample-{sample:04d}"
            row = {"launch": len(rows) + 1, "fixture": name, "sample": sample,
                   "evidence": str(location.relative_to(root)), "pass": False}
            try:
                if not unchanged({worker: build["worker_sha256"]}):
                    raise ValueError("worker digest drift")
                probe.validate_fixture(manifest, original.envelope, original.context)
                case = replace(original, options=("--measure", "cold"))
                verdict = probe.run_case(worker, location, case, manifest, args.timeout)
                if not math.isfinite(verdict["elapsed_seconds"]) or verdict["elapsed_seconds"] <= 0:
                    raise ValueError("missing supervised interval")
                row["supervised_ns"] = math.ceil(verdict["elapsed_seconds"] * 1e9)
                if verdict["pass"] is not True:
                    raise ValueError(verdict.get("failure", "unsuccessful worker"))
                report = verdict["report"]
                row.update({"pass": True, "cold_verification_ns": report["cold_verification_ns"],
                            "arena_max_block_end": report["arena_max_block_end"]})
            except (OSError, ValueError, KeyError, TypeError) as error:
                row["failure"] = str(error)
            rows.append(row)
            # The supervisor writes each exact invocation, raw report and control page.
            # Bind those records immediately and recheck the input copies at the end.
            for path in location.glob("*"):
                if path.is_file():
                    retained[path] = hashes[path.name] if path.name in hashes else probe.digest(path.read_bytes())
            if row["pass"]:
                retained[location / "envelope.norito"] = hashes["envelope.norito"]
                retained[location / "context.norito"] = hashes["context.norito"]
            receipt = root / f"launch-{row['launch']:05d}.json"
            probe.save_json(receipt, row)
            retained[receipt] = probe.digest(receipt.read_bytes())
            print(progress(row, args.samples), flush=True)
    stable = unchanged(originals) and unchanged(retained)
    aggregate = measurements(rows)
    correct = stable and aggregate["failures"] == 0 and len(rows) == args.samples * len(fixtures)
    accelerated = build["mode"] == "accel"
    below = correct and aggregate["cold_verification_ns"]["misses"] == 0
    summary = {
        "schema": "parliament-canonical-cold-v1",
        "pass": correct and (not accelerated or below),
        "correctness_pass": correct, "all_measured_calls_below_limit": below,
        "verification_limit_exclusive_ns": LIMIT_NS, "timing_gate_applies": accelerated,
        "worker_sha256": build["worker_sha256"], "build_mode_label": build["mode"],
        "build_record_sha256": probe.digest(record), "digests_unchanged": stable,
        "source_manifest_sha256": build["source_manifest_sha256"], "features_sha256": build["features_sha256"],
        "fixture_sha256": {name: item[2] for name, item in fixtures.items()},
        "samples_per_fixture": args.samples, "full_six_case_coverage": correct and tuple(fixtures) == FULL,
        "host": {"os": platform.system(), "release": platform.release(), "machine": platform.machine()},
        "method": "Fresh process per call with no warmup or cache eviction. Worker verification and "
                  "supervised launch through exit are separate. Supervised seconds round up to ns. "
                  "Nearest-rank p95. First launch included.",
        "aggregate": aggregate,
        "measurements": {name: measurements([row for row in rows if row["fixture"] == name])
                         for name in fixtures},
        "observations": len(rows), "cases": rows,
        "validity_only": True, "protocol_effect": False, "profile_qualified": False,
        "hardware_qualified": False, "all_inputs_covered": False, "complete_workspace_certificate": False,
    }
    probe.save_json(root / "summary.json", summary)
    with (root / "SHA256SUMS").open("x") as stream:
        for path in sorted(root.rglob("*")):
            if path.is_file() and path.name != "SHA256SUMS":
                stream.write(f"{probe.digest(path.read_bytes())}  {path.relative_to(root)}\n")
    return summary


def main(argv: list[str] | None = None) -> int:
    """Run the non-qualifying diagnostic, failing closed on operational errors."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--build-record", type=Path, required=True)
    parser.add_argument("--fixture", type=Path, action="append", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--samples", type=int, required=True)
    parser.add_argument("--timeout", type=float, default=120)
    args = parser.parse_args(argv)
    if args.samples < 1 or not math.isfinite(args.timeout) or args.timeout <= 0:
        parser.error("samples and timeout must be positive and finite")
    if len(args.fixture) not in (4, 6):
        parser.error("supply four or six --fixture directories")
    try:
        result = campaign(args)
    except (OSError, ValueError) as error:
        print(f"cold campaign failed: {error}", file=sys.stderr)
        return 1
    return 0 if result["pass"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
