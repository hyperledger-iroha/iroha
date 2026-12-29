"""Tests for the retained-state authenticated cold/warm Cargo profiler."""

from __future__ import annotations

import importlib.util
import ast
import json
import os
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest


SCRIPT = Path(__file__).resolve().parents[1] / "run_paired_cargo_profiles.py"
SPEC = importlib.util.spec_from_file_location("run_paired_cargo_profiles", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
_PREVIOUS_DONT_WRITE_BYTECODE = sys.dont_write_bytecode
try:
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(SCRIPT.parent))
    SPEC.loader.exec_module(MODULE)
finally:
    sys.path.pop(0)
    sys.dont_write_bytecode = _PREVIOUS_DONT_WRITE_BYTECODE

PROFILE = MODULE.profile


def _slot(
    *, role: str = "baseline", mode: str = "cold", ordinal: int | None = None
) -> object:
    selected = [
        item
        for item in MODULE._schedule("a" * 64)
        if item.role == role
        and item.lane == "iroha_data_model_lib"
        and item.repetition == 1
        and item.mode == mode
    ][0]
    if ordinal is None:
        return selected
    return MODULE.CaptureSlot(
        ordinal,
        selected.role,
        selected.lane,
        selected.repetition,
        selected.mode,
        selected.pair_id,
        selected.capture_id,
        selected.mate_ordinal,
        selected.mate_capture_id,
    )


def _retained(tmp_path: Path) -> object:
    container = tmp_path / "pair"
    container.mkdir()
    return MODULE.prepare_pair(container / "state", container / "target")


def _prepared_stub(tmp_path: Path, *, phase: str = "cold-complete") -> object:
    retained = _retained(tmp_path)
    retained.phase = phase
    reports = tmp_path / "reports"
    reports.mkdir()
    return SimpleNamespace(
        session_id="a" * 64,
        receipt_path=reports / "cold-final-receipt.json",
        receipt_reference=None,
        receipt_document=None,
        pair=retained,
    )


def _continuation_fingerprints(prepared: object) -> dict[str, dict[str, object]]:
    private = prepared.pair.private
    for directory in (
        private.source,
        private.cargo_home,
        private.rustup_home,
    ):
        directory.mkdir()
    (private.source / "source.rs").write_text("fn fixture() {}\n", encoding="utf-8")
    (private.cargo_home / "cache").write_text("cache\n", encoding="utf-8")
    (private.rustup_home / "tool").write_text("tool\n", encoding="utf-8")
    return MODULE._fingerprint_continuation(prepared)


def _session_fixture(tmp_path: Path, session_id: str = "b" * 64) -> object:
    output = tmp_path / "output"
    output.mkdir(mode=0o700)
    cargo = tmp_path / "cargo"
    rustup = tmp_path / "rustup"
    cargo.mkdir(mode=0o700)
    rustup.mkdir(mode=0o700)
    specs = {}
    for index, role in enumerate(("baseline", "candidate"), start=1):
        root = tmp_path / f"{role}-root"
        control = tmp_path / f"{role}-control"
        root.mkdir()
        control.mkdir()
        lock = tmp_path / f"{role}.lock"
        qualification = control / "qualification.json"
        lock.write_text("lock\n", encoding="utf-8")
        qualification.write_text("{}", encoding="utf-8")
        lock_meta = lock.lstat()
        qualification_meta = qualification.lstat()
        specs[role] = SimpleNamespace(
            root=root,
            root_identity=PROFILE._identity(root.stat()),
            commit=str(index) * 40,
            control_root=control,
            control_identity=PROFILE._identity(control.stat()),
            control_commit=str(index + 2) * 40,
            cargo_home=cargo,
            cargo_identity=PROFILE._identity(cargo.stat()),
            cargo_lock_path=lock,
            cargo_lock=SimpleNamespace(
                identity=tuple(
                    getattr(lock_meta, field) for field in PROFILE._STABLE_STAT_FIELDS
                )
            ),
            qualification_path=qualification,
            qualification=SimpleNamespace(
                file=SimpleNamespace(
                    identity=tuple(
                        getattr(qualification_meta, field)
                        for field in PROFILE._STABLE_STAT_FIELDS
                    )
                )
            ),
        )
    session = MODULE._initialize_session(
        session_id,
        output,
        PROFILE._identity(output.stat()),
        specs,
        rustup,
        PROFILE._identity(rustup.stat()),
    )
    return SimpleNamespace(
        session=session,
        output=output,
        cargo=cargo,
        rustup=rustup,
        specs=specs,
    )


def test_fixed_schedule_is_exactly_48_baseline_first_cold_warm_captures() -> None:
    schedule = MODULE._schedule("a" * 64)
    assert len(schedule) == 48
    assert [(slot.role, slot.mode) for slot in schedule[:4]] == [
        ("baseline", "cold"),
        ("candidate", "cold"),
        ("baseline", "warm"),
        ("candidate", "warm"),
    ]
    assert [slot.ordinal for slot in schedule] == list(range(1, 49))
    assert len({slot.capture_id for slot in schedule}) == 48
    assert len({slot.pair_id for slot in schedule}) == 24
    for slot in schedule:
        mate = schedule[slot.mate_ordinal - 1]
        assert mate.capture_id == slot.mate_capture_id
        assert mate.mate_capture_id == slot.capture_id
        assert mate.pair_id == slot.pair_id
        assert mate.mode != slot.mode


def test_schedule_ids_are_session_bound_and_deterministic() -> None:
    first = MODULE._schedule("a" * 64)
    assert first == MODULE._schedule("a" * 64)
    second = MODULE._schedule("b" * 64)
    assert {item.capture_id for item in first}.isdisjoint(
        item.capture_id for item in second
    )
    assert {item.pair_id for item in first}.isdisjoint(item.pair_id for item in second)


def test_parse_rejects_noncanonical_session_and_equal_revisions(tmp_path: Path) -> None:
    arguments = ["run", "--session-id", "a" * 64]
    for option in ("output-root", "rustup-home"):
        arguments.extend((f"--{option}", str(tmp_path)))
    for role in ("baseline", "candidate"):
        arguments.extend(
            (
                f"--{role}-cargo-home",
                str(tmp_path),
                f"--{role}-root",
                str(tmp_path),
                f"--{role}-commit",
                "b" * 40,
                f"--{role}-control-root",
                str(tmp_path),
                f"--{role}-control-commit",
                "b" * 40,
                f"--{role}-qualification",
                str(tmp_path / "qualification"),
                f"--{role}-cargo-lock",
                str(tmp_path / "lock"),
            )
        )
    noncanonical = list(arguments)
    noncanonical[noncanonical.index("a" * 64)] = "A" * 64
    with pytest.raises(ValueError, match="lowercase"):
        MODULE.parse_args(noncanonical)
    with pytest.raises(SystemExit):
        MODULE.parse_args(arguments)


def test_help_discloses_that_run_is_intended_and_fails_closed(
    capsys: pytest.CaptureFixture[str],
) -> None:
    with pytest.raises(SystemExit) as top_exit:
        MODULE.parse_args(["--help"])
    assert top_exit.value.code == 0
    top_help = " ".join(capsys.readouterr().out.split())
    assert "intended authenticated 48-capture" in top_help
    assert "fails closed before host discovery, session creation, or Cargo execution" in top_help

    with pytest.raises(SystemExit) as run_exit:
        MODULE.parse_args(["run", "--help"])
    assert run_exit.value.code == 0
    run_help = " ".join(capsys.readouterr().out.split())
    assert "Load both strict qualification records, then fail closed" in run_help
    assert MODULE.KERNEL_ISOLATION_ERROR in run_help


def test_profile_pair_lifecycle_retains_exact_inodes_until_warm(tmp_path: Path) -> None:
    retained = _retained(tmp_path)
    state_identity = retained.private.identity
    target_identity = retained.target_identity
    observed: list[tuple[str, tuple[int, int], tuple[int, int]]] = []

    MODULE.capture_cold(
        retained,
        lambda pair: observed.append(
            ("cold", pair.private.identity, pair.target_identity)
        ),
    )
    (retained.private.home / "cold-state").write_text("retained\n", encoding="utf-8")
    MODULE.capture_warm(
        retained,
        lambda pair: observed.append(
            ("warm", pair.private.identity, pair.target_identity)
        ),
    )

    assert observed == [
        ("cold", state_identity, target_identity),
        ("warm", state_identity, target_identity),
    ]
    assert (retained.private.home / "cold-state").is_file()
    MODULE.cleanup_pair(retained)
    assert not retained.private.root.exists()
    assert not retained.target.exists()


def test_profile_pair_phase_machine_fails_closed(tmp_path: Path) -> None:
    retained = _retained(tmp_path)
    with pytest.raises(ValueError, match="completed cold"):
        MODULE.capture_warm(retained, lambda _pair: None)
    MODULE.capture_cold(retained, lambda _pair: None)
    with pytest.raises(ValueError, match="prepared"):
        MODULE.capture_cold(retained, lambda _pair: None)
    MODULE.capture_warm(retained, lambda _pair: None)
    with pytest.raises(ValueError, match="completed cold"):
        MODULE.capture_warm(retained, lambda _pair: None)
    MODULE.cleanup_pair(retained)


def test_profile_pair_callback_failure_marks_pair_failed(tmp_path: Path) -> None:
    retained = _retained(tmp_path)
    with pytest.raises(RuntimeError, match="fixture"):
        MODULE.capture_cold(
            retained,
            lambda _pair: (_ for _ in ()).throw(RuntimeError("fixture")),
        )
    assert retained.phase == "failed"
    with pytest.raises(ValueError, match="completed cold"):
        MODULE.capture_warm(retained, lambda _pair: None)
    MODULE.cleanup_pair(retained)


def test_profile_pair_cleanup_preserves_replacement_inode(tmp_path: Path) -> None:
    retained = _retained(tmp_path)
    moved = retained.target.with_name("moved-owned-target")
    retained.target.rename(moved)
    retained.target.mkdir()
    foreign = retained.target / "foreign"
    foreign.write_text("must survive\n", encoding="utf-8")

    with pytest.raises(ValueError, match="target root was replaced"):
        MODULE.cleanup_pair(retained)

    assert foreign.read_text(encoding="utf-8") == "must survive\n"
    assert moved.is_dir()


def test_exclusive_evidence_and_nonblocking_lease_refuse_collisions(
    tmp_path: Path,
) -> None:
    path = tmp_path / "evidence"
    MODULE._write_exclusive(path, b"first")
    with pytest.raises(FileExistsError):
        MODULE._write_exclusive(path, b"second")
    assert path.read_bytes() == b"first"

    lease_path = tmp_path / "lease"
    first = MODULE._reserve_lease(lease_path)
    try:
        with pytest.raises(ValueError, match="held"):
            MODULE._acquire_existing_lease(lease_path, first.identity)
    finally:
        MODULE._close_lease(first)
    second = MODULE._acquire_existing_lease(lease_path, first.identity)
    MODULE._close_lease(second)


def test_json_duplicate_keys_are_rejected() -> None:
    with pytest.raises(ValueError, match="duplicate"):
        json.loads(
            '{"fresh":true,"fresh":false}',
            object_pairs_hook=MODULE._json_object_no_duplicates,
        )


def test_receipt_binds_metadata_and_all_seven_continuation_trees(
    tmp_path: Path,
) -> None:
    prepared = _prepared_stub(tmp_path)
    cold = _slot()
    warm = _slot(mode="warm")
    continuation = _continuation_fingerprints(prepared)
    MODULE._publish_receipt(prepared, cold, "c" * 64, continuation)

    observed = MODULE._authenticate_receipt_and_continuation(prepared, warm)
    assert observed == continuation
    assert prepared.receipt_reference == {
        "bytes": len(prepared.receipt_path.read_bytes()),
        "file": "cold-final-receipt.json",
        "sha256": MODULE._sha256(prepared.receipt_path.read_bytes()),
    }
    assert set(continuation) == {
        "execution_source",
        "cargo_cache",
        "rustup",
        "tools",
        "home",
        "tmp",
        "target",
    }
    MODULE.cleanup_pair(prepared.pair)


@pytest.mark.parametrize(
    "tree,relative",
    (
        ("cargo_home", "post-cold-cache"),
        ("rustup_home", "post-cold-rustup"),
        ("tools", "post-cold-tool"),
        ("home", "post-cold-home"),
        ("temporary", "post-cold-tmp"),
        ("source", "post-cold-source"),
    ),
)
def test_warm_refuses_each_mutated_retained_private_tree(
    tmp_path: Path, tree: str, relative: str
) -> None:
    prepared = _prepared_stub(tmp_path)
    cold = _slot()
    warm = _slot(mode="warm")
    continuation = _continuation_fingerprints(prepared)
    MODULE._publish_receipt(prepared, cold, "c" * 64, continuation)
    path = getattr(prepared.pair.private, tree) / relative
    if tree == "source":
        os.chmod(prepared.pair.private.source, 0o700)
    path.write_text("mutation\n", encoding="utf-8")

    with pytest.raises(ValueError, match="retained cold state changed"):
        MODULE._authenticate_receipt_and_continuation(prepared, warm)
    MODULE.cleanup_pair(prepared.pair)


def test_warm_refuses_mutated_target_and_receipt(tmp_path: Path) -> None:
    prepared = _prepared_stub(tmp_path)
    cold = _slot()
    warm = _slot(mode="warm")
    continuation = _continuation_fingerprints(prepared)
    MODULE._publish_receipt(prepared, cold, "c" * 64, continuation)
    (prepared.pair.target / "mutation").write_text("changed\n", encoding="utf-8")
    with pytest.raises(ValueError, match="retained cold state changed"):
        MODULE._authenticate_receipt_and_continuation(prepared, warm)

    prepared.receipt_path.write_bytes(prepared.receipt_path.read_bytes() + b" ")
    with pytest.raises(ValueError, match="receipt"):
        MODULE._authenticate_receipt_and_continuation(prepared, warm)
    MODULE.cleanup_pair(prepared.pair)


def test_receipt_refuses_wrong_warm_mate(tmp_path: Path) -> None:
    prepared = _prepared_stub(tmp_path)
    cold = _slot()
    continuation = _continuation_fingerprints(prepared)
    MODULE._publish_receipt(prepared, cold, "c" * 64, continuation)
    wrong = _slot(mode="warm", ordinal=99)
    with pytest.raises(ValueError, match="does not bind"):
        MODULE._authenticate_receipt_and_continuation(prepared, wrong)
    MODULE.cleanup_pair(prepared.pair)


def test_recovery_refuses_live_session_owner(tmp_path: Path) -> None:
    fixture = _session_fixture(tmp_path)
    args = SimpleNamespace(
        output_root=fixture.output,
        session_id=fixture.session.session_id,
    )
    try:
        with pytest.raises(ValueError, match="live owner"):
            MODULE.recover_session(args)
    finally:
        MODULE._close_lease(fixture.session.lease)


def test_recovery_acquires_all_pair_leases_before_changing_state(
    tmp_path: Path,
) -> None:
    fixture = _session_fixture(tmp_path)
    MODULE._close_lease(fixture.session.lease)
    selected = next(iter(fixture.session.pairs.values()))
    live_pair = MODULE._acquire_existing_lease(
        selected.lease, selected.lease_identity
    )
    sentinel = next(iter(fixture.session.pairs.values())).continuation / "sentinel"
    sentinel.write_text("unchanged\n", encoding="utf-8")
    args = SimpleNamespace(
        output_root=fixture.output,
        session_id=fixture.session.session_id,
    )
    try:
        with pytest.raises(ValueError, match="live owner"):
            MODULE.recover_session(args)
    finally:
        MODULE._close_lease(live_pair)
    assert sentinel.read_text(encoding="utf-8") == "unchanged\n"
    assert not (fixture.session.root / "session.unusable.json").exists()


def test_recovery_marks_abandoned_empty_session_unusable(tmp_path: Path) -> None:
    fixture = _session_fixture(tmp_path)
    MODULE._close_lease(fixture.session.lease)
    args = SimpleNamespace(
        output_root=fixture.output,
        session_id=fixture.session.session_id,
    )
    assert MODULE.recover_session(args) == 0
    marker = json.loads(
        (fixture.session.root / "session.unusable.json").read_text(encoding="utf-8")
    )
    assert marker["schema"] == "iroha-cargo-paired-profile-unusable-v1"
    assert len(marker["pairs"]) == 24
    with pytest.raises(ValueError, match="already marked"):
        MODULE.recover_session(args)


def _write_synthetic_qualification(path: Path, *, artifact_id: str) -> Path:
    payload = {
        "cargo_cache": {
            "bundle": {"bytes": 1, "sha256": "1" * 64},
            "tree": {
                "bytes": 1,
                "files": 1,
                "records": 3,
                "sha256": "2" * 64,
            },
        },
        "cargo_lock": {"bytes": 1, "sha256": "3" * 64},
        "manifest_tree_sha256": "4" * 64,
        "qualification": "qualified",
        "required_rust_release": "1.93.1",
        "review": {"artifact_id": artifact_id, "reviewed_by": "fixture-reviewer"},
        "schema_version": 1,
    }
    path.write_text(json.dumps(payload, sort_keys=True) + "\n", encoding="utf-8")
    return path


def test_qualified_inputs_hit_kernel_isolation_blocker_before_any_other_action(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    baseline = _write_synthetic_qualification(
        tmp_path / "baseline-qualified.json", artifact_id="1"
    )
    candidate = _write_synthetic_qualification(
        tmp_path / "candidate-qualified.json", artifact_id="2"
    )
    loaded: list[Path] = []
    real_load = MODULE.authenticated.load_qualification

    def tracked_load(path: Path) -> object:
        loaded.append(path)
        return real_load(path)

    def forbidden(*_args: object, **_kwargs: object) -> object:
        raise AssertionError("kernel-isolation blocker was reached too late")

    monkeypatch.setattr(MODULE.authenticated, "load_qualification", tracked_load)
    monkeypatch.setattr(MODULE, "_paired_host_identity", forbidden)
    monkeypatch.setattr(MODULE, "_canonical_directory", forbidden)
    monkeypatch.setattr(MODULE, "_load_revision_spec", forbidden)
    monkeypatch.setattr(MODULE, "_initialize_session", forbidden)
    monkeypatch.setattr(MODULE.subprocess, "Popen", forbidden)
    monkeypatch.setattr(MODULE.subprocess, "check_output", forbidden)
    output = tmp_path / "must-not-exist"
    args = SimpleNamespace(
        baseline_qualification=baseline,
        candidate_qualification=candidate,
        output_root=output,
        session_id="e" * 64,
    )

    with pytest.raises(ValueError, match=MODULE.KERNEL_ISOLATION_ERROR):
        MODULE.run_session(args)
    assert loaded == [baseline, candidate]
    assert not output.exists()


def test_pending_qualification_fails_before_any_child(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    baseline_cargo = tmp_path / "baseline-cargo-home"
    candidate_cargo = tmp_path / "candidate-cargo-home"
    rustup = tmp_path / "rustup-home"
    output = tmp_path / "output"
    baseline = tmp_path / "baseline"
    candidate = tmp_path / "candidate"
    for directory in (
        baseline_cargo,
        candidate_cargo,
        rustup,
        output,
        baseline,
        candidate,
    ):
        directory.mkdir(mode=0o700)
    pending = SCRIPT.parent.parent / "ci" / "authenticated_cargo_lock.json"
    assert json.loads(pending.read_text(encoding="utf-8"))["qualification"] == "pending"
    child_started = False

    def forbidden_child(*_args: object, **_kwargs: object) -> object:
        nonlocal child_started
        child_started = True
        raise AssertionError("pending qualification reached a child process")

    monkeypatch.setattr(MODULE.subprocess, "Popen", forbidden_child)
    monkeypatch.setattr(MODULE.subprocess, "check_output", forbidden_child)
    arguments = [
        "run",
        "--session-id",
        "d" * 64,
        "--output-root",
        str(output),
        "--rustup-home",
        str(rustup),
    ]
    for role, root, commit in (
        ("baseline", baseline, "1" * 40),
        ("candidate", candidate, "2" * 40),
    ):
        arguments.extend(
            (
                f"--{role}-cargo-home",
                str(baseline_cargo if role == "baseline" else candidate_cargo),
                f"--{role}-root",
                str(root),
                f"--{role}-commit",
                commit,
                f"--{role}-control-root",
                str(SCRIPT.parent.parent),
                f"--{role}-control-commit",
                "3" * 40,
                f"--{role}-qualification",
                str(pending),
                f"--{role}-cargo-lock",
                str(tmp_path / f"{role}.lock"),
            )
        )
    assert MODULE.main(arguments) == 2
    assert child_started is False
    assert not (output / f"paired-{'d' * 64}").exists()


def test_runtime_has_no_child_signal_or_timeout_path() -> None:
    tree = ast.parse(SCRIPT.read_text(encoding="utf-8"))
    forbidden_attributes = {
        node.attr
        for node in ast.walk(tree)
        if isinstance(node, ast.Attribute)
        and node.attr in {"kill", "terminate", "send_signal"}
    }
    timeout_keywords = {
        keyword.arg
        for node in ast.walk(tree)
        if isinstance(node, ast.Call)
        for keyword in node.keywords
        if keyword.arg == "timeout"
    }
    assert forbidden_attributes == set()
    assert timeout_keywords == set()
    assert not any(
        isinstance(node, ast.Call)
        and isinstance(node.func, ast.Attribute)
        and node.func.attr in {"wait", "communicate"}
        for node in ast.walk(tree)
    )


def test_drain_child_returns_each_wait4_rusage_without_cross_capture_maxima(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    usages = [
        SimpleNamespace(ru_maxrss=111, ru_stime=1.25, ru_utime=2.5),
        SimpleNamespace(ru_maxrss=222, ru_stime=3.5, ru_utime=4.75),
    ]

    def run_once(index: int) -> object:
        process = MODULE.subprocess.Popen(
            ["/bin/sh", "-c", "printf '{}\\n'; printf err >&2"],
            stdout=MODULE.subprocess.PIPE,
            stderr=MODULE.subprocess.PIPE,
        )
        real_wait4 = os.wait4

        def fake_wait4(pid: int, options: int) -> tuple[int, int, object]:
            waited_pid, status, _usage = real_wait4(pid, options)
            return waited_pid, status, usages[index]

        monkeypatch.setattr(MODULE.os, "wait4", fake_wait4)
        with (tmp_path / f"messages-{index}").open("wb") as messages, (
            tmp_path / f"stderr-{index}"
        ).open("wb") as errors:
            return MODULE._drain_child(process, messages, errors)[1]

    first = run_once(0)
    second = run_once(1)
    assert first.ru_maxrss == 111
    assert second.ru_maxrss == 222
    assert first.ru_utime == 2.5
    assert second.ru_utime == 4.75


def test_drain_child_bounds_stderr_but_still_reaps(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(MODULE, "MAX_STDERR_LOG_BYTES", 4)
    process = MODULE.subprocess.Popen(
        ["/bin/sh", "-c", "printf '{}\\n'; printf 123456789 >&2"],
        stdout=MODULE.subprocess.PIPE,
        stderr=MODULE.subprocess.PIPE,
    )
    with (tmp_path / "messages").open("wb") as messages, (
        tmp_path / "stderr"
    ).open("wb") as errors:
        lines: list[bytes] = []
        returncode, _usage, error = MODULE._drain_child(
            process, messages, errors, lines.append
        )
    assert returncode == 0
    assert lines == [b"{}\n"]
    assert error == "Cargo stderr exceeds its byte limit"
    assert process.returncode == 0


def test_drain_child_reaps_naturally_when_evidence_write_fails(
    tmp_path: Path,
) -> None:
    process = MODULE.subprocess.Popen(
        ["/bin/sh", "-c", "printf '{}\\n'; exit 0"],
        stdout=MODULE.subprocess.PIPE,
        stderr=MODULE.subprocess.PIPE,
    )

    class BrokenWriter:
        def write(self, _payload: bytes) -> int:
            raise OSError("fixture write failure")

    with (tmp_path / "stderr").open("wb") as errors:
        with pytest.raises(OSError, match="fixture write failure"):
            MODULE._drain_child(process, BrokenWriter(), errors)
    assert process.returncode == 0
    with pytest.raises(ChildProcessError):
        os.waitpid(process.pid, os.WNOHANG)


def _fake_child_prepared(tmp_path: Path) -> object:
    retained = _retained(tmp_path)
    private = retained.private
    private.source.mkdir()
    private.cargo_home.mkdir()
    private.rustup_home.mkdir()
    (private.source / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    root = tmp_path / "caller-root"
    root.mkdir()
    (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    cargo = tmp_path / "fake-cargo"
    cargo.write_text(
        "#!/bin/sh\n"
        "set -eu\n"
        "if [ -e \"$CARGO_TARGET_DIR/cold-marker\" ]; then fresh=true; else fresh=false; fi\n"
        "printf 'cache-write\\n' >> \"$CARGO_HOME/build-cache\"\n"
        "printf 'target-write\\n' >> \"$CARGO_TARGET_DIR/artifact\"\n"
        "printf 'marker\\n' > \"$CARGO_TARGET_DIR/cold-marker\"\n"
        "printf '%s\\n' \"{\\\"reason\\\":\\\"compiler-artifact\\\",\\\"package_id\\\":\\\"path+file:///sealed/source#fixture@0.0.0\\\",\\\"target\\\":{\\\"name\\\":\\\"fixture\\\",\\\"kind\\\":[\\\"lib\\\"],\\\"crate_types\\\":[\\\"lib\\\"]},\\\"profile\\\":{\\\"opt_level\\\":\\\"0\\\",\\\"test\\\":false},\\\"features\\\":[],\\\"fresh\\\":$fresh}\"\n"
        "printf 'fake stderr\\n' >&2\n",
        encoding="utf-8",
    )
    cargo.chmod(0o700)
    reports = tmp_path / "reports"
    reports.mkdir()
    environment = {
        "CARGO_HOME": str(private.cargo_home),
        "CARGO_TARGET_DIR": str(retained.target),
        "HOME": str(private.home),
        "PATH": "/usr/bin:/bin",
        "RUSTUP_HOME": str(private.rustup_home),
        "TEMP": str(private.temporary),
        "TMP": str(private.temporary),
        "TMPDIR": str(private.temporary),
    }
    return SimpleNamespace(
        session_id="a" * 64,
        spec=SimpleNamespace(root=root),
        pair=retained,
        cargo_args=PROFILE.normalized_cargo_args(
            ["build", "-p", "iroha_data_model", "--lib"], 1
        ),
        cargo_tool={"invoked_path": str(cargo), "resolved_path": str(cargo)},
        environment=environment,
        receipt_path=reports / "cold-final-receipt.json",
        receipt_reference=None,
        receipt_document=None,
        report_identities={},
        paths=SimpleNamespace(reports=reports),
    )


def test_fake_cargo_cold_warm_reuses_exact_retained_state(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    prepared = _fake_child_prepared(tmp_path)
    monkeypatch.setattr(MODULE, "_checkpoint_callers", lambda _prepared: None)
    cold = _slot()
    warm = _slot(mode="warm")
    state_identity = prepared.pair.private.identity
    target_identity = prepared.pair.target_identity
    prepared.receipt_reference = {
        "bytes": 1,
        "file": prepared.receipt_path.name,
        "sha256": "0" * 64,
    }
    cold_input = {"capture": "cold"}
    source_uri = prepared.pair.private.source.as_posix()
    cargo = Path(prepared.cargo_tool["invoked_path"])
    cargo.write_text(
        cargo.read_text(encoding="utf-8").replace(
            "path+file:///sealed/source#fixture@0.0.0",
            f"path+file://{source_uri}/crates/fixture#fixture@0.0.0",
        ),
        encoding="utf-8",
    )
    cold_report = MODULE.capture_cold(
        prepared.pair,
        lambda _pair: MODULE._run_child(
            prepared,
            cold,
            MODULE._capture_report_path(prepared, cold),
            cold_input,
            warm_initial=None,
            caller_prechecked=True,
        ),
    )
    cold_final = MODULE._fingerprint_continuation(prepared)
    MODULE._publish_receipt(
        prepared, cold, cold_report["input_sha256"], cold_final
    )
    MODULE._rewrite_cold_pair_envelope(prepared, cold, cold_report)
    warm_initial = MODULE._authenticate_receipt_and_continuation(prepared, warm)
    warm_report = MODULE.capture_warm(
        prepared.pair,
        lambda _pair: MODULE._run_child(
            prepared,
            warm,
            MODULE._capture_report_path(prepared, warm),
            {"capture": "warm"},
            warm_initial=warm_initial,
            caller_prechecked=True,
        ),
    )

    assert prepared.pair.private.identity == state_identity
    assert prepared.pair.target_identity == target_identity
    assert warm_report["pair"]["warm_initial"] == cold_final
    assert warm_report["pair"]["cold_final_receipt"] == prepared.receipt_reference
    assert cold_report["result"]["fresh_units"] == 0
    assert warm_report["result"]["fresh_units"] == 1
    assert cold_report["result"]["unit_inventory"][0]["package_id"] == (
        "path+file:///workspace/crates/fixture#fixture@0.0.0"
    )
    assert (prepared.pair.private.cargo_home / "build-cache").read_text(
        encoding="utf-8"
    ) == "cache-write\ncache-write\n"
    MODULE.cleanup_pair(prepared.pair)


def test_schema_v4_package_ids_normalize_only_exact_private_source() -> None:
    source = Path("/private/session/state/source")
    assert PROFILE.normalized_package_id(
        "path+file:///private/session/state/source/crates/a%20b#a@1.0.0",
        source,
    ) == "path+file:///workspace/crates/a%20b#a@1.0.0"
    registry = "registry+https://github.com/rust-lang/crates.io-index#x@1.0.0"
    git = "git+https://example.invalid/repo?rev=1#abc"
    assert PROFILE.normalized_package_id(registry, source) == registry
    assert PROFILE.normalized_package_id(git, source) == git
    with pytest.raises(ValueError, match="escapes"):
        PROFILE.normalized_package_id(
            "path+file:///private/session/other#other@1.0.0", source
        )
    with pytest.raises(ValueError, match="canonically escaped"):
        PROFILE.normalized_package_id(
            "path+file:///private/session/state/source/crates/a b#a@1.0.0",
            source,
        )


@pytest.mark.parametrize(
    "line",
    (
        "not-json",
        "[]",
        '{"reason":"compiler-artifact","reason":"compiler-artifact"}',
        '{"reason":"compiler-artifact","package_id":"fixture 0.0.0",'
        '"target":{"name":"fixture","kind":["lib"],"crate_types":["lib"]},'
        '"profile":{},"features":[],"fresh":"false"}',
    ),
)
def test_fake_cargo_malformed_output_invalidates_and_removes_capture(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, line: str
) -> None:
    prepared = _fake_child_prepared(tmp_path)
    cargo = Path(prepared.cargo_tool["invoked_path"])
    cargo.write_text(
        "#!/bin/sh\n" + "printf '%s\\n' " + repr(line) + "\n",
        encoding="utf-8",
    )
    cargo.chmod(0o700)
    monkeypatch.setattr(MODULE, "_checkpoint_callers", lambda _prepared: None)
    prepared.receipt_reference = {
        "bytes": 1,
        "file": prepared.receipt_path.name,
        "sha256": "0" * 64,
    }
    report_path = MODULE._capture_report_path(prepared, _slot())
    with pytest.raises(MODULE.CaptureFailure):
        MODULE._run_child(
            prepared,
            _slot(),
            report_path,
            {"capture": "cold"},
            warm_initial=None,
            caller_prechecked=True,
        )
    assert all(not path.exists() for path in PROFILE.report_paths(report_path))
    MODULE.cleanup_pair(prepared.pair)
