#!/usr/bin/env python3
"""Collect and reconcile paired cold verification observations on an idle development Mac.

Use the private directory created by prepare_parliament_ballot_workers.py.
Reconciliation requires that driver's cold stage with 31 samples. Build and
measure are independently runnable. Measurements never qualify a platform.
For --compare retain the prior timing.json in its original private directory
alongside the raw observations, worker builds, mining.json and its transcripts.
Replay never executes a prior binary. Each cohort needs its own matching
generator receipt. Comparisons require byte-identical public fixtures,
including nonces, contexts and manifests. Use single-thread mining for pairs.
The 1,426 primary calls exclude the diagnostic supervisor clock. Charged
worker calls include process launch, I/O, verification, cleanup and exit.
Paired deltas are current minus prior elapsed nanoseconds in sample order.
"""
from __future__ import annotations

import argparse
from collections import defaultdict
from dataclasses import replace
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import resource
import subprocess
import sys
import time

if __package__:
    from . import check_parliament_ballot_resource_contract as contract, prepare_parliament_ballot_workers as driver
    from .prepare_parliament_ballot_workers import ROOT, cold, ledger, probe, require
else:
    import check_parliament_ballot_resource_contract as contract
    import prepare_parliament_ballot_workers as driver
    from prepare_parliament_ballot_workers import ROOT, cold, ledger, probe, require

QUALIFY = "parliament_ballot_qualify"
CHARGED = "resource_contract"
SAMPLES = 31
CASES = {"registration": 0, "vote3": 3, "vote500": 500, "vote1000": 1000}
PHASES = ["input_setup", "prove", "test_record_encode", "cold_input_valid",
          "decode_only", "warm_valid", "cold_input_late_invalid"]
ROWS = ["candidate", "comparator"]
BUILDS = {"release-accel": "accel", "release-portable": "portable", "deploy-accel": "accel"}
MUTATIONS = (
    "empty_record", "truncated_record", "trailing_record_byte", "record_statement_length_u32_max",
    "record_proof_length_zero", "wrong_statement_tag", "wrong_statement_field_count",
    "statement_field_length_u32_max", "wrong_descriptor_digest", "trailing_statement_byte",
    "proof_counter_above_limit", "proof_grinding_bit_set", "proof_nonzero_opening_padding",
    "proof_opening_above_capacity",
)
REG = ("registration_body_above_limit", "registration_body_digest_mismatch")
VOTE = ("vote_nullifier_length_127", "vote_authorization_length_63", "vote_choice_outside_enum",
        "list_partial_entry", "list_duplicate_entry", "list_reversed_pair", "list_digest_mismatch",
        "list_size_mismatch")
CHARGED_CASES = ("valid", "late_invalid_coefficient")
HEAP_COUNTERS = ("live_at_entry_bytes", "total_peak_live_bytes", "incremental_peak_bytes",
                 "allocation_calls", "allocated_bytes")
SCHEDULING = {"user_ns", "system_ns", "minor_faults", "major_faults", "voluntary_switches", "involuntary_switches"}
encoded = ledger.counts.canonical


def read(path: Path) -> dict:
    return probe.strict_json(ledger.evidence_member(path).read_text())


def hash_file(path: Path) -> str:
    return probe.digest(ledger.evidence_member(path).read_bytes())


def run_plan():
    """One release series, three deployment repeats, mode parity and malformed controls."""
    yield "release-accel", "release-accel", ROWS, False
    for repeat in range(1, 4):
        yield f"deploy-{repeat}", "deploy-accel", ["candidate"], False
    yield "release-portable", "release-portable", ROWS, False
    for mode in ledger.MODES:
        yield f"malformed-{mode}", f"release-{mode}", ROWS, True


def build_plan():
    """The standalone executables share the same three serial Cargo invocations."""
    for label, mode in BUILDS.items():
        profile = label.partition("-")[0]
        names = [QUALIFY, CHARGED] if profile == "release" else [QUALIFY]
        command = ["cargo", "build", "--jobs", "1", "--locked", "--profile", profile, "-p", driver.PROOF,
                   "--features", "diagnostics,accel" if mode == "accel" else "diagnostics",
                   "--message-format", "json", *(part for name in names for part in ("--example", name))]
        yield label, mode, profile, names, command


def build_logs(root: Path, compiler: str) -> dict:
    """Check the retained build environment and tool versions without rerunning either tool."""
    commands = {name: ledger.build_commands("accel")[name] for name in ("rustc", "cargo")}
    commands.update({f"build-{label}": command for label, _, _, _, command in build_plan()})
    env = ledger.build_environment(root, read(root / "rustc.command.json")["env"])
    hashes = {}
    for label, argv in commands.items():
        require(read(root / f"{label}.command.json") == {"argv": argv, "cwd": str(ROOT), "env": env}
                and (root / f"{label}.exit").read_bytes() == b"0\n",
                f"{label}: command, build environment or exit changed")
        for suffix in ("command.json", "exit", "err", "out"):
            path = root / f"{label}.{suffix}"
            hashes[path.name] = hash_file(path)
    require((root / "rustc.out").read_text() == compiler, "compiler identity changed")
    ledger.checked_compiler(ROOT, compiler, (root / "cargo.out").read_text())
    return hashes


def standalone_artifacts(root: Path, label: str, mode: str, profile: str, names: list[str],
                         compiled: dict[str, str]) -> dict[str, Path]:
    """Derive each executable and provider again from the retained Cargo stream."""
    output = ledger.evidence_member(root / f"build-{label}.out", nonempty=True)
    records = [probe.strict_json(line) for line in output.read_text().splitlines()]
    require(records and all(isinstance(row, dict) for row in records)
            and all(row.get("reason") in ("compiler-artifact", "compiler-message", "build-script-executed")
                    for row in records[:-1])
            and records[-1].get("reason") == "build-finished" and records[-1].get("success") is True,
            f"{label}: unfinished or ambiguous build")
    flags = ["accel"] if mode == "accel" else []
    expected = {name: [*flags, "default", "diagnostics"] for name in [*names, driver.PROOF]}
    expected["iroha_zkp_vole"] = flags
    expected["aes"] = ["hardware", "zeroize"] if mode == "accel" else ["zeroize"]
    binaries, seen = {}, set()
    for row in records:
        if row["reason"] != "compiler-artifact":
            continue
        path = Path(row["manifest_path"])
        if path.is_relative_to(ROOT):
            require(path.relative_to(ROOT).as_posix() in compiled and path.name == "Cargo.toml"
                    and row["package_id"].partition("#")[0] == "path+" + path.parent.as_uri(),
                    f"{label}: unrecorded local dependency {path}")
        else:
            require(path.is_absolute() and row["package_id"].startswith("registry+"),
                    f"{label}: unrecorded external dependency {path}")
        target = row["target"]
        name = target["name"]
        if name not in expected:
            continue
        package = driver.PROOF if name in names else name
        folder = ROOT / ("vendor/aes" if package == "aes" else f"crates/{package}")
        require(name not in seen and row["features"] == expected[name] and path == folder / "Cargo.toml",
                f"{label}: duplicate or wrong provider or features for {name}")
        seen.add(name)
        if name in names:
            options = row["profile"]
            binary = root / "target" / profile / "examples" / name
            require(options["opt_level"] == "3" and options["debug_assertions"] is False
                    and options["overflow_checks"] is False and options["test"] is False
                    and target["kind"] == ["example"] and target["src_path"] == str(folder / "examples" / (name + ".rs"))
                    and row["executable"] == str(binary) and row["fresh"] is False,
                    f"{label}: unexpected profile or stale executable for {name}")
            binaries[name] = binary
    require(seen == expected.keys(), f"{label}: missing targets {sorted(expected.keys() - seen)}")
    return binaries


def build(root: Path) -> None:
    """Compile the proof diagnostics and the standalone reservation workers serially."""
    root.mkdir(mode=0o700)
    compiler = driver.compiler_identity(root)
    sources = contract.source_inventory(ROOT)
    probe.save_json(root / "sources.json", sources)
    compiled = {name: sha for name, sha in sources.items() if not name.startswith(
        (str(contract.FIXTURES) + "/", "specs/", "scripts/check_", "scripts/tests/"))}
    binaries, hashes = {}, {}
    for label, mode, profile, names, command in build_plan():
        driver.run(root / f"build-{label}", command)
        for name, binary in standalone_artifacts(root, label, mode, profile, names, compiled).items():
            require(binary.resolve() == binary and binary.is_file() and binary.stat().st_size > 0,
                    f"{label}: invalid Cargo output {binary}")
            copy = root / f"{label}-{name}"
            with copy.open("xb") as stream:
                stream.write(binary.read_bytes())
            copy.chmod(0o500)
            hashes[copy.name] = hash_file(copy)
            if name == CHARGED:
                features = (["accel"] if mode == "accel" else []) + ["default", "diagnostics"]
                binaries[mode] = {"sha256": hashes[copy.name], "features": features}
        require(sources == contract.source_inventory(ROOT), "standalone source changed during compilation")
    hashes.update(build_logs(root, compiler))
    receipt = {"compiler": compiler, "started_source_sha256": compiled, "source_changes": {},
               "source_id": hash_file(root / "sources.json"), "artifacts": hashes, "binaries": binaries,
               "build_passed": True, "failure": None, "qualification": False}
    contract.validate_build_provenance(receipt, sources, {mode: row["sha256"] for mode, row in binaries.items()})
    probe.save_json(root / "build.json", receipt)


def bound(root: Path, *, historical: bool = False) -> str:
    """Recheck both modes and all retained build outputs before running or reporting."""
    receipt = read(root / "build.json")
    sources = read(root / "sources.json")
    require((historical or sources == contract.source_inventory(ROOT)) and receipt["qualification"] is False
            and receipt["source_id"] == hash_file(root / "sources.json"),
            "standalone source changed")
    contract.validate_build_provenance(receipt, sources,
        {mode: hash_file(root / f"release-{mode}-{CHARGED}") for mode in ledger.MODES})
    hashes = build_logs(root, receipt["compiler"])
    for label, mode, _, names, _ in build_plan():
        for name in names:
            path = root / f"{label}-{name}"
            hashes[path.name] = hash_file(path)
            if name == CHARGED:
                features = (["accel"] if mode == "accel" else []) + ["default", "diagnostics"]
                require(receipt["binaries"][mode]["features"] == features, f"{mode}: wrong worker features")
    require(hashes == receipt["artifacts"], "standalone build artifact or transcript changed")
    images = set()
    for label, mode, profile, names, _ in build_plan():
        targets = standalone_artifacts(root, label, mode, profile, names, receipt["started_source_sha256"])
        for name in targets:
            sha = hashes[f"{label}-{name}"]
            require(sha not in images and sha != probe.digest(b""), f"{label}: duplicate or empty standalone image")
            images.add(sha)
    return receipt["source_id"]


def charged_cases():
    cases = [c for c in contract.cases(ROOT) if c["row"] == "candidate" and c["case"] in CHARGED_CASES]
    require([(c["seats"], c["case"]) for c in cases] ==
            [(seats, name) for seats in CASES.values() for name in CHARGED_CASES],
            "incomplete or reordered charged cohort")
    return cases


def charged(root: Path, mode: str) -> None:
    """Keep launch, retrieval, preparation, verification, cleanup and exit inside the clock."""
    binary = root / f"release-{mode}-{CHARGED}"
    record = root / f"{mode}.record"
    cases = charged_cases()
    with (root / f"charged-{mode}.jsonl").open("x") as stream:
        for index in range(SAMPLES):
            for case in cases:
                driver.wait_for_idle()
                record.write_bytes(case["input"])
                command = [str(binary), case["row"], case["role"], str(record), *case["flags"]]
                before = resource.getrusage(resource.RUSAGE_CHILDREN)
                start = time.perf_counter_ns()
                child = subprocess.Popen(command, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env={})
                launched = time.perf_counter_ns() - start
                stdout, stderr = child.communicate()
                elapsed = time.perf_counter_ns() - start
                after = resource.getrusage(resource.RUSAGE_CHILDREN)
                row = {"command": command, "cwd": str(ROOT), "env": {}, "sample": index,
                       "fixture": case["fixture"], "case": case["case"],
                       "input_sha256": hash_file(record), "elapsed_ns": elapsed, "popen_ns": launched,
                       "exit": child.returncode, "stdout_hex": stdout.hex(), "stderr_hex": stderr.hex(),
                       "user_ns": round((after.ru_utime - before.ru_utime) * 1e9),
                       "system_ns": round((after.ru_stime - before.ru_stime) * 1e9),
                       "minor_faults": after.ru_minflt - before.ru_minflt, "major_faults": after.ru_majflt - before.ru_majflt,
                       "voluntary_switches": after.ru_nvcsw - before.ru_nvcsw,
                       "involuntary_switches": after.ru_nivcsw - before.ru_nivcsw}
                print(json.dumps(row, sort_keys=True), file=stream, flush=True)
        os.fsync(stream.fileno())


def commands_for(root: Path, source: str) -> dict:
    """Share the exact standalone commands between capture and offline replay."""
    commands = {"reservation": [*driver.PYTHON, "scripts/check_parliament_ballot_resource_contract.py",
        "--build-receipt", root / "build.json", "--output-dir", root / "campaign",
        *(arg for mode in ledger.MODES for arg in (f"--{mode}", root / f"release-{mode}-{CHARGED}"))]}
    for label, build_label, rows, malformed in run_plan():
        commands[label] = [root / f"{build_label}-{QUALIFY}", *(["malformed"] if malformed else []),
                           "--samples", SAMPLES, "--row", "all" if rows == ROWS else "candidate", "--case", "all",
                           "--source-id", source, "--run-id", label]
    return {name: list(map(str, command)) for name, command in commands.items()}


def raw_members(label: str) -> list[str]:
    """Bind every process record and its separately written reservation journal at capture time."""
    files = [f"{label}.{suffix}" for suffix in ("command.json", "exit", "out", "err")]
    if label == "reservation":
        files.extend(["campaign/report.json", "campaign/cases.jsonl"])
    return files


def measure(root: Path) -> None:
    """Retain all complete runs and controls even if another process exits unsuccessfully."""
    source = bound(root)
    probe.save_json(root / "host.json", {"machine": platform.machine(), "os": platform.system(),
                    "release": platform.release(), "initial_load": os.getloadavg(), "samples": SAMPLES})
    failed, captured = [], {"host.json": hash_file(root / "host.json")}
    for label, command in commands_for(root, source).items():
        try:
            driver.wait_for_idle()
            driver.run(root / label, command)
            captured.update({name: hash_file(root / name) for name in raw_members(label)})
        except subprocess.CalledProcessError:
            failed.append(label)
    for mode in ledger.MODES:
        charged(root, mode)
        name = f"charged-{mode}.jsonl"
        captured[name] = hash_file(root / name)
    probe.save_json(root / "captured.json", captured)
    require(source == bound(root), "build identity changed during measurement")
    require(not failed, f"failed standalone runs: {failed}")


def phase_metric(metric: dict) -> int:
    """Check the wall-clock observation separately from optional scheduling counters."""
    usage = metric["scheduling"]
    require(isinstance(usage, dict) and SCHEDULING <= usage.keys() <= SCHEDULING | {"runnable_ns", "cycles", "instructions"}
            and all(type(n) is int and n >= 0 for n in usage.values()),
            "invalid scheduling counters")
    elapsed = metric["elapsed_ns"]
    require(type(elapsed) is int and elapsed > 0, "missing elapsed_ns")
    return elapsed


def scheduling(metric: dict) -> dict:
    """Keep signed counter differences. Runnable time can lag the CPU readings."""
    elapsed = phase_metric(metric)
    usage = metric["scheduling"]
    cpu = usage["user_ns"] + usage["system_ns"]
    result = {**usage, "elapsed_ns": elapsed, "cpu_ns": cpu, "elapsed_minus_cpu_ns": elapsed - cpu}
    if "runnable_ns" in usage:
        result["runnable_minus_cpu_ns"] = usage["runnable_ns"] - cpu
    return result


def nearest_rank(values: list[int]) -> dict:
    """Match the Rust distributions, including lower median at even sample counts."""
    ordered = sorted(values)
    n = len(ordered)
    return {"count": n, "min": ordered[0], "max": ordered[-1],
            "median": ordered[(n - 1) // 2], "p95": ordered[(95 * n - 1) // 100]}


def phase_summary(name: str, metrics: list[dict]) -> dict:
    """Reconstruct each Rust summary from the recorded observations."""
    for metric in metrics:
        require(all(type(metric[key]) is int and metric[key] >= 0 for key in (*HEAP_COUNTERS, "live_at_exit_bytes"))
                and metric["total_peak_live_bytes"] >= metric["live_at_exit_bytes"]
                and metric["total_peak_live_bytes"] - metric["live_at_entry_bytes"] == metric["incremental_peak_bytes"],
                f"{name}: inconsistent live heap counters")
    return {"name": name, **{key: nearest_rank([item[key] for item in metrics])
                              for key in ("elapsed_ns", *HEAP_COUNTERS)}}


def mutant_bytes(mutation: str, width: int) -> int:
    """Apply the standalone test codec's length changes to a full canonical record."""
    if mutation == "empty_record":
        return 0
    if mutation in ("truncated_record", "vote_nullifier_length_127", "vote_authorization_length_63", "list_partial_entry"):
        return width - 1
    if mutation in ("trailing_record_byte", "trailing_statement_byte", "registration_body_above_limit"):
        return width + 1
    return width


def malformed_diagnostic(mutation: str, seats: int, proof_size: int) -> str:
    """Match the test codec's Display errors and the proof preflight's Debug errors."""
    fields = 10 if seats else 11
    truncated = "the test bytes are truncated"
    order = "list entry 1 is not strictly greater than the entry before it"
    return {
        "empty_record": truncated, "truncated_record": truncated, "trailing_record_byte": "1 trailing bytes",
        "record_statement_length_u32_max": truncated,
        "record_proof_length_zero": f"the proof of the record must be {proof_size} bytes long, got 0",
        "wrong_statement_tag": "the test statement does not carry the expected tag",
        "wrong_statement_field_count": f"the test statement must have {fields} fields, got {fields ^ 1}",
        "statement_field_length_u32_max": truncated,
        "wrong_descriptor_digest": "the descriptor digest is not that of the row",
        "trailing_statement_byte": "1 trailing bytes",
        "proof_counter_above_limit": "Codec(CounterOutOfRange { counter: 1048576, last: 1048575 })",
        "proof_grinding_bit_set": "Codec(Challenge(GrindingBitsSet))",
        "proof_nonzero_opening_padding": "Codec(NonZeroPadding { field: Decommitment })",
        "registration_body_above_limit": "an opaque input of 4097 bytes exceeds its bound of 4096 bytes",
        "registration_body_digest_mismatch": "B is not the digest of the body context",
        "vote_nullifier_length_127": "a fixed-size value must be 128 bytes long, got 127",
        "vote_authorization_length_63": "a fixed-size value must be 64 bytes long, got 63",
        "vote_choice_outside_enum": "the vote byte must be 0, 1 or 2, got 255",
        "list_partial_entry": f"{128 * seats - 1} bytes are not a whole number of 128-byte entries",
        "list_duplicate_entry": order, "list_reversed_pair": order,
        "list_digest_mismatch": "R is not the digest of the list",
        "list_size_mismatch": (f"the statement declares S = {999 if seats == 1000 else seats + 1} "
                               f"and carries {seats} list entries"),
    }[mutation]


def standalone(path: Path, plan: tuple, source: str, identities: dict, timings: dict,
               profiles: dict | None = None) -> None:
    """Require the full ordered stream. Pair proofs, retries, outcomes and exact malformed inputs."""
    label, build_label, rows, malformed = plan
    entries = iter(probe.strict_json(line) for line in path.read_text().splitlines())
    header = next(entries)
    schema = "malformed" if malformed else "resource"
    require(header["kind"] == "run_header" and header["run_id"] == label and header["source_id"] == source
            and header["target_arch"] == "aarch64" and header["target_os"] == "macos"
            and header["schema"] == f"parliament-ballot-{schema}-observations-b6-v1"
            and header["accel_feature"] is (BUILDS[build_label] == "accel")
            and all(header[key] is False for key in ("debug_assertions", "profile_qualified", "hardware_qualification",
                                                    "production_norito_mapping"))
            and type(header["samples_per_case"]) is int and header["samples_per_case"] == SAMPLES
            and header["cases"] == list(CASES) and header["rows"] == rows
            and (header["body_context_bytes"], header["registration_opaque_field_count"],
                 header["registration_opaque_field_bytes"]) == (4096, 6, 256), f"{label}: header mismatch")
    seen = set()
    for row in rows:
        for case, seats in CASES.items():
            size = sum(ledger.model.proof_layout(row, "vote" if seats else "registration").values())
            widths = ledger.model.encoding_inventory(seats or 3)
            statement = widths["vote_test_statement" if seats else "registration_test_statement_max"]
            record_bytes = statement + size + 8
            key = f"{row}/{case}"
            for mutation in MUTATIONS + (VOTE if seats else REG) if malformed else [None]:
                metrics, retries = defaultdict(list), []
                for index in range(SAMPLES):
                    item = next(entries)
                    require(item["row"] == row and item["case"] == case and item["sample_index"] == index
                            and type(item["sample_index"]) is int, f"{label}: wrong sample position")
                    if malformed:
                        expected = "verification_rejected" if mutation.startswith("proof_") else "decode_rejected"
                        digest = item["record_shake256_32"]
                        width = mutant_bytes(mutation, record_bytes)
                        require(item["kind"] == "malformed_sample" and item["mutation"] == mutation and
                                item["outcome"] == expected and re.fullmatch("[0-9a-f]{64}", digest)
                                and type(item["record_bytes"]) is int and item["record_bytes"] == width
                                and (digest == hashlib.shake_256(b"").hexdigest(32) if width == 0
                                     else index != 0 or digest not in seen),
                                f"{label}: missing or misclassified mutation {mutation}")
                        seen.add(digest)
                        identity = [digest, width, expected]
                        position = f"{key}/{mutation}"
                        times = [(position, item["metric"])]
                    else:
                        retry, proof = item["retry_counter"], item["proof_shake256_32"]
                        diagnostic = ("ProofError::ChallengeMismatch (untimed, this sample)" if index == 0 else
                                      "not rerun; mutation classified on sample 0")
                        require(item["kind"] == "sample" and item["seats"] == seats and item["proof_bytes"] == size
                                and all(type(item[field]) is int for field in ("seats", "proof_bytes", "statement_bytes",
                                                                              "test_record_bytes", "challenge_attempts"))
                                and item["statement_bytes"] == statement and item["test_record_bytes"] == record_bytes
                                and item["honest_result"] == "Ok(())" and item["late_invalid_result"] == "VerifyError::Rejected"
                                and item["late_invalid_backend_diagnostic"] == diagnostic
                                and type(retry) is int and 0 <= retry < 1 << 20 and item["challenge_attempts"] == retry + 1
                                and re.fullmatch("[0-9a-f]{64}", proof) and proof not in seen
                                and [phase["name"] for phase in item["phases"]] == PHASES, f"{label}: incomplete proof sample")
                        seen.add(proof)
                        retries.append(retry)
                        identity = {k: v for k, v in item.items() if k != "phases"}
                        position = f"{key}/{index}"
                        times = [(f"{key}/{phase['name']}", phase["metric"]) for phase in item["phases"]]
                    require(encoded(identities.setdefault(position, identity)) == encoded(identity),
                            f"{label}: unpaired {position}")
                    for name, metric in times:
                        sample = scheduling(metric)
                        metrics[name.rsplit("/", 1)[1]].append(metric)
                        series = f"{label}/{name}"
                        timings[series].append(sample["elapsed_ns"])
                        if profiles is not None:
                            profiles.setdefault(series, []).append(sample)
                summary = next(entries)
                if malformed:
                    diagnostic = summary["diagnostic"]
                    # The opening-overflow preflight searches for a concrete oversized opening.
                    # Both modes must independently report this row's threshold and agree on the size.
                    if mutation == "proof_opening_above_capacity":
                        match = re.fullmatch(r"Codec\(Challenge\(OpeningTooLarge \{ nodes: ([1-9]\d*), "
                                             r"t_open: ([1-9]\d*) \}\)\)", diagnostic)
                        require(match and ledger.model.ROWS[row][2] == int(match[2]) < int(match[1]),
                                f"{label}: wrong opening overflow diagnostic")
                    else:
                        require(diagnostic == malformed_diagnostic(mutation, seats, size),
                                f"{label}: wrong refusal diagnostic for {mutation}")
                    require(identities.setdefault(f"{position}/diagnostic", diagnostic) == diagnostic,
                            f"{label}: unpaired rejection diagnostic")
                    expected = {"kind": "malformed_summary", "row": row, "case": case,
                                "mutation": mutation, "diagnostic": diagnostic,
                                "metrics": phase_summary(mutation, metrics[mutation])}
                else:
                    expected = {"kind": "case_summary", "row": row, "case": case, "samples_completed": SAMPLES,
                                "retry_counter": nearest_rank(retries),
                                "challenge_attempts": nearest_rank([n + 1 for n in retries]),
                                "phases": [phase_summary(name, metrics[name]) for name in PHASES]}
                require(encoded(summary) == encoded(expected), f"{label}: inconsistent summary for {key}")
    require(encoded(next(entries)) == encoded({"kind": "run_complete", "profile_qualified": False}) and not list(entries),
            f"{label}: missing final marker or extra results")


def worker_identity(case: dict, mode: str, code: int, stdout: str, identities: dict) -> dict:
    """Pair the exact resource-worker input and debit across reservation and timed runs."""
    report = probe.strict_json(stdout)
    contract.validate_observation(case, code, report, mode)
    stage = {"valid": "complete", "late_invalid_coefficient": "proof", "arena_exhaustion": None,
             "fifo_input": "not_regular_file"}.get(case["case"], "reserve" if code == 2 else "codec")
    require(type(code) is int and type(report["charged_units"]) is int and type(report["charged_bytes"]) is int
            and report["arena_enforced"] is True and report.get("verifier_stage") == stage,
            f"{mode}: wrong charged verdict")
    key = f"charged/{case['fixture']}/{case['case']}"
    identity = [probe.digest(case["input"]), report["outcome"], stage, report["charged_units"], report["charged_bytes"]]
    require(identities.setdefault(key, identity) == identity, f"unpaired {key}")
    return report


def reservations(root: Path, identities: dict) -> None:
    """Replay both feature modes of every raw reservation control, including rejected admissions."""
    journal = root / "campaign/cases.jsonl"
    cases = list(contract.cases(ROOT))
    binaries = {mode: root / f"release-{mode}-{CHARGED}" for mode in ("portable", "accel")}
    expected = {"status": "diagnostic_complete", "failure": None, "source_changes": {}, "binary_changes": [],
                "binaries_sha256": {mode: hash_file(path) for mode, path in binaries.items()},
                "build_receipt_sha256": hash_file(root / "build.json"), "build_snapshot_matched": True,
                "observations": 2 * len(cases), "feature_mode_pairs": len(cases),
                "records_sha256": hash_file(journal), "reservation_campaign_passed": True,
                "complete_workspace_certificate": False, "physical_cost_calibrated": False, "profile_qualified": False}
    require(encoded(read(root / "reservation.out")) == encoded(expected)
            and encoded(read(root / "campaign/report.json")) ==
            encoded({**expected, "source_sha256": read(root / "sources.json")}), "standalone reservation controls failed")
    pairs = ((case, mode) for case in cases for mode in binaries)
    folder = None
    for line, (case, mode) in zip(journal.read_text().splitlines(), pairs, strict=True):
        row = probe.strict_json(line)
        if folder is None:
            folder = Path(row["command"][3]).parent
            require(folder.is_absolute() and folder.name.startswith("parliament-resource-inputs-"),
                    "unexpected temporary input directory")
        path = folder / ("record.fifo" if case.get("fifo") else "record.bin")
        if case.get("long_path"):
            path = folder.joinpath(*(["x" * 64] * 7), "record.bin")
        command = [str(binaries[mode]), case["row"], case["role"], str(path), *case["flags"]]
        worker = worker_identity(case, mode, row["exit"], row["stdout"], identities)
        expected_row = {key: value for key, value in case.items() if key != "input"}
        expected_row.update(command=command, mode=mode, input_bytes=len(case["input"]),
                            input_sha256=probe.digest(case["input"]), exit=case["expected_exit"],
                            stdout=row["stdout"], stderr="", worker=worker, check_passed=True)
        require(encoded(row) == encoded(expected_row), "reservation journal differs from worker or input")


def charged_series(path: Path, mode: str, identities: dict, timings: dict, profiles: dict | None = None) -> None:
    """Reconstruct the input of every timed process launch and recheck the exact debit."""
    cases = charged_cases()
    expected = ((index, case) for index in range(SAMPLES) for case in cases)
    for line, (index, case) in zip(path.read_text().splitlines(), expected, strict=True):
        record = probe.strict_json(line)
        command = [str(path.parent / f"release-{mode}-{CHARGED}"), case["row"], case["role"],
                   str(path.parent / f"{mode}.record"), *case["flags"]]
        require(type(record["sample"]) is int and record["sample"] == index
                and record["case"] == case["case"] and record["fixture"] == case["fixture"]
                and record["input_sha256"] == probe.digest(case["input"]) and record["stderr_hex"] == ""
                and record["command"] == command and record["cwd"] == str(ROOT) and record["env"] == {}
                and all(type(record[k]) is int and record[k] >= 0 for k in (
                    "popen_ns", "elapsed_ns", "user_ns", "system_ns", "minor_faults", "major_faults",
                    "voluntary_switches", "involuntary_switches"))
                and 0 < record["popen_ns"] <= record["elapsed_ns"],
                f"{mode}: charged launch differs")
        worker_identity(case, mode, record["exit"], bytes.fromhex(record["stdout_hex"]).decode(), identities)
        name = f"{mode}/charged/{case['fixture']}/{case['case']}"
        timings[name].append(record["elapsed_ns"])
        if profiles is not None:
            usage = {key: record[key] for key in SCHEDULING}
            profile = scheduling({"elapsed_ns": record["elapsed_ns"], "scheduling": usage})
            # Popen can overlap child execution. It is a subinterval of the total,
            # never a separately deductible launch cost.
            profiles.setdefault(name, []).append({**profile, "popen_ns": record["popen_ns"]})


def canonical(workers: Path, mode: str, identities: dict, timings: dict) -> None:
    """Replay the cold runner's raw reports, including first launches and every miss."""
    root = workers / mode / "cold"
    ledger.checked_manifest(ledger.evidence_member(root / "SHA256SUMS").read_bytes(), root, exhaustive=True)
    for name in (driver.WORKER, "build-record.json", "features.json", "source.sha256"):
        require(hash_file(root / name) == hash_file(root.parent / name), f"{mode}: stale cold build")
    summary = read(root / "summary.json")
    require(summary["correctness_pass"] is True and summary["full_six_case_coverage"] is True and
            summary["samples_per_fixture"] == SAMPLES and summary["build_mode_label"] == mode and
            summary["observations"] == len(summary["cases"]) and summary["profile_qualified"] is False and
            summary["worker_sha256"] == hash_file(root / driver.WORKER), f"{mode}: incomplete cold campaign")
    inputs = {}
    fixtures = cold.load_fixtures([workers / "fixtures" / name for name in cold.FULL], inputs)
    require(read(workers / "fixtures.json") == {str(path.relative_to(workers)): sha for path, sha in inputs.items()},
            "canonical inputs differ from the mined fixture manifest")
    require(summary["schema"] == "parliament-canonical-cold-v1" and summary["digests_unchanged"] is True
            and summary["verification_limit_exclusive_ns"] == cold.LIMIT_NS
            and summary["timing_gate_applies"] is (mode == "accel")
            and summary["fixture_sha256"] == {name: item[2] for name, item in fixtures.items()}
            and all(summary[field] == hash_file(root / file) for field, file in (
                ("source_manifest_sha256", "source.sha256"), ("features_sha256", "features.json"),
                ("build_record_sha256", "build-record.json")))
            and all(summary[field] is False for field in ("hardware_qualified", "protocol_effect",
                    "all_inputs_covered", "complete_workspace_certificate")) and summary["validity_only"] is True,
            f"{mode}: inconsistent cold provenance or scope")
    expected = ((i, name) for i in range(1, SAMPLES + 1) for name in fixtures)
    for launch, ((index, name), row) in enumerate(zip(expected, summary["cases"], strict=True), 1):
        folder = root / name / f"sample-{index:04d}"
        manifest, _, hashes, original = fixtures[name]
        invocation = read(folder / "invocation.json")
        command = [str(root / driver.WORKER), str(folder / "envelope.norito"), str(folder / "context.norito"),
                   "--network", manifest["network_id"], "--body", manifest["body_instance_id"], "--measure", "cold"]
        expected_invocation = {"command": command, "input_lengths": list(original.lengths),
                               "expected_exit": original.code, "expected_outcome": original.outcome,
                               "expected_stage": original.stage}
        require(encoded(invocation) == encoded(expected_invocation)
                and not (folder / "journal.bin").exists(), "instrumented or mismatched cold call")
        require(row["pass"] is True and (row["sample"], row["fixture"], row["launch"]) == (index, name, launch)
                and type(row["launch"]) is type(row["sample"]) is int
                and row["evidence"] == str(folder.relative_to(root))
                and (folder.parent / "manifest.json").read_bytes() == fixtures[name][1]
                and encoded(row) == encoded(read(root / f"launch-{launch:05d}.json")) and
                (folder / "envelope.norito").read_bytes() == original.envelope and
                (folder / "context.norito").read_bytes() == original.context, f"wrong cold input {name}/{index}")
        raw = read(folder / "raw.json")
        result = ledger.worker_shapes.replay_child(raw, original)
        require(result.stdout == (folder / "stdout.txt").read_text()
                and result.stderr == (folder / "stderr.txt").read_text(), "changed supervisor output")
        report = probe.validate(replace(original, options=("--measure", "cold")), result)
        saved = read(folder / "result.json")
        require(encoded(report) == encoded(saved["report"])
                and saved["pass"] is True and saved["case"] == original.name
                and type(saved["returncode"]) is int and saved["returncode"] == original.code
                and type(row["arena_max_block_end"]) is int and type(saved["elapsed_seconds"]) is float
                and row["arena_max_block_end"] == report["arena_max_block_end"] and row["cold_verification_ns"] ==
                report["cold_verification_ns"] <= row["supervised_ns"] == math.ceil(saved["elapsed_seconds"] * 1e9),
                f"wrong cold observation {name}/{index}")
        identity = [hashes, manifest["network_id"], manifest["body_instance_id"], report["outcome"],
                    report["verifier_stage"], report["charged_units"], report["charged_bytes"]]
        require(identities.setdefault(name, identity) == identity, f"unpaired canonical {name}")
        timings[f"{mode}/canonical/{name}"].append(row["cold_verification_ns"])
        timings[f"{mode}/supervised/{name}"].append(row["supervised_ns"])
    aggregate = cold.measurements(summary["cases"])
    below = aggregate["cold_verification_ns"]["misses"] == 0
    per_case = {name: cold.measurements([row for row in summary["cases"] if row["fixture"] == name])
                for name in fixtures}
    require(encoded(summary["aggregate"]) == encoded(aggregate) and encoded(summary["measurements"]) == encoded(per_case)
            and summary["all_measured_calls_below_limit"] is below
            and summary["pass"] is (mode != "accel" or below), "canonical aggregate or verdict differs")


def summarize(timings: dict) -> dict:
    """Keep the primary series separate from portable, malformed and launch diagnostics."""
    groups, misses, primary, scopes = {}, [], [], defaultdict(list)
    for key, values in timings.items():
        require(len(values) == SAMPLES and all(type(ns) is int and ns > 0 for ns in values),
                f"incomplete or invalid series {key}")
        category, scope, *case = key.split("/")
        selected = (category == "accel" and scope in ("charged", "canonical") or
                    (category == "release-accel" or category.startswith("deploy-")) and
                    scope == "candidate" and case[-1].startswith("cold_input_"))
        groups[key] = {**cold.distribution(values), "primary": selected}
        if selected:
            primary.extend(values)
            boundary = scope if category == "accel" else category.partition("-")[0]
            scopes[boundary].extend(values)
        if scope in ("canonical", "charged", "supervised") or case[-1].startswith("cold_input_") or category.startswith("malformed"):
            misses.extend({"series": key, "index": i, "elapsed_ns": ns, "primary": selected}
                          for i, ns in enumerate(values) if ns >= cold.LIMIT_NS)
    require(primary, "no primary samples")
    accelerated = not any(row["primary"] or row["series"].startswith("malformed-accel/candidate/")
                          for row in misses)
    # The primary cohort is fixed for comparison with earlier runs. Include
    # portable verification and all malformed candidate controls in the verdict.
    # The supervised outer clock is reported separately. The charged worker
    # series already includes process creation and exit.
    portable_scopes = ("portable/charged/", "portable/canonical/", "release-portable/candidate/",
                       "malformed-portable/candidate/")
    portable = any(key.startswith(portable_scopes) for key in timings) and not any(
        row["series"].startswith(portable_scopes) for row in misses)
    return {"series": groups, "misses": misses, "primary": cold.distribution(primary),
            "primary_by_scope": {key: cold.distribution(values) for key, values in scopes.items()},
            "primary_below_limit": max(primary) < cold.LIMIT_NS, "profile_qualified": False,
            "accelerated_candidate_below_limit": accelerated,
            "portable_candidate_below_limit": portable,
            "candidate_below_limit": accelerated and portable,
            "limit_exclusive_ns": cold.LIMIT_NS}


def check_series(timings: dict, profiles: dict) -> None:
    """Refuse partial coverage even when every supplied series separately meets its target."""
    standalone_keys = {
        f"{label}/{row}/{case}/{name}"
        for label, _, rows, malformed in run_plan() for row in rows for case, seats in CASES.items()
        for name in (MUTATIONS + (VOTE if seats else REG) if malformed else PHASES)
    }
    canonical_keys = {f"{mode}/{scope}/{case}" for mode in ledger.MODES
                      for scope in ("canonical", "supervised") for case in cold.FULL}
    charged_keys = {f"{mode}/charged/{case['fixture']}/{case['case']}"
                    for mode in ledger.MODES for case in charged_cases()}
    require(timings.keys() == standalone_keys | canonical_keys | charged_keys
            and profiles.keys() == standalone_keys
            and all([sample["elapsed_ns"] for sample in rows] == timings[name] for name, rows in profiles.items()),
            "incomplete timing or scheduling coverage")


def matched_sources(root: Path) -> None:
    """Check the standalone and canonical builds within one cohort, including a prior baseline."""
    standalone_sources = read(root / "sources.json")
    canonical_sources = {}
    manifest = root.parent / ledger.MODES[0] / "source.sha256"
    for line in ledger.evidence_member(manifest).read_text().splitlines():
        digest, sep, name = line.partition("  ")
        path = Path(name)
        require(sep and name and not path.is_absolute() and ".." not in path.parts
                and path.as_posix() == name and name not in canonical_sources
                and re.fullmatch("[0-9a-f]{64}", digest), "malformed retained worker source entry")
        canonical_sources[name] = digest
    shared = standalone_sources.keys() & canonical_sources.keys()
    required = {*ledger.model.SOURCE_MANIFESTS, "Cargo.lock", ".cargo/config.toml",
                f"crates/{driver.PROOF}/src/lib.rs", "crates/iroha_zkp_vole/src/lib.rs"}
    require(required <= shared and cold.REQUIRED_SOURCES <= canonical_sources.keys()
            and all(standalone_sources[name] == canonical_sources[name] for name in shared),
            "standalone and canonical builds do not share a source snapshot")


def cold_transcript(workers: Path, host: dict) -> dict[Path, str]:
    """Bind the two outer cold invocations, including the failing exit of a measured miss."""
    hashes, environment = {}, None
    for mode in ledger.MODES:
        folder = workers / mode
        summary = read(folder / "cold/summary.json")
        parts = {}
        for suffix in ("command.json", "out", "err", "exit"):
            path = workers / f"cold-{mode}.{suffix}"
            ledger.evidence_member(path, f"{mode}: missing or linked cold transcript")
            parts[suffix] = path.read_bytes()
            hashes[path] = probe.digest(parts[suffix])
        command = probe.strict_json(parts["command.json"].decode())
        if environment is None:
            environment = ledger.build_environment(workers, command["env"])
        argv = [*driver.PYTHON, "scripts/check_parliament_ballot_cold.py",
                "--worker", folder / driver.WORKER, "--build-record", folder / "build-record.json",
                *(arg for name in cold.FULL for arg in ("--fixture", workers / "fixtures" / name)),
                "--samples", SAMPLES, "--output", folder / "cold"]
        require(command == {"argv": list(map(str, argv)), "cwd": str(ROOT), "env": environment}
                and summary["host"] == {key: host[key] for key in ("os", "release", "machine")},
                f"{mode}: cold command, environment or host differs")
        expected = "".join(cold.progress(row, SAMPLES) + "\n" for row in summary["cases"])
        # canonical() verifies the verdict against every raw launch. Keep complete
        # over-limit series available for the report even when the collector exited 1.
        require(parts["out"] == expected.encode() and not parts["err"]
                and parts["exit"] == (b"0\n" if summary["pass"] is True else b"1\n"),
                f"{mode}: cold launch trace or exit differs")
        hashes[folder / "cold/SHA256SUMS"] = hash_file(folder / "cold/SHA256SUMS")
    return hashes


def replay(root: Path, source: str, workers: dict[Path, str]) -> dict:
    """Derive all reported values from retained evidence, without running any code from that directory."""
    driver.fixture_inputs(root.parent, workers)
    matched_sources(root)
    captured = read(root / "captured.json")
    commands = commands_for(root, source)
    expected = {"host.json", *(name for label in commands for name in raw_members(label)),
                *(f"charged-{mode}.jsonl" for mode in ledger.MODES)}
    require(set(captured) == expected and all(hash_file(root / name) == captured[name] for name in expected),
            "missing or changed raw timing capture")
    host = read(root / "host.json")
    require(host["machine"] == "arm64" and host["os"] == "Darwin" and host["samples"] == SAMPLES,
            "different standalone host or sample count")
    transcript = cold_transcript(root.parent, host)
    workers.update(transcript)
    environment = ledger.build_environment(root, read(root / "reservation.command.json")["env"])
    for name, argv in commands.items():
        require(read(root / f"{name}.command.json") == {"argv": argv, "cwd": str(ROOT), "env": environment}
                and (root / f"{name}.exit").read_bytes() == b"0\n" and not (root / f"{name}.err").read_bytes(),
                f"{name}: command, environment, exit or stderr differs")
    identities, timings, files, profiles, charged_profiles = {}, defaultdict(list), captured.copy(), {}, {}
    files.update({str(path.relative_to(root.parent)): digest for path, digest in transcript.items()})
    for name in ("mining.json", "fixtures.json", *(f"{mode}/build-record.json" for mode in ledger.MODES)):
        files[name] = workers[root.parent / name]
    reservations(root, identities)
    for plan in run_plan():
        standalone(root / f"{plan[0]}.out", plan, source, identities, timings, profiles)
    for mode in ledger.MODES:
        path = root / f"charged-{mode}.jsonl"
        charged_series(path, mode, identities, timings, charged_profiles)
        canonical(root.parent, mode, identities, timings)
    check_series(timings, profiles)
    report = summarize(timings)
    require({name: stats["count"] for name, stats in report["primary_by_scope"].items()} ==
            {"release": 8 * SAMPLES, "deploy": 24 * SAMPLES, "charged": 8 * SAMPLES, "canonical": 6 * SAMPLES},
            "primary cohort changed")
    report.update(source_id=source, raw_sha256=files, build_sha256=hash_file(root / "build.json"),
                  cases=identities, elapsed_ns=timings, standalone_scheduling=profiles, charged_scheduling=charged_profiles)
    require(driver.unchanged(workers) and all(hash_file(root / name) == sha for name, sha in captured.items()),
            "timing evidence changed during replay")
    return report


def reconcile(root: Path, compare: Path | None) -> int:
    """Check the current checkout and replay both ordered cohorts before pairing any samples."""
    source = bound(root)
    workers = driver.bound_inputs(root.parent)
    report = replay(root, source, workers)
    if compare:
        compare = compare.absolute()
        prior = compare.parent.resolve()
        require(prior != root.resolve(), "comparison requires an independent prior capture")
        raw = ledger.evidence_member(compare, nonempty=True).read_bytes()
        old = probe.strict_json(raw.decode())
        # A previous build may predate an optimization. Its retained source snapshot and
        # raw data are the relevant evidence, never the current checkout or summary alone.
        retained, _ = driver.retained_inputs(prior.parent)
        prior_source = bound(prior, historical=True)
        reference = replay(prior, prior_source, retained)
        require(all(encoded(old[key]) == encoded(value) for key, value in reference.items()),
                "prior timing report disagrees with its raw evidence")
        require(encoded(reference["cases"]) == encoded(report["cases"])
                and reference["elapsed_ns"].keys() == report["elapsed_ns"].keys(),
                "different before/after inputs or series")
        report["before_sha256"] = probe.digest(raw)
        report["paired_delta_ns"] = {name: [a - b for a, b in zip(series, reference["elapsed_ns"][name], strict=True)]
                                     for name, series in report["elapsed_ns"].items()}
        require(prior_source == bound(prior, historical=True) and driver.unchanged(retained)
                and hash_file(compare) == report["before_sha256"], "prior capture changed during comparison")
    require(source == bound(root) and driver.unchanged(workers), "standalone or worker evidence drift")
    probe.save_json(root / "timing.json", report)
    print(json.dumps(report["primary"], sort_keys=True))
    return int(not report["candidate_below_limit"])


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workers", required=True, type=Path)
    parser.add_argument("--stage", choices=("build", "measure", "reconcile", "all"), default="all")
    parser.add_argument("--compare", type=Path, help="matching timing.json from a prior run of this driver")
    args = parser.parse_args(argv)
    try:
        workers = ledger.evidence_root(args.workers)
        root = workers / "timing"
        require(workers.is_dir() and not workers.is_relative_to(ROOT) and workers.stat().st_uid == os.geteuid()
                and not workers.stat().st_mode & 0o077, "requires a private external worker directory")
        if args.stage in ("all", "build"):
            build(root)
        if args.stage in ("all", "measure"):
            measure(root)
        if args.stage in ("all", "reconcile"):
            return reconcile(root, args.compare)
        return 0
    except (ValueError, KeyError, TypeError, IndexError, StopIteration, OSError, subprocess.CalledProcessError) as error:
        print(f"cold diagnostic failed: {error or type(error).__name__}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
