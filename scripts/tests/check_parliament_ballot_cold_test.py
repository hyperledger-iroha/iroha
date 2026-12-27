"""Exercise the cold campaign with synthetic public inputs and simulated child exits."""

import hashlib
import json
from pathlib import Path
from types import SimpleNamespace

import pytest

import check_parliament_ballot_cold as cold
import prepare_parliament_ballot_workers as driver
from check_parliament_ballot_canonical_resources_test import fixture, observed


def arguments(root, *, mode="accel", samples=1, names=cold.REQUIRED):
    """Create disposable test data. No binary or timing here is qualification evidence."""
    worker = root / "worker"
    worker.write_bytes(b"test worker")
    features = root / "features.json"
    features.write_text(json.dumps([{"target": name, "features": ["accel"] if mode == "accel" else []}
                                    for name in cold.FEATURE_TARGETS]))
    source = root / "source.sha256"
    source.write_text("".join(f"{hashlib.sha256((cold.ROOT / path).read_bytes()).hexdigest()}  {path}\n"
                              for path in sorted(cold.REQUIRED_SOURCES)))
    build = root / "build.json"
    build.write_text(json.dumps({"mode": mode, "worker_sha256": hashlib.sha256(worker.read_bytes()).hexdigest(),
                                 "source_manifest_sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
                                 "features_sha256": hashlib.sha256(features.read_bytes()).hexdigest(),
                                 "profile": "release", "qualification": False}))
    args = ["--worker", str(worker), "--build-record", str(build), "--samples", str(samples),
            "--output", str(root / "out")]
    for name in names:
        seats, variant = name[1:].split("-", 1)
        seats = int(seats)
        directory = root / name
        directory.mkdir()
        manifest = {**fixture(), "seats": seats, "variant": variant, "maximum_context": seats == 1000,
                    "body_role": "confirmation-jury" if seats == 1000 else "policy-jury",
                    "target_seats": 1000 if seats == 1000 else 500,
                    "envelope_bytes": 233_455, "context_bytes": {3: 1352, 500: 65963, 1000: 130995}[seats]}
        envelope = bytearray([seats % 256]) * manifest["envelope_bytes"]
        if variant == "late-invalid":
            envelope[31:39] = bytes(8)
            envelope[408:440] = bytes(32)
            envelope[443 + 221_712] ^= 1
            manifest.update(typed_verifier_result="BallotProofErrorV1::Rejected",
                            mutation_offset_in_proof=221_712, mutation_xor_mask=1,
                            observed_backend_stage="ProofError::ChallengeMismatch")
        (directory / "manifest.json").write_text(json.dumps(manifest))
        (directory / "envelope.norito").write_bytes(envelope)
        (directory / "context.norito").write_bytes(bytes(manifest["context_bytes"]))
        (directory / "unrelated.txt").write_text("must not be copied")
        args.extend(["--fixture", str(directory)])
    return args


def simulate(monkeypatch, first_ns=249_999_999, action=None):
    """Use the real run_case, shared-page checks, artifact writer and result validator."""
    calls = []
    monkeypatch.setattr(driver, "idle", lambda: None)

    def run(command, *, input_bytes, timeout):
        worker, envelope, context = map(Path, command[:3])
        assert command[-2:] == ["--measure", "cold"]
        assert timeout == 120 and input_bytes == envelope.stat().st_size + context.stat().st_size
        variant = envelope.parent.parent.name.split("-", 1)[1]
        case = cold.probe.cases(envelope.read_bytes(), context.read_bytes(), variant, "other")[0]
        calls.append(envelope.parent)
        result = observed(case, {"cold_verification_ns": first_ns if len(calls) == 1 else 100_000_000})
        if len(calls) == 1 and action:
            action(worker, envelope, result)
        return result

    ticks = iter(index / 2 for index in range(200))
    monkeypatch.setattr(cold.probe, "time", SimpleNamespace(monotonic=lambda: next(ticks)))
    monkeypatch.setattr(cold.probe.supervisor, "run", run)
    return calls


def test_new_build_between_fixtures_preserves_first_miss_and_next_launch(tmp_path, monkeypatch):
    args = arguments(tmp_path)
    check_host = driver.idle
    calls = simulate(monkeypatch, 250_000_000)
    listings = iter(["ps", "(cargo)", "rustc", "ps", "ps", "ps"])
    waits = []
    monkeypatch.setattr(driver.subprocess, "check_output", lambda *a, **kw: next(listings))
    monkeypatch.setattr(driver, "idle", check_host)
    monkeypatch.setattr(driver, "time", SimpleNamespace(sleep=lambda seconds: waits.append(len(calls))))
    assert cold.main(args) == 1
    assert waits == [1, 1]
    assert [path.parent.name for path in calls] == list(cold.REQUIRED)
    summary = json.loads((tmp_path / "out" / "summary.json").read_text())
    assert summary["cases"][0]["cold_verification_ns"] == 250_000_000
    assert [row["launch"] for row in summary["cases"]] == [1, 2, 3, 4]


def test_exact_statistics_and_empty_failures():
    assert cold.progress({"fixture": "s3-valid", "sample": 1}, 31) == "s3-valid 1/31  FAIL"
    assert cold.progress({"fixture": "s3-valid", "sample": 2, "cold_verification_ns": 42}, 31) == "s3-valid 2/31  42"
    assert cold.distribution([100, 50, 30, 10]) == {
        "count": 4, "first": 100, "min": 10, "median": 40, "p95": 100, "max": 100, "misses": 0,
    }
    assert cold.distribution(list(range(20, 0, -1)))["p95"] == 19
    assert cold.distribution([249_999_999, 250_000_000, 250_000_001])["misses"] == 2
    failed = cold.measurements([{"pass": False}])
    assert failed["failures"] == 1 and failed["cold_verification_ns"]["max"] is None
    assert failed["max_block_end"] is None
    for invalid in (0, -1, True, 0.5):
        with pytest.raises(ValueError):
            cold.distribution([invalid])


@pytest.mark.parametrize("mode,first,expected", [
    ("accel", 249_999_999, 0), ("accel", 250_000_000, 1), ("portable", 300_000_000, 0),
])
def test_fresh_rounds_with_first_launch_and_separate_clocks(tmp_path, monkeypatch, mode, first, expected):
    args = arguments(tmp_path, mode=mode, samples=2, names=cold.FULL[::-1])
    calls = simulate(monkeypatch, first)
    assert cold.main(args) == expected
    out = tmp_path / "out"
    summary = json.loads((out / "summary.json").read_text())
    assert summary["observations"] == len(set(calls)) == 12
    assert [location.parent.name for location in calls] == list(cold.FULL) * 2
    assert summary["timing_gate_applies"] == (mode == "accel")
    assert summary["correctness_pass"] and summary["full_six_case_coverage"]
    assert summary["pass"] is (expected == 0)
    assert not summary["profile_qualified"] and not summary["hardware_qualified"]
    aggregate = summary["aggregate"]
    assert aggregate["cold_verification_ns"]["misses"] == int(first >= 250_000_000)
    assert aggregate["first_launch_pass"]
    assert aggregate["supervised_ns"]["misses"] == 12
    assert aggregate["max_block_end"] == ((364_450 + 191) // 64) * 64
    assert summary["cases"][0]["cold_verification_ns"] == first
    assert summary["measurements"]["s3-valid"]["cold_verification_ns"]["first"] == first
    assert all((path / "raw.json").is_file() and (path / "result.json").is_file() for path in calls)
    assert not list(out.rglob("unrelated.txt"))
    for line in (out / "SHA256SUMS").read_text().splitlines():
        digest, name = line.split("  ")
        assert hashlib.sha256((out / name).read_bytes()).hexdigest() == digest
    assert cold.main(args) == 1 and len(calls) == 12


@pytest.mark.parametrize("failure", ["timeout", "start", "worker", "source", "retained"])
def test_failures_retained_and_digest_drift_rejected(tmp_path, monkeypatch, failure):
    args = arguments(tmp_path)

    def change(worker, envelope, result):
        if failure == "timeout":
            result.supervisor_evidence["timeout"] = True
        elif failure == "start":
            raise OSError("failed test launch")
        elif failure == "worker":
            worker.unlink()
        elif failure == "source":
            (tmp_path / "s3-valid/context.norito").write_bytes(b"changed")
        else:
            envelope.write_bytes(b"changed")

    calls = simulate(monkeypatch, action=change)
    assert cold.main(args) == 1
    out = tmp_path / "out"
    summary = json.loads((out / "summary.json").read_text())
    assert not summary["pass"] and not summary["correctness_pass"]
    assert not summary["full_six_case_coverage"]
    if failure in ("worker", "source", "retained"):
        assert not summary["digests_unchanged"]
    else:
        assert not summary["cases"][0]["pass"]
        assert not summary["aggregate"]["first_launch_pass"]
        assert summary["observations"] == len(calls) == 4
        assert summary["aggregate"]["cold_verification_ns"]["count"] == 3
        assert (out / "launch-00001.json").is_file()
        if failure == "timeout":
            assert json.loads((calls[0] / "raw.json").read_text())["timeout"]
    assert len(calls) == (1 if failure == "worker" else 4)


@pytest.mark.parametrize("problem", [
    "digest", "mode", "profile", "qualification", "private", "duplicate", "relabel", "missing", "maximum", "width", "pair",
    "mask", "offset", "extra-proof-byte", "other-choice", "jury", "target",
])
def test_strict_preflight_precedes_worker_launch(tmp_path, monkeypatch, problem):
    names = cold.REQUIRED if problem != "missing" else cold.REQUIRED[:3] + ("s3-late-invalid",)
    args = arguments(tmp_path, names=names)
    valid = tmp_path / "s1000-valid"
    late = tmp_path / "s1000-late-invalid"
    if problem == "digest":
        (tmp_path / "worker").write_bytes(b"different")
    elif problem == "mode":
        (tmp_path / "build.json").write_text("{}")
    elif problem in ("profile", "qualification"):
        path = tmp_path / "build.json"
        metadata = json.loads(path.read_text())
        del metadata[problem]
        path.write_text(json.dumps(metadata))
    elif problem == "duplicate":
        args[-1] = str(valid)
    elif problem == "relabel":
        (late / "envelope.norito").write_bytes((valid / "envelope.norito").read_bytes())
    elif problem == "pair":
        (late / "context.norito").write_bytes(b"X" * 130995)
    elif problem in ("mask", "offset"):
        path = late / "manifest.json"
        manifest = json.loads(path.read_bytes())
        if problem == "mask":
            manifest["mutation_xor_mask"] = True
        else:
            manifest["mutation_offset_in_proof"] += 1
        path.write_text(json.dumps(manifest))
    elif problem in ("extra-proof-byte", "other-choice"):
        path = late / "envelope.norito"
        wire = bytearray(path.read_bytes())
        wire[-1 if problem == "extra-proof-byte" else 142] ^= 1
        path.write_bytes(wire)
    elif problem != "missing":
        manifest = json.loads((valid / "manifest.json").read_text())
        if problem == "private":
            manifest["public_fixture_only"] = False
        elif problem == "jury":
            manifest["body_role"] = "policy-jury"
        elif problem == "target":
            manifest["target_seats"] = 1000.0
        elif problem == "maximum":
            manifest["maximum_context"] = False
        elif problem == "width":
            manifest["context_bytes"] = 130963
            (valid / "context.norito").write_bytes(bytes(130963))
        (valid / "manifest.json").write_text(json.dumps(manifest))
    calls = simulate(monkeypatch)
    assert cold.main(args) == 1 and not calls and not (tmp_path / "out").exists()


def test_cli_rejects_invalid_sample_timeout_and_fixture_counts(tmp_path):
    args = arguments(tmp_path)
    for malformed in (args + ["--samples", "0"], args + ["--samples", "-1"],
                      args + ["--timeout", "nan"], args + ["--timeout", "0"], args[:-2]):
        with pytest.raises(SystemExit, match="2"):
            cold.main(malformed)


def test_retained_engineering_observations_recompute_without_qualification():
    repo = Path(__file__).resolve().parents[2]
    folder = repo / "docs/validation/parliament_ballot_resource_bindings_20261221"
    record = json.loads((folder / "cold.json").read_bytes())
    assert hashlib.sha256((folder / "runtime.sha256").read_bytes()).hexdigest() == record["runtime_source_list_sha256"]
    assert not record["production_qualified"] and not record["independent_review"]
    assert not record["complete_workspace_certificate"]
    charged = record["charged_standalone"]
    assert not charged["qualified"] and len(charged["samples"]) == 8
    assert {(sample["seats"], sample["case"]) for sample in charged["samples"]} == {
        (n, variant) for n in (0, 3, 500, 1000) for variant in ("valid", "late_invalid_coefficient")
    }
    for sample in charged["samples"]:
        assert sample["observations"] == 31 and sample["ge250ms"] == 0
        assert 0 < sample["median_ms"] <= sample["p95_ms"] <= sample["maximum_ms"] < 250
    campaign = record["canonical_cold"]
    samples = campaign["observations"]
    assert [name for name, _, _ in samples] == list(cold.FULL) * 31
    assert all(0 < verify <= elapsed for _, verify, elapsed in samples)
    assert len(record["fixtures"]) == 6
    assert all(value["work_bits"] >= 28 for value in record["fixtures"].values())
    for name in (*cold.FULL, None):
        expected = campaign["measurements"][name] if name else campaign["aggregate"]
        observed = [row for row in samples if name is None or row[0] == name]
        for i, key in enumerate(("cold_verification_ns", "supervised_ns"), 1):
            assert expected[key] == cold.distribution([row[i] for row in observed])
        assert expected["max_block_end"] <= 20 << 20
        assert not expected["failures"] and expected["cold_verification_ns"]["misses"] == 0


def test_retained_standalone_timings_keep_the_release_failures_and_deploy_maxima():
    repo = Path(__file__).resolve().parents[2]
    folder = repo / "docs/validation/parliament_ballot_resource_bindings_20261221"
    record = json.loads((folder / "cold.json").read_bytes())
    release, deploy = record["standalone"], record["standalone_deploy_runs"]
    assert release["profile"] == "release" and not record["all_accelerated_calls_below_limit"]
    assert not release["all_observed_cold_below_limit"]
    assert release["misses"] == [
        ["vote3", "cold_input_late_invalid", 25, 318_511_583],
        ["vote1000", "cold_input_late_invalid", 23, 280_761_292],
    ]
    assert len(deploy) == 3 and len({run["timing_binary_sha256"] for run in deploy}) == 1
    assert len({run["timing_records_sha256"] for run in deploy}) == 3
    for run in deploy:
        assert run["timing_binary_sha256"] != release["runner_sha256"]
        assert "--profile deploy" in run["command"] and not run["qualified"]
        assert run["all_observed_cold_below_limit"] and not run["misses"]
    for run in [release, *deploy]:
        assert run["source_id"] == release["source_id"]
        assert set(run["cases"]) == {"registration", "vote3", "vote500", "vote1000"}
        misses = []
        maxima = []
        for name, shape in run["cases"].items():
            for key in ("cold_input_valid", "cold_input_late_invalid"):
                values = shape[key]["values_ns"]
                assert len(values) == 31
                stats = cold.distribution(values)
                assert stats["max"] == shape[key]["maximum_ns"]
                assert stats["median"] == shape[key]["median_ns"]
                maxima.append(stats["max"])
                misses.extend([name, key, i, n] for i, n in enumerate(values) if n >= cold.LIMIT_NS)
        assert run["all_observed_cold_below_limit"] is (max(maxima) < cold.LIMIT_NS)
        assert sorted(misses) == sorted(run["misses"])


@pytest.mark.parametrize("problem", [
    "features-digest", "sources-digest", "missing", "duplicate", "parent", "changed",
    "wrong-mode", "mixed", "omitted", "wrong-type", "wrong-shape", "duplicate-target", "extra-feature",
])
def test_refuse_build_or_source_mismatch_before_launch(tmp_path, monkeypatch, problem):
    args = arguments(tmp_path)
    build = tmp_path / "build.json"
    metadata = json.loads(build.read_bytes())
    features = tmp_path / "features.json"
    manifest = tmp_path / "source.sha256"
    rows = json.loads(features.read_bytes())
    lines = manifest.read_text().splitlines()
    if problem == "missing":
        lines.pop()
    elif problem == "duplicate":
        lines.append(lines[-1])
    elif problem == "parent":
        lines.append("0" * 64 + "  ../Cargo.toml")
    elif problem == "changed":
        lines[0] = "0" * 64 + lines[0][64:]
    elif problem == "mixed":
        rows.append({**rows[0], "features": []})
    elif problem == "duplicate-target":
        rows.append(rows[0])
    elif problem == "extra-feature":
        rows[-1]["features"].append("diagnostics")
    elif problem == "wrong-mode":
        metadata["mode"] = "portable"
    elif problem == "omitted":
        rows.pop()
    elif problem == "wrong-type":
        rows[-1]["features"] = "accel"
    elif problem == "wrong-shape":
        rows = [None]
    features.write_text(json.dumps(rows))
    manifest.write_text("\n".join(lines) + "\n")
    metadata["source_manifest_sha256"] = hashlib.sha256(manifest.read_bytes()).hexdigest()
    metadata["features_sha256"] = hashlib.sha256(features.read_bytes()).hexdigest()
    if problem == "features-digest":
        metadata["features_sha256"] = "0" * 64
    if problem == "sources-digest":
        metadata["source_manifest_sha256"] = "0" * 64
    build.write_text(json.dumps(metadata))
    calls = simulate(monkeypatch)
    assert cold.main(args) == 1 and not calls and not (tmp_path / "out").exists()


@pytest.mark.parametrize("name", ["worker", "features.json", "s3-valid/context.norito"])
def test_linked_bytes_refused_before_execution(tmp_path, monkeypatch, name):
    args = arguments(tmp_path)
    path = tmp_path / name
    path.symlink_to(path.rename(tmp_path / "alias"))
    calls = simulate(monkeypatch)
    assert cold.main(args) == 1 and not calls and not (tmp_path / "out").exists()


def test_source_change_during_measurement_voids_results(tmp_path, monkeypatch):
    root = tmp_path / "checkout"
    for name in cold.REQUIRED_SOURCES:
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"test input")
    monkeypatch.setattr(cold, "ROOT", root)
    args = arguments(tmp_path)

    def change(*_):
        (root / "Cargo.lock").write_bytes(b"changed")

    calls = simulate(monkeypatch, action=change)
    assert cold.main(args) == 1 and len(calls) == 4
    summary = json.loads((tmp_path / "out/summary.json").read_bytes())
    assert not summary["digests_unchanged"] and not summary["correctness_pass"]
    for name in ("features.json", "source.sha256"):
        assert (tmp_path / "out" / name).read_bytes() == (tmp_path / name).read_bytes()
