"""Synthetic process outputs for cold timing integrity and accounting tests."""

from collections import defaultdict
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import subprocess
from types import SimpleNamespace

import pytest

import measure_parliament_ballot_cold as timing
from check_parliament_ballot_cold_test import arguments, simulate
from parliament_ballot_resource_contract_test import observation
from prepare_parliament_ballot_workers_test import simulate_mining


@pytest.fixture(autouse=True)
def synthetic_records(monkeypatch):
    """Keep the reservation case planner, with tiny inert records in place of proofs."""
    def fixture_record(root, row, seats):
        label = "fast" if row == "candidate" else "comparator"
        stem = f"vote_S{seats}_i{seats // 2}_{label}" if seats else f"reg_{label}"
        data = bytes(8) + stem.encode()
        return stem, "vote" if seats else "registration", data, 8, {"field_a_tilde_1_6_offset_u32": bytes(4)}

    monkeypatch.setattr(timing.contract, "fixture_record", fixture_record)
    monkeypatch.setattr(timing.contract.os, "fsync", lambda _: None)


def stream(plan, source):
    """Build one synthetic stream in the order emitted by the Rust example."""
    def uniform(n):
        return {"min": n, "max": n, "median": n, "count": timing.SAMPLES, "p95": n}

    def summary(name):
        return {"name": name, "elapsed_ns": uniform(10),
                **{key: uniform(0) for key in timing.HEAP_COUNTERS}}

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
            size = sum(timing.ledger.model.proof_layout(row, "vote" if seats else "registration").values())
            width = timing.ledger.model.encoding_inventory(seats or 3)[
                "vote_test_statement" if seats else "registration_test_statement_max"]
            for mutation in mutations if malformed else [None]:
                for i in range(timing.SAMPLES):
                    base = {"row": row, "case": case, "sample_index": i}
                    metric = {**dict.fromkeys(timing.HEAP_COUNTERS, 0), "live_at_exit_bytes": 0, "elapsed_ns": 10,
                              "scheduling": {"user_ns": 9, "system_ns": 2, "minor_faults": 0,
                              "major_faults": 0, "voluntary_switches": 0, "involuntary_switches": 1}}
                    if malformed:
                        outcome = "verification_rejected" if mutation.startswith("proof_") else "decode_rejected"
                        record_bytes = timing.mutant_bytes(mutation, size + width + 8)
                        identity = f"{row}/{case}/{mutation}".encode() if record_bytes else b""
                        yield {**base, "kind": "malformed_sample", "mutation": mutation, "metric": metric,
                               "outcome": outcome, "record_bytes": record_bytes,
                               "record_shake256_32": hashlib.shake_256(identity).hexdigest(32)}
                    else:
                        yield {**base, "kind": "sample", "proof_bytes": size, "statement_bytes": width,
                               "test_record_bytes": size + width + 8, "seats": seats, "retry_counter": 0,
                               "challenge_attempts": 1, "honest_result": "Ok(())",
                               "proof_shake256_32": timing.probe.digest(str(base).encode()),
                               "late_invalid_result": "VerifyError::Rejected",
                               "late_invalid_backend_diagnostic": ("ProofError::ChallengeMismatch (untimed, this sample)"
                                   if i == 0 else "not rerun; mutation classified on sample 0"),
                               "phases": [{"name": name, "metric": deepcopy(metric)} for name in timing.PHASES]}
                if malformed:
                    if mutation == "proof_opening_above_capacity":
                        limit = timing.ledger.model.ROWS[row][2]
                        diagnostic = f"Codec(Challenge(OpeningTooLarge {{ nodes: {limit + 1}, t_open: {limit} }}))"
                    else:
                        diagnostic = timing.malformed_diagnostic(mutation, seats, size)
                    yield {"kind": "malformed_summary", "row": row, "case": case, "mutation": mutation,
                           "diagnostic": diagnostic, "metrics": summary(mutation)}
                else:
                    yield {"kind": "case_summary", "row": row, "case": case, "samples_completed": timing.SAMPLES,
                           "retry_counter": uniform(0), "challenge_attempts": uniform(1),
                           "phases": [summary(name) for name in timing.PHASES]}
    yield {"kind": "run_complete", "profile_qualified": False}


def write(path, rows):
    path.write_text("".join(json.dumps(row) + "\n" for row in rows))


def test_matched_wrong_malformed_diagnostics_cannot_pass(tmp_path, monkeypatch):
    monkeypatch.setattr(timing, "SAMPLES", 1)
    for plan in list(timing.run_plan())[-2:]:
        rows = list(stream(plan, "hash"))
        for mutation, wrong in (
            ("empty_record", "accepted"),
            ("proof_counter_above_limit", "Codec(CounterOutOfRange { counter: 1048575, last: 1048575 })"),
            ("proof_grinding_bit_set", "Codec(Challenge(OpeningTooLarge { nodes: 230, t_open: 229 }))"),
            ("proof_opening_above_capacity", "Codec(Challenge(OpeningTooLarge { nodes: 229, t_open: 229 }))"),
            ("proof_opening_above_capacity", "Codec(Challenge(OpeningTooLarge { nodes: 230, t_open: 225 }))"),
            ("proof_nonzero_opening_padding", "Codec(NonZeroPadding { field: MultCorrections })"),
            ("registration_body_above_limit", "B is not the digest of the body context"),
            ("vote_choice_outside_enum", "the vote byte must be 0, 1 or 2, got 1"),
            ("list_partial_entry", "127 bytes are not a whole number of 128-byte entries"),
            ("list_size_mismatch", "the statement declares S = 3 and carries 3 list entries"),
        ):
            summary = next(r for r in rows if r["kind"] == "malformed_summary" and r["mutation"] == mutation)
            previous = summary["diagnostic"]
            summary["diagnostic"] = wrong
            write(tmp_path / "records", rows)
            with pytest.raises(ValueError, match="diagnostic"):
                timing.standalone(tmp_path / "records", plan, "hash", {}, defaultdict(list))
            summary["diagnostic"] = previous


@pytest.mark.parametrize("change", ["drift", "retry", "missing", "incomplete", "cpu", "proof", "misclassified",
                                     "wrong_mode", "reordered", "duplicate", "missing_mutant", "wrong_width",
                                     "repeated_mutant", "empty_digest", "retry_summary", "malformed_summary",
                                     "phase_summary", "extra_counter", "warm_diagnostic", "attempt_type", "heap_peak"])
def test_wrong_or_incomplete_stream_fails_closed(tmp_path, monkeypatch, change):
    monkeypatch.setattr(timing, "SAMPLES", 2)
    malformed = ("missing_mutant", "misclassified", "wrong_width", "repeated_mutant", "empty_digest", "malformed_summary")
    plan = list(timing.run_plan())[-1 if change in malformed else 0]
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
    if change == "wrong_width":
        rows[4]["record_bytes"] += 1
    if change == "repeated_mutant":
        rows[7]["record_shake256_32"] = rows[4]["record_shake256_32"]
        identities.clear()
    if change == "empty_digest":
        rows[1]["record_shake256_32"] = "0" * 64
        identities.clear()
    if change == "retry_summary":
        rows[3]["retry_counter"]["max"] = 7
    if change == "malformed_summary":
        rows[3]["metrics"]["elapsed_ns"]["count"] = 1
    if change == "phase_summary":
        rows[3]["phases"][3]["elapsed_ns"]["max"] += 1
    if change == "extra_counter":
        rows[1]["phases"][0]["metric"]["scheduling"]["cpu_ns"] = 0
    if change == "warm_diagnostic":
        rows[2]["late_invalid_backend_diagnostic"] = rows[1]["late_invalid_backend_diagnostic"]
        identities.clear()
    if change == "attempt_type":
        rows[1]["challenge_attempts"] = True
        identities.clear()
    if change == "heap_peak":
        rows[1]["phases"][0]["metric"]["live_at_exit_bytes"] = 42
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
                       ("cwd", "/"), ("env", {"RUSTFLAGS": "changed"}),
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
            timing.probe.save_json(tmp_path / "fixtures.json", {
                str(path.relative_to(tmp_path)): timing.hash_file(path)
                for path in (tmp_path / "fixtures").glob("*/*") if path.name != "unrelated.txt"})
        timing.canonical(tmp_path, mode, identities, timings)
    summary = timing.summarize(timings)
    assert summary["primary"]["count"] == 6 and summary["primary"]["misses"] == 1
    assert len(summary["misses"]) == 14
    frozen = tmp_path / "fixtures.json"
    raw = frozen.read_bytes()
    frozen.write_text("{}")
    with pytest.raises(ValueError, match="mined fixture manifest"):
        timing.canonical(tmp_path, mode, {}, defaultdict(list))
    frozen.write_bytes(raw)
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


def test_primary_scopes_keep_every_first_and_threshold_miss():
    assert timing.SAMPLES == 31
    assert timing.nearest_rank([17, 1, 3, 7]) == {"count": 4, "min": 1, "median": 3, "p95": 17, "max": 17}
    profiles = {}
    for label, _, rows, malformed in timing.run_plan():
        for row in rows:
            for case, seats in timing.CASES.items():
                malformed_names = timing.MUTATIONS + (timing.VOTE if seats else timing.REG)
                for name in malformed_names if malformed else timing.PHASES:
                    profiles[f"{label}/{row}/{case}/{name}"] = [1] * timing.SAMPLES
    for mode in timing.ledger.MODES:
        for fixture in timing.cold.FULL:
            for scope in ("canonical", "supervised"):
                profiles[f"{mode}/{scope}/{fixture}"] = [1] * timing.SAMPLES
        for case in timing.charged_cases():
            profiles[f"{mode}/charged/{case['fixture']}/{case['case']}"] = [1] * timing.SAMPLES
    for key in ("release-accel/candidate/registration/cold_input_valid",
                "deploy-1/candidate/registration/cold_input_valid",
                "accel/canonical/s3-valid", "accel/charged/reg_fast/valid"):
        profiles[key][0] = timing.cold.LIMIT_NS
    report = timing.summarize(profiles)
    assert report["primary"]["count"] == 1426 and report["primary"]["misses"] == 4
    assert {key: stats["count"] for key, stats in report["primary_by_scope"].items()} == {
        "release": 248, "deploy": 744, "canonical": 186, "charged": 248}
    assert all(row["first"] == row["max"] == timing.cold.LIMIT_NS for row in report["primary_by_scope"].values())
    assert all(row["primary"] and row["index"] == 0 for row in report["misses"])
    assert not report["candidate_below_limit"] and report["portable_candidate_below_limit"]


def test_standalone_build_uses_three_serial_profiles_and_rechecks_artifacts(tmp_path, monkeypatch):
    root = tmp_path / "timing"
    calls = []
    monkeypatch.setattr(timing.contract, "source_inventory", lambda _: {
        f"{package}/Cargo.toml": timing.probe.digest(package.encode())
        for package in ("crates/iroha_parliament_ballot_proof", "crates/iroha_zkp_vole", "vendor/aes")})

    def run(log, command):
        environment = timing.ledger.build_environment(root, {"HOME": "/test", "PATH": "/test/bin"})
        timing.probe.save_json(log.with_suffix(".command.json"),
                               {"argv": command, "cwd": str(timing.ROOT), "env": environment})
        log.with_suffix(".exit").write_text("0\n")
        log.with_suffix(".err").touch()
        if log.name in ("rustc", "cargo"):
            path = log.with_suffix(".out")
            path.write_text("test " + log.name)
            return path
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
            source = manifest.parent / ("examples/" + name + ".rs" if name in names else "src/lib.rs")
            entries.append({"reason": "compiler-artifact", "manifest_path": str(manifest),
                            "package_id": "path+" + manifest.parent.as_uri() + "#1.2.3",
                            "profile": {"opt_level": "3", "debug_assertions": False,
                                        "overflow_checks": False, "test": False},
                            "target": {"name": name, "kind": ["example" if name in names else "lib"],
                                       "src_path": str(source)},
                            "executable": str(folder / name), "fresh": False, "features": selected})
            if name in names:
                (folder / name).write_text(mode + profile + name)
        entries.append({"reason": "build-finished", "success": True})
        path = log.with_suffix(".out")
        write(path, entries)
        return path

    monkeypatch.setattr(timing.driver, "run", run)
    monkeypatch.setattr(timing.ledger, "checked_compiler", lambda *args: None)
    timing.build(root)
    assert len(calls) == 3 and timing.bound(root) == timing.hash_file(root / "sources.json")
    for name in ("sources.json", "build.json", "build-deploy-accel.err", "build-release-portable.out",
                 "release-accel-resource_contract", "deploy-accel-parliament_ballot_qualify"):
        member, alias = root / name, tmp_path / "alias"
        alias.hardlink_to(member)
        with pytest.raises(ValueError, match="linked"):
            timing.bound(root)
        alias.unlink()
        member.symlink_to(member.rename(alias))
        with pytest.raises(ValueError, match="linked"):
            timing.bound(root, historical=True)
        member.unlink()
        alias.rename(member)
    # Even if the modified log is rehashed in the receipt, replay must
    # derive the selected provider and release profile independently.
    log = root / "build-release-portable.out"
    receipt = root / "build.json"
    saved, before = log.read_bytes(), receipt.read_bytes()
    for change, reason in (("provider", "features"), ("duplicate", "duplicate"), ("missing", "missing"),
                           ("profile", "profile"), ("fresh", "stale"), ("source", "stale"),
                           ("owner", "dependency"), ("finish", "ambiguous")):
        rows = [json.loads(line) for line in saved.splitlines()]
        if change == "provider":
            rows[-2]["features"].insert(0, "hardware")
        elif change == "duplicate":
            rows.insert(0, rows[0])
        elif change == "missing":
            del rows[-2]
        elif change == "profile":
            rows[0]["profile"]["test"] = True
        elif change == "fresh":
            rows[0]["fresh"] = True
        elif change == "source":
            rows[0]["target"]["src_path"] = rows[1]["target"]["src_path"]
        elif change == "owner":
            rows[0]["package_id"] = "registry+other"
        else:
            rows.insert(0, rows[-1])
        write(log, rows)
        altered = json.loads(before)
        altered["artifacts"][log.name] = timing.hash_file(log)
        receipt.write_text(json.dumps(altered))
        with pytest.raises(ValueError, match=reason):
            timing.bound(root, historical=True)
    log.write_bytes(saved)
    receipt.write_bytes(before)
    for name in ("build-deploy-accel.exit", "build-release-portable.command.json", "rustc.out"):
        path = root / name
        original = path.read_bytes()
        if name.endswith(".json"):
            command = timing.read(path)
            command["argv"].append("--release")
            path.write_text(json.dumps(command))
        else:
            path.write_text("changed")
        with pytest.raises(ValueError, match="changed"):
            timing.bound(root)
        path.write_bytes(original)
    monkeypatch.setattr(timing.contract, "source_inventory", lambda _: {"new source": "draft"})
    with pytest.raises(ValueError, match="source changed"):
        timing.bound(root)
    assert timing.bound(root, historical=True) == timing.hash_file(root / "sources.json")
    (root / "build-release-accel.out").write_text("changed")
    with pytest.raises(ValueError, match="changed"):
        timing.bound(root, historical=True)


def fake_measurement(workers, monkeypatch, *, different_proofs=False, first_ns=249_999_999):
    """Keep real parsers and accounting checks, with inert command logs and fake worker replies."""
    monkeypatch.setattr(timing, "bound", lambda root, **_: timing.hash_file(root / "sources.json"))
    monkeypatch.setattr(timing, "platform", SimpleNamespace(machine=lambda: "arm64", system=lambda: "Darwin",
                                                           release=lambda: "test"))
    monkeypatch.setattr(timing.cold, "platform", timing.platform)
    monkeypatch.setattr(timing.driver, "idle", lambda: None)
    monkeypatch.setattr(timing.contract.os, "mkfifo", lambda path: path.touch())
    root = workers / "timing"
    root.mkdir(parents=True)
    sources = {"source": timing.probe.digest(workers.name.encode())}
    required = timing.cold.REQUIRED_SOURCES | set(timing.ledger.model.SOURCE_MANIFESTS) | {".cargo/config.toml"}
    monkeypatch.setattr(timing.cold, "REQUIRED_SOURCES", required)
    sources.update({name: timing.hash_file(timing.ROOT / name) for name in required})
    timing.probe.save_json(root / "sources.json", sources)
    monkeypatch.setattr(timing.contract, "source_inventory", lambda _: sources)
    binaries = {mode: root / f"release-{mode}-{timing.CHARGED}" for mode in ("portable", "accel")}
    for mode, path in binaries.items():
        path.write_text(mode)
    timing.probe.save_json(root / "build.json", {"build_passed": True, "failure": None, "source_changes": {},
        "started_source_sha256": sources,
        "binaries": {mode: {"sha256": timing.hash_file(path)} for mode, path in binaries.items()}})
    campaigns = {}
    for mode in timing.ledger.MODES:
        folder = workers / mode
        folder.mkdir()
        args = arguments(folder, samples=timing.SAMPLES, mode=mode, names=timing.cold.FULL)
        (folder / "build.json").rename(folder / "build-record.json")
        args[args.index("--build-record") + 1] = str(folder / "build-record.json")
        args[args.index("--output") + 1] = str(folder / "cold")
        for index, option in enumerate(args):
            if option == "--fixture":
                args[index + 1] = str(workers / "fixtures" / Path(args[index + 1]).name)
        campaigns[folder] = args
    simulate_mining(workers, monkeypatch, built=True)
    for folder, args in campaigns.items():
        worker = (folder / "worker").rename(folder / timing.driver.WORKER)
        args[args.index("--worker") + 1] = str(worker)
        simulate(monkeypatch, first_ns=first_ns)
        code = timing.cold.main(args)
        assert code == int(folder.name == "accel" and first_ns >= timing.cold.LIMIT_NS)
        log = workers / f"cold-{folder.name}"
        env = timing.ledger.build_environment(workers, {"HOME": "/test", "PATH": "/test/bin"})
        # These are the exact argument positions emitted by the orchestration driver.
        flags = [*args[:4], *args[8:], *args[4:8]]
        timing.probe.save_json(log.with_suffix(".command.json"), {
            "argv": [*timing.driver.PYTHON, "scripts/check_parliament_ballot_cold.py", *flags],
            "cwd": str(timing.ROOT), "env": env})
        summary = timing.read(folder / "cold/summary.json")
        log.with_suffix(".exit").write_text(f"{code}\n")
        log.with_suffix(".out").write_text("".join(
            f"{row['fixture']} {row['sample']}/{timing.SAMPLES}  {row['cold_verification_ns']}\n"
            for row in summary["cases"]))
        log.with_suffix(".err").touch()

    stages = {0: "complete", 1: "codec", 2: "reserve", 3: "not_regular_file", 73: None}

    def fake_worker(case, command):
        stage = "proof" if case["case"] == "late_invalid_coefficient" else stages[case["expected_exit"]]
        reply = {**observation(case), "accelerated": "release-accel-" in command[0], "verifier_stage": stage}
        return json.dumps(reply)

    controls = iter(case for case in timing.contract.cases(timing.ROOT) for _ in binaries)

    def execute(command, **kwargs):
        case = next(controls)
        return subprocess.CompletedProcess(command, case["expected_exit"], fake_worker(case, command), "")

    def run(log, command):
        environment = timing.ledger.build_environment(root, {"HOME": "/test", "PATH": "/test/bin"})
        timing.probe.save_json(log.with_suffix(".command.json"),
                               {"argv": command, "cwd": str(timing.ROOT), "env": environment})
        log.with_suffix(".exit").write_text("0\n")
        log.with_suffix(".err").touch()
        if log.name == "reservation":
            report = timing.contract.campaign(timing.ROOT, binaries, root / "campaign", root / "build.json",
                                              execute=execute)
            assert report["reservation_campaign_passed"]
            del report["source_sha256"]
            timing.probe.save_json(log.with_suffix(".out"), report)
            return
        plan, = (item for item in timing.run_plan() if item[0] == log.name)
        samples = list(stream(plan, timing.hash_file(root / "sources.json")))
        if different_proofs and not plan[-1]:
            samples[1]["proof_shake256_32"] = "d" * 64
        write(log.with_suffix(".out"), samples)

    launches = iter(timing.charged_cases() * timing.SAMPLES * len(timing.ledger.MODES))

    def launch(command, **kwargs):
        case = next(launches)
        return SimpleNamespace(returncode=case["expected_exit"],
                               communicate=lambda: (fake_worker(case, command).encode(), b""))

    ticks = iter(range(10000))
    monkeypatch.setattr(timing, "time", SimpleNamespace(perf_counter_ns=lambda: next(ticks)))
    with monkeypatch.context() as capture:
        capture.setattr(subprocess, "Popen", launch)
        capture.setattr(timing.driver, "run", run)
        timing.measure(root)
    return root


def test_cold_transcript_keeps_misses_and_refuses_mismatched_evidence(tmp_path, monkeypatch):
    monkeypatch.setattr(timing, "SAMPLES", 1)
    root = fake_measurement(tmp_path, monkeypatch, first_ns=timing.cold.LIMIT_NS)
    assert timing.reconcile(root, None) == 1
    report = timing.read(root / "timing.json")
    assert report["primary"]["misses"] == 1
    for mode in timing.ledger.MODES:
        assert report["elapsed_ns"][f"{mode}/canonical/s3-valid"] == [250_000_000]
        for suffix in ("command.json", "exit", "err", "out"):
            name = f"cold-{mode}.{suffix}"
            assert report["raw_sha256"][name] == timing.hash_file(tmp_path / name)
    host = timing.read(root / "host.json")
    with pytest.raises(ValueError, match="host differs"):
        timing.cold_transcript(tmp_path, {**host, "release": "another"})
    for mode in timing.ledger.MODES:
        command = timing.read(tmp_path / f"cold-{mode}.command.json")
        for suffix, new in (
            ("exit", "0\n" if mode == "accel" else "1\n"), ("err", "launch failed\n"), ("out", ""),
            ("command.json", json.dumps({**command, "argv": command["argv"] + ["--timeout", "1"]})),
            ("command.json", json.dumps({**command, "env": {**command["env"], "DYLD_INSERT_LIBRARIES": "hook"}})),
        ):
            path = tmp_path / f"cold-{mode}.{suffix}"
            original = path.read_bytes()
            path.write_text(new)
            with pytest.raises(ValueError, match="cold command|cold launch"):
                timing.cold_transcript(tmp_path, host)
            path.write_bytes(original)
    log = tmp_path / "cold-portable.out"
    alias = tmp_path / "also-output"
    alias.hardlink_to(log)
    with pytest.raises(ValueError, match="linked cold transcript"):
        timing.cold_transcript(tmp_path, host)
    alias.unlink()
    log.symlink_to(log.rename(tmp_path / "alias"))
    with pytest.raises(ValueError, match="linked cold transcript"):
        timing.cold_transcript(tmp_path, host)


def test_complete_ordered_reconciliation_and_comparison(tmp_path, monkeypatch):
    monkeypatch.setattr(timing, "SAMPLES", 1)
    old = fake_measurement(tmp_path / "old", monkeypatch)
    assert timing.reconcile(old, None) == 0
    before = old / "timing.json"
    root = fake_measurement(tmp_path, monkeypatch)
    assert timing.reconcile(root, before) == 0
    report = timing.read(root / "timing.json")
    for name in ("mining.json", "fixtures.json", "accel/build-record.json", "portable/build-record.json"):
        assert report["raw_sha256"][name] == timing.hash_file(tmp_path / name)
    assert report["raw_sha256"]["mining.json"] != timing.read(before)["raw_sha256"]["mining.json"]
    assert report["primary"]["count"] == 46
    assert {key: row["count"] for key, row in report["primary_by_scope"].items()} == {
        "release": 8, "deploy": 24, "charged": 8, "canonical": 6}
    assert len(report["charged_scheduling"]) == 16
    for series, observations in report["charged_scheduling"].items():
        assert [sample["elapsed_ns"] for sample in observations] == report["elapsed_ns"][series] == [2]
        assert observations[0]["popen_ns"] == 1
    assert report["source_id"] != timing.read(before)["source_id"]
    assert len(report["elapsed_ns"]) == 564
    assert set(report["misses"][0]) == {"series", "index", "elapsed_ns", "primary"}
    assert all("/supervised/" in miss["series"] for miss in report["misses"])
    for series, observations in report["standalone_scheduling"].items():
        assert [sample["elapsed_ns"] for sample in observations] == report["elapsed_ns"][series]
    assert all(series == [0] for series in report["paired_delta_ns"].values())
    missing = report["elapsed_ns"].copy()
    del missing["accel/canonical/s3-valid"]
    with pytest.raises(ValueError, match="incomplete timing"):
        timing.check_series(missing, report["standalone_scheduling"])
    with pytest.raises(ValueError, match="incomplete timing"):
        timing.check_series(report["elapsed_ns"], {})

    (root / "timing.json").unlink()
    for cohort in (old, root):
        log = cohort.parent / "mine-s500-valid.exit"
        log.write_text("1\n")
        with pytest.raises(ValueError, match="wrong mining invocation or exit"):
            timing.reconcile(root, before)
        log.write_text("0\n")
        assert not (root / "timing.json").exists()
    # Even an internally consistent change of the prior generator and receipt
    # must not replace the generator captured by the original timing report.
    path = old.parent / "accel" / timing.driver.GENERATOR
    receipt = old.parent / "mining.json"
    saved = path.read_bytes(), receipt.read_bytes()
    path.write_text("different prior generator")
    record = timing.read(receipt)
    record["sha256"][str(path.relative_to(old.parent))] = timing.hash_file(path)
    receipt.write_text(json.dumps(record))
    with pytest.raises(ValueError, match="prior timing report"):
        timing.reconcile(root, before)
    path.write_bytes(saved[0])
    receipt.write_bytes(saved[1])
    other = fake_measurement(tmp_path / "other", monkeypatch, different_proofs=True)
    assert timing.reconcile(other, None) == 0
    with pytest.raises(ValueError, match="different before/after inputs"):
        timing.reconcile(root, other / "timing.json")
    with pytest.raises(ValueError, match="independent prior capture"):
        timing.reconcile(root, root / "before.json")
    earlier = timing.read(before)
    earlier["elapsed_ns"]["accel/charged/reg_fast/valid"] = [5]
    earlier.update(timing.summarize(earlier["elapsed_ns"]))
    before.write_text(json.dumps(earlier))
    with pytest.raises(ValueError, match="prior timing report"):
        timing.reconcile(root, before)
    earlier = timing.read(before)
    earlier["cases"].popitem()
    before.write_text(json.dumps(earlier))
    assert timing.main(["--workers", str(tmp_path), "--stage", "reconcile", "--compare", str(before)]) == 2
    (root / "deploy-2.out").write_text("changed")
    with pytest.raises(ValueError, match="raw timing capture"):
        timing.reconcile(root, None)


def test_cohort_requires_one_source_for_standalone_and_workers(tmp_path, monkeypatch):
    monkeypatch.setattr(timing, "SAMPLES", 1)
    root = fake_measurement(tmp_path, monkeypatch)
    manifest = tmp_path / "portable/source.sha256"
    raw = manifest.read_text()
    for mode in timing.ledger.MODES:
        (tmp_path / mode / "source.sha256").write_text(raw + raw.splitlines()[0] + "\n")
    with pytest.raises(ValueError, match="malformed retained worker"):
        timing.reconcile(root, None)
    for mode in timing.ledger.MODES:
        (tmp_path / mode / "source.sha256").write_text(raw)
    path = root / "sources.json"
    sources = timing.read(path)
    for replacement in (None, "0" * 64):
        changed = sources.copy()
        if replacement:
            changed["Cargo.lock"] = replacement
        else:
            del changed["Cargo.lock"]
        path.write_text(json.dumps(changed))
        with pytest.raises(ValueError, match="share a source snapshot"):
            timing.reconcile(root, None)
    assert not (root / "timing.json").exists()


def test_rehashed_command_and_reservation_tampering_cannot_pass(tmp_path, monkeypatch):
    monkeypatch.setattr(timing, "SAMPLES", 1)
    root = fake_measurement(tmp_path, monkeypatch)
    captured = timing.read(root / "captured.json")

    def rehash(name, text):
        (root / name).write_text(text)
        captured[name] = timing.hash_file(root / name)
        (root / "captured.json").write_text(json.dumps(captured))

    command = timing.read(root / "deploy-2.command.json")
    command["argv"][0] = "wrong-program"
    for name, value in (("reservation.exit", "1\n"), ("deploy-2.command.json", json.dumps(command)),
                        ("release-accel.err", "warning")):
        original = (root / name).read_text()
        rehash(name, value)
        with pytest.raises(ValueError, match="command, environment, exit or stderr"):
            timing.reconcile(root, None)
        rehash(name, original)

    journal = "campaign/cases.jsonl"
    lines = (root / journal).read_text().splitlines()
    pair = json.loads(lines[0])
    for field, value in (("input_sha256", "wrong"), ("exit", False), ("check_passed", 1),
                         ("worker", {}), ("stderr", "worker failed")):
        lines[0] = json.dumps({**pair, field: value})
        rehash(journal, "\n".join(lines) + "\n")
        for name in ("campaign/report.json", "reservation.out"):
            rehash(name, json.dumps({**timing.read(root / name), "records_sha256": captured[journal]}))
        with pytest.raises(ValueError, match="reservation journal|wrong charged verdict"):
            timing.reconcile(root, None)


def test_missing_charged_fixture_fails_before_launch(monkeypatch):
    cases = timing.charged_cases()
    monkeypatch.setattr(timing.contract, "cases", lambda _: cases[:-1])
    with pytest.raises(ValueError, match="incomplete or reordered"):
        timing.charged_cases()
