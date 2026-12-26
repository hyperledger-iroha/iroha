"""Synthetic process outputs for cold timing integrity and accounting tests."""

from collections import defaultdict
from copy import deepcopy
import json
from pathlib import Path
import subprocess
from types import SimpleNamespace

import pytest

import measure_parliament_ballot_cold as timing
from check_parliament_ballot_cold_test import arguments, simulate
from parliament_ballot_resource_contract_test import observation


def stream(plan, source):
    """Build one synthetic stream in the order emitted by the Rust example."""
    label, build, rows, malformed = plan
    schema = "malformed" if malformed else "resource"
    yield {"kind": "run_header", "schema": f"parliament-ballot-{schema}-observations-b6-v1",
           "run_id": label, "source_id": source, "target_arch": "aarch64", "target_os": "macos",
           "accel_feature": timing.BUILDS[build] == "accel", "samples_per_case": timing.SAMPLES,
           "debug_assertions": False, "profile_qualified": False, "hardware_qualification": False,
           "production_norito_mapping": False, "cases": list(timing.CASES), "rows": rows, "body_context_bytes": 4096,
           "registration_opaque_field_count": 6, "registration_opaque_field_bytes": 256}
    for row in rows:
        for case, seats in timing.CASES.items():
            mutations = timing.MUTATIONS + (timing.VOTE if seats else timing.REG)
            for mutation in mutations if malformed else [None]:
                for i in range(timing.SAMPLES):
                    base = {"row": row, "case": case, "sample_index": i}
                    metric = {"elapsed_ns": 10, "scheduling": {"user_ns": 9, "system_ns": 2, "minor_faults": 0,
                              "major_faults": 0, "voluntary_switches": 0, "involuntary_switches": 1}}
                    if malformed:
                        outcome = "verification_rejected" if mutation.startswith("proof_") else "decode_rejected"
                        yield {**base, "kind": "malformed_sample", "mutation": mutation, "metric": metric,
                               "outcome": outcome, "record_bytes": 1, "record_shake256_32": "0" * 64}
                    else:
                        size = sum(timing.ledger.model.proof_layout(row, "vote" if seats else "registration").values())
                        width = timing.ledger.model.encoding_inventory(seats or 3)[
                            "vote_test_statement" if seats else "registration_test_statement_max"]
                        yield {**base, "kind": "sample", "proof_bytes": size, "statement_bytes": width,
                               "test_record_bytes": size + width + 8, "seats": seats, "retry_counter": i,
                               "challenge_attempts": i + 1, "honest_result": "Ok(())",
                               "proof_shake256_32": timing.probe.digest(str(base).encode()),
                               "late_invalid_result": "VerifyError::Rejected",
                               "late_invalid_backend_diagnostic": "ProofError::ChallengeMismatch",
                               "phases": [{"name": name, "metric": deepcopy(metric)} for name in timing.PHASES]}
                yield {"kind": "malformed_summary" if malformed else "case_summary", "row": row,
                       "case": case, "mutation": mutation, "samples_completed": timing.SAMPLES}
    yield {"kind": "run_complete", "profile_qualified": False}


def write(path, rows):
    path.write_text("".join(json.dumps(row) + "\n" for row in rows))


@pytest.mark.parametrize("change", ["drift", "retry", "missing", "incomplete", "cpu", "proof", "misclassified",
                                     "wrong_mode", "reordered", "duplicate", "missing_mutant"])
def test_wrong_or_incomplete_stream_fails_closed(tmp_path, monkeypatch, change):
    monkeypatch.setattr(timing, "SAMPLES", 2)
    plan = list(timing.run_plan())[-1 if change in ("missing_mutant", "misclassified") else 0]
    rows = list(stream(plan, "hash"))
    path = tmp_path / "example"
    write(path, rows)
    identities = {}
    timing.standalone(path, plan, "hash", identities, defaultdict(list))
    if change == "drift":
        rows[0]["source_id"] = "previous"
    if change == "retry":
        rows[1].update(retry_counter=1, challenge_attempts=2)
    if change == "missing":
        rows[1]["phases"].pop()
    if change == "incomplete":
        rows.pop()
    if change == "cpu":
        rows[1]["phases"][3]["metric"]["scheduling"]["user_ns"] = True
    if change == "proof":
        rows[1]["proof_shake256_32"] = "d" * 64
    if change == "misclassified":
        rows[1]["outcome"] = "verification_rejected"
    if change == "wrong_mode":
        rows[0]["accel_feature"] = not rows[0]["accel_feature"]
    if change == "reordered":
        rows[1], rows[2] = rows[2], rows[1]
    if change == "duplicate":
        rows.append(False)
    if change == "missing_mutant":
        del rows[1:4]
    write(path, rows)
    with pytest.raises((ValueError, StopIteration)):
        timing.standalone(path, plan, "hash", identities, defaultdict(list))


def test_charged_keeps_launch_time_raw_children_and_rejects_tampering(tmp_path, monkeypatch):
    monkeypatch.setattr(timing, "SAMPLES", 1)
    monkeypatch.setattr(timing.driver, "idle", lambda: None)
    cases = timing.charged_cases()
    assert {case["seats"] for case in cases} == {0, 3, 500, 1000} and len(cases) == 8
    pending = iter(cases * 2)
    ticks = iter(n * timing.cold.LIMIT_NS // 2 for n in range(48))
    monkeypatch.setattr(timing, "time", SimpleNamespace(perf_counter_ns=lambda: next(ticks)))

    def execute(command, *, cwd, stdout, stderr, env):
        case = next(pending)
        assert not env and stdout == stderr == subprocess.PIPE and Path(command[3]).read_bytes() == case["input"]
        reply = {**observation(case), "accelerated": "release-accel-" in command[0]}
        return SimpleNamespace(returncode=case["expected_exit"], communicate=lambda: (json.dumps(reply).encode(), b""))

    monkeypatch.setattr(subprocess, "Popen", execute)
    timings, identities = defaultdict(list), {}
    for mode in timing.ledger.MODES:
        timing.charged(tmp_path, mode)
        path = tmp_path / f"charged-{mode}.jsonl"
        timing.charged_series(path, mode, identities, timings)
    report = timing.summarize(timings)
    assert report["primary"]["count"] == report["primary"]["misses"] == len(cases)
    assert len(report["misses"]) == 2 * len(cases)
    assert report["primary"]["first"] == 250_000_000 and not report["primary_below_limit"]
    for key, value in (("input_sha256", "changed"), ("stderr_hex", "45"), ("exit", -1), ("command", []),
                       ("elapsed_ns", 250_000_000.0), ("sample", False), ("major_faults", -1)):
        rows = [json.loads(line) for line in path.read_text().splitlines()]
        original = rows[0][key]
        rows[0][key] = value
        write(path, rows)
        with pytest.raises(ValueError):
            timing.charged_series(path, mode, identities, defaultdict(list))
        rows[0][key] = original
        write(path, rows)


@pytest.mark.parametrize("scope", ["portable/charged/reg/valid", "portable/canonical/s3-valid",
                                   "release-portable/candidate/vote3/cold_input_late_invalid",
                                   "malformed-portable/candidate/registration/proof_counter_above_limit"])
def test_portable_miss_cannot_hide_behind_a_passing_primary(monkeypatch, scope):
    monkeypatch.setattr(timing, "SAMPLES", 2)
    fast = [timing.cold.LIMIT_NS - 1, 1]
    values = {"accel/charged/reg/valid": fast}
    assert timing.summarize(values)["candidate_below_limit"] is False
    report = timing.summarize({**values, scope: [1, timing.cold.LIMIT_NS]})
    assert report["primary_below_limit"] and report["accelerated_candidate_below_limit"]
    assert not report["portable_candidate_below_limit"] and not report["candidate_below_limit"]
    assert report["misses"] == [{"series": scope, "index": 1, "elapsed_ns": timing.cold.LIMIT_NS, "primary": False}]
    with pytest.raises(ValueError, match="invalid series"):
        timing.summarize({**values, scope: [True, 1]})


def test_canonical_raw_replay_cross_mode_and_miss_scopes(tmp_path, monkeypatch):
    monkeypatch.setattr(timing, "SAMPLES", 1)
    timings, identities = defaultdict(list), {}
    for mode in timing.ledger.MODES:
        folder = tmp_path / mode
        folder.mkdir()
        args = arguments(folder, samples=1, mode=mode, names=timing.cold.FULL)
        args[args.index("--output") + 1] = str(folder / "cold")
        simulate(monkeypatch, first_ns=250_000_000)
        assert timing.cold.main(args) == int(mode == "accel")
        (folder / "worker").rename(folder / timing.driver.WORKER)
        (folder / "build.json").rename(folder / "build-record.json")
        if mode == "accel":
            (tmp_path / "fixtures").mkdir()
            for name in timing.cold.FULL:
                (folder / name).rename(tmp_path / "fixtures" / name)
        timing.canonical(tmp_path, mode, identities, timings)
    summary = timing.summarize(timings)
    assert summary["primary"]["count"] == 6 and summary["primary"]["misses"] == 1
    assert len(summary["misses"]) == 14
    # An internally rehashed manifest cannot make a contradictory verdict,
    # claimed invocation or altered raw supervisor record credible.
    root = folder / "cold"
    for name, key, value, diagnostic in (
            ("summary.json", "all_measured_calls_below_limit", True, "aggregate or verdict"),
            ("s3-valid/sample-0001/invocation.json", "expected_exit", False, "mismatched cold"),
            ("s3-valid/sample-0001/raw.json", "refund_permitted", 0, "supervisor record")):
        path, manifest = root / name, root / "SHA256SUMS"
        raw, inventory = path.read_bytes(), manifest.read_text()
        path.write_text(json.dumps({**timing.read(path), key: value}))
        manifest.write_text(inventory.replace(timing.probe.digest(raw) + "  " + name,
                                              timing.hash_file(path) + "  " + name))
        with pytest.raises(ValueError, match=diagnostic):
            timing.canonical(tmp_path, mode, {}, defaultdict(list))
        path.write_bytes(raw)
        manifest.write_text(inventory)
    (folder / "cold/s3-valid/sample-0001/stdio").touch()
    with pytest.raises(ValueError, match="inventory"):
        timing.canonical(tmp_path, mode, identities, timings)


def test_counter_lag_is_visible_and_never_replaces_elapsed_time():
    usage = dict(user_ns=105, system_ns=7, minor_faults=2, major_faults=0, voluntary_switches=0,
                 involuntary_switches=3, instructions=42, cycles=65)
    result = timing.scheduling({"elapsed_ns": 100, "scheduling": usage})
    assert result == {**usage, "cpu_ns": 112, "elapsed_ns": 100, "elapsed_minus_cpu_ns": -12}
    result = timing.scheduling({"elapsed_ns": 120, "scheduling": {**usage, "runnable_ns": 108}})
    assert result["runnable_minus_cpu_ns"] == -4 and result["elapsed_ns"] == 120


def test_standalone_build_uses_three_serial_profiles_and_rechecks_artifacts(tmp_path, monkeypatch):
    monkeypatch.setattr(timing.driver, "compiler_identity", lambda root: "test compiler")
    root = tmp_path / "timing"
    calls = []

    def run(log, command):
        calls.append(command)
        assert command[2:5] == ["--jobs", "1", "--locked"]
        mode = "accel" if "diagnostics,accel" in command else "portable"
        profile = command[command.index("--profile") + 1]
        names = [command[i + 1] for i, flag in enumerate(command) if flag == "--example"]
        folder = root / "target" / profile / "examples"
        folder.mkdir(parents=True, exist_ok=True)
        flags = ["accel"] if mode == "accel" else []
        entries = []
        for name in [*names, timing.driver.PROOF, "iroha_zkp_vole", "aes"]:
            package = timing.driver.PROOF if name in names else name
            manifest = timing.ROOT / (f"crates/{package}" if name != "aes" else "vendor/aes") / "Cargo.toml"
            selected = flags + ["default", "diagnostics"]
            if name == "aes":
                selected = ["hardware", "zeroize"] if mode == "accel" else ["zeroize"]
            if name == "iroha_zkp_vole":
                selected = flags
            entries.append({"reason": "compiler-artifact", "target": {"name": name}, "manifest_path": str(manifest),
                            "executable": str(folder / name), "fresh": False, "features": selected})
            if name in names:
                (folder / name).write_text(mode + profile + name)
        entries.append({"reason": "build-finished", "success": True})
        path = log.with_suffix(".out")
        write(path, entries)
        return path

    monkeypatch.setattr(timing.driver, "run", run)
    timing.build(root)
    assert len(calls) == 3 and timing.bound(root) == timing.hash_file(root / "sources.json")
    (root / "build-release-accel.out").write_text("changed")
    with pytest.raises(ValueError, match="changed"):
        timing.bound(root)


def test_complete_ordered_reconciliation_and_comparison(tmp_path, monkeypatch):
    monkeypatch.setattr(timing, "SAMPLES", 1)
    monkeypatch.setattr(timing.driver, "bound_inputs", lambda root: {})
    monkeypatch.setattr(timing, "bound", lambda root: "hash")
    monkeypatch.setattr(timing.contract, "source_inventory", lambda root: {})
    monkeypatch.setattr(timing.contract, "cases", lambda root: ["case"])
    root = tmp_path / "timing"
    (root / "campaign").mkdir(parents=True)
    (root / "build.json").write_text("{}")
    (root / "campaign/cases.jsonl").write_text("test\n")
    timing.probe.save_json(root / "campaign/report.json", {"reservation_campaign_passed": True,
        "source_sha256": {}, "observations": 2, "records_sha256": timing.hash_file(root / "campaign/cases.jsonl"),
        "build_receipt_sha256": timing.hash_file(root / "build.json")})
    for mode in timing.ledger.MODES:
        (tmp_path / mode / "cold").mkdir(parents=True)
        (tmp_path / mode / "cold/SHA256SUMS").write_text("test")

    def run(log, command):
        if log.name == "reservation":
            log.with_suffix(".out").write_text("test")
            return
        plan, = (item for item in timing.run_plan() if item[0] == log.name)
        write(log.with_suffix(".out"), stream(plan, "hash"))
        log.with_suffix(".exit").write_text("0\n")

    monkeypatch.setattr(timing.driver, "run", run)
    monkeypatch.setattr(timing, "charged", lambda root, mode: (root / f"charged-{mode}.jsonl").touch())
    monkeypatch.setattr(timing, "charged_series", lambda path, mode, identities, timings: None)
    monkeypatch.setattr(timing, "canonical", lambda root, mode, identities, timings: None)
    timing.measure(root)
    assert timing.reconcile(root, None) == 0
    before = root / "before.json"
    (root / "timing.json").rename(before)
    assert timing.reconcile(root, before) == 0
    report = timing.read(root / "timing.json")
    assert report["primary"]["count"] == len(timing.CASES) * 2 * 4
    for series, observations in report["standalone_scheduling"].items():
        assert [sample["elapsed_ns"] for sample in observations] == report["elapsed_ns"][series]
    assert all(series == [0] for series in report["paired_delta_ns"].values())
    earlier = timing.read(before)
    earlier["cases"].popitem()
    before.write_text(json.dumps(earlier))
    assert timing.main(["--workers", str(tmp_path), "--stage", "reconcile", "--compare", str(before)]) == 2
    (root / "deploy-2.out").write_text("changed")
    with pytest.raises(ValueError, match="raw timing capture"):
        timing.reconcile(root, None)
