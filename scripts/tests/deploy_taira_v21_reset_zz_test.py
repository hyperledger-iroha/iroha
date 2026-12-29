"""Focused tests for the guarded Taira v21 fresh-reset controller."""

from __future__ import annotations

import argparse
import contextlib
import copy
import dataclasses
import grp
import hashlib
import importlib.util
import json
import os
import plistlib
import pwd
import stat
import subprocess
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest

MODULE_PATH = Path(__file__).resolve().parents[1] / "deploy_taira_v21_reset.py"
SPEC = importlib.util.spec_from_file_location("deploy_taira_v21_reset", MODULE_PATH)
MODULE = importlib.util.module_from_spec(SPEC)
assert SPEC and SPEC.loader
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def _write(path: Path, body: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    path.write_bytes(body)
    path.chmod(0o600)


def _darwin_procargs_payload(
    executable: str,
    argv: tuple[str, ...],
    *,
    trailing: bytes = b"",
) -> bytes:
    argc = len(argv).to_bytes(
        MODULE.ctypes.sizeof(MODULE.ctypes.c_int),
        byteorder=sys.byteorder,
        signed=True,
    )
    encoded_argv = b"".join(os.fsencode(argument) + b"\0" for argument in argv)
    return argc + os.fsencode(executable) + b"\0\0\0" + encoded_argv + trailing


def test_darwin_procargs2_parser_preserves_exact_nul_delimited_arguments() -> None:
    argv = (
        "/System Path/Python.app/Contents/MacOS/Python",
        "argument with spaces",
        "literal'quote",
        'literal"quote',
    )
    payload = _darwin_procargs_payload(
        argv[0], argv, trailing=b"KEY=environment value\0"
    )

    assert MODULE.parse_darwin_procargs2(payload) == argv


@pytest.mark.parametrize(
    ("payload", "message"),
    [
        pytest.param(b"", "invalid size", id="empty"),
        pytest.param(
            (0).to_bytes(
                MODULE.ctypes.sizeof(MODULE.ctypes.c_int),
                byteorder=sys.byteorder,
                signed=True,
            )
            + b"/runtime\0",
            "count",
            id="zero-argc",
        ),
        pytest.param(
            _darwin_procargs_payload("/runtime", ("/other",)),
            "differs from argv",
            id="executable-mismatch",
        ),
        pytest.param(
            _darwin_procargs_payload("/runtime", ("/runtime",))[:-1],
            "incomplete",
            id="truncated-argv",
        ),
        pytest.param(
            _darwin_procargs_payload("/runtime", ("/runtime", "")),
            "empty argument",
            id="empty-argument",
        ),
    ],
)
def test_darwin_procargs2_parser_rejects_malformed_payloads(
    payload: bytes, message: str
) -> None:
    with pytest.raises(MODULE.DeploymentError, match=message):
        MODULE.parse_darwin_procargs2(payload)


def test_darwin_procargs2_parser_rejects_payload_above_allocation_bound() -> None:
    payload = b"\0" * (MODULE.MAX_PROCESS_ARGUMENT_BYTES + 1)

    with pytest.raises(MODULE.DeploymentError, match="invalid size"):
        MODULE.parse_darwin_procargs2(payload)


def test_process_inspection_rejects_native_argv_drift(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    ops = MODULE.SystemOps()
    monkeypatch.setattr(
        ops,
        "run",
        lambda *_args, **_kwargs: SimpleNamespace(returncode=0, stdout="1 501\n"),
    )
    samples = iter((("/runtime", "first"), ("/runtime", "second")))
    monkeypatch.setattr(
        MODULE, "read_darwin_process_argv", lambda _pid: next(samples)
    )

    with pytest.raises(MODULE.DeploymentError, match="changed during capture"):
        ops.inspect_process(77)


def test_process_inspection_preserves_stable_native_argv(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    ops = MODULE.SystemOps()
    monkeypatch.setattr(
        ops,
        "run",
        lambda *_args, **_kwargs: SimpleNamespace(returncode=0, stdout="1 501\n"),
    )
    argv = ("/runtime path", "argument with spaces")
    monkeypatch.setattr(MODULE, "read_darwin_process_argv", lambda _pid: argv)

    assert ops.inspect_process(77) == MODULE.ProcessInfo(
        pid=77,
        ppid=1,
        uid=501,
        argv=argv,
    )


class _OldCaptureOps:
    def __init__(
        self,
        supervisor_pid: int,
        supervisor_argv: tuple[str, ...],
        *,
        child_pids: tuple[int, ...] = (),
        child_processes: dict[int, MODULE.ProcessInfo] | None = None,
    ) -> None:
        self.supervisor_pid = supervisor_pid
        self._child_pids = child_pids
        self.processes = {
            supervisor_pid: MODULE.ProcessInfo(
                pid=supervisor_pid,
                ppid=1,
                uid=os.getuid(),
                argv=supervisor_argv,
            ),
            **(child_processes or {}),
        }

    def inspect_process(self, pid: int) -> MODULE.ProcessInfo:
        return self.processes[pid]

    def launchd_print(self, _label: str) -> str:
        return f"\tpid = {self.supervisor_pid}\n"

    def child_pids(self, parent_pid: int) -> tuple[int, ...]:
        assert parent_pid == self.supervisor_pid
        return self._child_pids


def _old_capture_payload(pid_file: Path) -> tuple[dict[str, object], tuple[str, ...]]:
    supervisor_argv = (
        "/usr/bin/python3",
        "/old/taira_peer_supervisor.py",
        "--binary",
        "/old/irohad",
        "--config",
        "/old/config.toml",
        "--pid-file",
        str(pid_file),
    )
    return (
        {
            "ProgramArguments": list(supervisor_argv),
            "UserName": pwd.getpwuid(os.getuid()).pw_name,
            "GroupName": grp.getgrgid(os.getgid()).gr_name,
        },
        supervisor_argv,
    )


def _framework_python_capture_payload(
    tmp_path: Path,
) -> tuple[
    dict[str, object],
    tuple[str, ...],
    tuple[str, ...],
    Path,
]:
    package = tmp_path / "Cellar/python@3.14/3.14.6"
    version_root = (
        package / "Frameworks/Python.framework/Versions/3.14"
    )
    resolved_launcher = version_root / "bin/python3.14"
    runtime = version_root / "Resources/Python.app/Contents/MacOS/Python"
    _write(resolved_launcher, b"launcher")
    _write(runtime, b"runtime")
    resolved_launcher.chmod(0o500)
    runtime.chmod(0o500)
    launcher = package / "bin/python3.14"
    launcher.parent.mkdir(parents=True, exist_ok=True)
    launcher.symlink_to(resolved_launcher)
    pid_file = tmp_path / "absent-framework.pid"
    tail = (
        "/old/taira_peer_supervisor.py",
        "--binary",
        "/old/irohad",
        "--config",
        "/old/config.toml",
        "--pid-file",
        str(pid_file),
    )
    plist_argv = (str(launcher), *tail)
    runtime_argv = (str(runtime.resolve(strict=True)), *tail)
    payload = {
        "ProgramArguments": list(plist_argv),
        "UserName": pwd.getpwuid(os.getuid()).pw_name,
        "GroupName": grp.getgrgid(os.getgid()).gr_name,
    }
    return payload, plist_argv, runtime_argv, runtime


def test_framework_python_rewrite_requires_flag_and_binds_observed_rollback_argv(
    tmp_path: Path,
) -> None:
    payload, _plist_argv, runtime_argv, _runtime = (
        _framework_python_capture_payload(tmp_path)
    )
    ops = _OldCaptureOps(46, runtime_argv)

    with pytest.raises(MODULE.DeploymentError, match="differs from its plist"):
        MODULE.inspect_old_managed_identity(
            payload,
            "old-job",
            46,
            ops,
            allow_absent_child=True,
        )

    managed = MODULE.inspect_old_managed_identity(
        payload,
        "old-job",
        46,
        ops,
        allow_absent_child=True,
        allow_framework_python_argv0_rewrite=True,
    )
    assert managed.supervisor_argv == runtime_argv
    snapshot = MODULE.PlistSnapshot(
        path=tmp_path / "old-job.plist",
        body=b"plist",
        mode=0o644,
        uid=0,
        gid=0,
        managed=managed,
    )
    MODULE.verify_restored_snapshot(snapshot, ops)

    ops.processes[46] = dataclasses.replace(
        ops.processes[46], argv=tuple(payload["ProgramArguments"])
    )
    with pytest.raises(MODULE.DeploymentError, match="identity is wrong"):
        MODULE.verify_restored_snapshot(snapshot, ops)


@pytest.mark.parametrize("mutation", ["wrong-root", "tail", "writable"])
def test_framework_python_rewrite_rejects_any_nonstructural_difference(
    tmp_path: Path, mutation: str
) -> None:
    _payload, plist_argv, runtime_argv, runtime = (
        _framework_python_capture_payload(tmp_path)
    )
    if mutation == "wrong-root":
        other = tmp_path / "other/Resources/Python.app/Contents/MacOS/Python"
        _write(other, b"runtime")
        other.chmod(0o500)
        runtime_argv = (str(other.resolve(strict=True)), *runtime_argv[1:])
    elif mutation == "tail":
        runtime_argv = (*runtime_argv[:-1], "/other/pid")
    else:
        runtime.chmod(0o520)

    assert not MODULE.framework_python_argv0_rewrite_matches(
        plist_argv, runtime_argv, owner_uid=os.getuid()
    )


def test_absent_old_child_requires_explicit_reset_authorization(
    tmp_path: Path,
) -> None:
    pid_file = tmp_path / "absent.pid"
    payload, supervisor_argv = _old_capture_payload(pid_file)
    ops = _OldCaptureOps(41, supervisor_argv)

    with pytest.raises(MODULE.DeploymentError, match="PID file is absent"):
        MODULE.inspect_old_managed_identity(payload, "old-job", 41, ops)

    managed = MODULE.inspect_old_managed_identity(
        payload,
        "old-job",
        41,
        ops,
        allow_absent_child=True,
    )
    assert managed.child_was_present is False


def test_absent_old_pid_rejects_any_untracked_supervisor_child(
    tmp_path: Path,
) -> None:
    pid_file = tmp_path / "absent.pid"
    payload, supervisor_argv = _old_capture_payload(pid_file)
    ops = _OldCaptureOps(42, supervisor_argv, child_pids=(142,))

    with pytest.raises(MODULE.DeploymentError, match="still owns a child"):
        MODULE.inspect_old_managed_identity(
            payload,
            "old-job",
            42,
            ops,
            allow_absent_child=True,
        )


def test_absent_old_pid_rejects_child_emerging_between_samples(
    tmp_path: Path,
) -> None:
    pid_file = tmp_path / "absent.pid"
    payload, supervisor_argv = _old_capture_payload(pid_file)
    ops = _OldCaptureOps(45, supervisor_argv)
    child_samples = iter(((), (145,)))
    ops.child_pids = lambda parent_pid: (
        next(child_samples) if parent_pid == 45 else ()
    )

    with pytest.raises(MODULE.DeploymentError, match="still owns a child"):
        MODULE.inspect_old_managed_identity(
            payload,
            "old-job",
            45,
            ops,
            allow_absent_child=True,
        )


def test_existing_old_pid_rejects_a_mismatched_child_even_when_relaxed(
    tmp_path: Path,
) -> None:
    pid_file = tmp_path / "managed.pid"
    _write(pid_file, b"143\n")
    payload, supervisor_argv = _old_capture_payload(pid_file)
    wrong_child = MODULE.ProcessInfo(
        pid=143,
        ppid=43,
        uid=os.getuid(),
        argv=("/old/other", "--sora", "--config", "/old/config.toml"),
    )
    ops = _OldCaptureOps(
        43,
        supervisor_argv,
        child_pids=(143,),
        child_processes={143: wrong_child},
    )

    with pytest.raises(MODULE.DeploymentError, match="identity differs"):
        MODULE.inspect_old_managed_identity(
            payload,
            "old-job",
            43,
            ops,
            allow_absent_child=True,
        )


def test_degraded_rollback_accepts_absence_or_exact_recovery_only(
    tmp_path: Path,
) -> None:
    pid_file = tmp_path / "managed.pid"
    payload, supervisor_argv = _old_capture_payload(pid_file)
    ops = _OldCaptureOps(44, supervisor_argv)
    managed = MODULE.inspect_old_managed_identity(
        payload,
        "old-job",
        44,
        ops,
        allow_absent_child=True,
    )
    snapshot = MODULE.PlistSnapshot(
        path=tmp_path / "old-job.plist",
        body=b"plist",
        mode=0o644,
        uid=0,
        gid=0,
        managed=managed,
    )

    MODULE.verify_restored_snapshot(snapshot, ops)

    _write(pid_file, b"144\n")
    ops._child_pids = (144,)
    ops.processes[144] = MODULE.ProcessInfo(
        pid=144,
        ppid=44,
        uid=os.getuid(),
        argv=managed.child_argv,
    )
    MODULE.verify_restored_snapshot(snapshot, ops)

    ops.processes[144] = dataclasses.replace(
        ops.processes[144],
        argv=("/old/wrong",),
    )
    with pytest.raises(MODULE.DeploymentError, match="identity differs"):
        MODULE.verify_restored_snapshot(snapshot, ops)


def test_dry_run_execute_never_calls_apply(monkeypatch: pytest.MonkeyPatch) -> None:
    events: list[str] = []
    admission = SimpleNamespace(
        archive_sha256="0" * 64,
        receipt_id="f" * 64,
        reset_manifest_sha256="1" * 64,
        binary_sha256="a" * 64,
        supervisor_sha256="b" * 64,
        source_commit="c" * 40,
        restart_generation="9" * 64,
    )
    bundle = SimpleNamespace(
        root=Path("/bundle"),
        bundle_bytes=1,
        free_bytes=MODULE.DEFAULT_MINIMUM_FREE_BYTES,
        fsync_latency_ms=1.0,
        release=SimpleNamespace(
            release_attestation_sha256="d" * 64,
            manifest_sha256="e" * 64,
            release_policy_sha256="f" * 64,
            tree_sha256="1" * 64,
        ),
    )
    sources = SimpleNamespace(
        binary_sha256="a" * 64,
        supervisor_sha256="b" * 64,
    )
    cohort = tuple(
        SimpleNamespace(
            path=Path(f"/Library/LaunchDaemons/{label}.plist"),
            managed=SimpleNamespace(child_was_present=True),
        )
        for label in MODULE.LABELS
    )
    monkeypatch.setattr(MODULE, "validate_bundle", lambda *args, **kwargs: bundle)
    monkeypatch.setattr(MODULE, "validate_sources", lambda *args, **kwargs: sources)
    monkeypatch.setattr(
        MODULE,
        "verify_deployment_admission",
        lambda _args: (events.append("admission-verify") or admission),
    )
    monkeypatch.setattr(MODULE, "require_inputs_match_admission", lambda *args: None)
    monkeypatch.setattr(
        MODULE,
        "require_admission_archive_unchanged",
        lambda _admission: events.append("archive-recheck"),
    )
    monkeypatch.setattr(
        MODULE,
        "consume_admission_receipt",
        lambda *_args: pytest.fail("dry run consumed an admission receipt"),
    )
    monkeypatch.setattr(
        MODULE,
        "capture_old_cohort",
        lambda _ops, *, allow_absent_child: (events.append("capture") or cohort),
    )
    monkeypatch.setattr(
        MODULE,
        "apply_reset",
        lambda *args, **kwargs: pytest.fail("dry run called apply_reset"),
    )
    monkeypatch.setattr(
        MODULE,
        "exclusive_deployment_lock",
        lambda: pytest.fail("dry run acquired the deployment lock"),
    )
    args = argparse.Namespace(
        bundle=Path("/bundle"),
        binary=Path("/binary"),
        supervisor=Path("/supervisor"),
        admission_archive=Path("/candidate.tar.gz"),
        admission_authority_dir=Path("/authority"),
        supervisor_python=MODULE.DEFAULT_SUPERVISOR_PYTHON,
        expected_source_commit="c" * 40,
        expected_cargo_lock_sha256="d" * 64,
        expected_workspace_source_manifest_sha256="e" * 64,
        expected_receipt_id="f" * 64,
        trusted_signing_fingerprint="1" * 64,
        release_manifest_verifier=Path("/sorafs-validate"),
        trusted_release_manifest_verifier_sha256="2" * 64,
        health_timeout_seconds=240,
        minimum_free_bytes=MODULE.DEFAULT_MINIMUM_FREE_BYTES,
        maximum_fsync_latency_ms=250,
        allow_absent_old_child=False,
        apply=False,
    )

    report = MODULE.execute(args, ops=MODULE.SystemOps())
    assert report["mode"] == "verified-read-only-dry-run"
    assert report["applied"] is False
    assert report["admission_receipt_consumed"] is False
    assert events == ["admission-verify", "capture", "archive-recheck"]
    assert report["qualification_seal"] == str(MODULE.qualification_seal_path("1" * 64))


@pytest.mark.parametrize("apply", [False, True], ids=("dry-run", "apply"))
def test_admission_failure_precedes_every_deployment_preflight(
    monkeypatch: pytest.MonkeyPatch,
    apply: bool,
) -> None:
    events: list[str] = []
    monkeypatch.setattr(MODULE.os, "geteuid", lambda: 0)

    def reject_admission(_args):
        events.append("admission-verify")
        raise MODULE.DeploymentError("injected admission refusal")

    monkeypatch.setattr(MODULE, "verify_deployment_admission", reject_admission)
    monkeypatch.setattr(
        MODULE,
        "validate_bundle",
        lambda *_args, **_kwargs: pytest.fail("bundle preflight preceded admission"),
    )
    args = argparse.Namespace(
        bundle=Path("/bundle"),
        binary=Path("/binary"),
        supervisor=Path("/supervisor"),
        admission_archive=Path("/candidate.tar.gz"),
        admission_authority_dir=Path("/authority"),
        supervisor_python=MODULE.DEFAULT_SUPERVISOR_PYTHON,
        expected_source_commit="c" * 40,
        expected_cargo_lock_sha256="d" * 64,
        expected_workspace_source_manifest_sha256="e" * 64,
        expected_receipt_id="f" * 64,
        trusted_signing_fingerprint="1" * 64,
        release_manifest_verifier=Path("/sorafs-validate"),
        trusted_release_manifest_verifier_sha256="2" * 64,
        health_timeout_seconds=240,
        minimum_free_bytes=MODULE.DEFAULT_MINIMUM_FREE_BYTES,
        maximum_fsync_latency_ms=250,
        allow_absent_old_child=False,
        apply=apply,
    )

    with pytest.raises(MODULE.DeploymentError, match="admission refusal"):
        MODULE.execute(args, ops=MODULE.SystemOps())

    assert events == ["admission-verify"]


def test_apply_lock_spans_old_cohort_capture_and_rollout(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    events: list[str] = []
    admission = SimpleNamespace(
        archive_sha256="0" * 64,
        receipt_id="f" * 64,
        reset_manifest_sha256="1" * 64,
        binary_sha256="a" * 64,
        supervisor_sha256="b" * 64,
        source_commit="c" * 40,
        restart_generation="9" * 64,
    )
    bundle = SimpleNamespace()
    sources = SimpleNamespace()
    cohort = tuple(object() for _ in range(MODULE.PEER_COUNT))
    monkeypatch.setattr(MODULE.os, "geteuid", lambda: 0)
    monkeypatch.setattr(MODULE, "validate_bundle", lambda *args, **kwargs: bundle)
    monkeypatch.setattr(MODULE, "validate_sources", lambda *args, **kwargs: sources)
    monkeypatch.setattr(
        MODULE,
        "verify_deployment_admission",
        lambda _args: (events.append("admission-verify") or admission),
    )
    monkeypatch.setattr(
        MODULE,
        "require_inputs_match_admission",
        lambda *args: events.append("bind-inputs"),
    )
    monkeypatch.setattr(
        MODULE,
        "require_admission_bound_inputs_unchanged",
        lambda *args: events.append("recheck-inputs"),
    )
    monkeypatch.setattr(
        MODULE,
        "capture_old_cohort",
        lambda _ops, *, allow_absent_child: (
            events.append(f"capture:{allow_absent_child}") or cohort
        ),
    )
    def apply(*_args, **kwargs):
        events.append("apply")
        kwargs["rollout_starter"]()
        return {"applied": True}

    monkeypatch.setattr(MODULE, "apply_reset", apply)

    @contextlib.contextmanager
    def consume(_admission):
        events.append("consume-enter")
        transaction = SimpleNamespace(
            mark_rollout_started=lambda: events.append("rollout-start")
        )
        try:
            yield transaction
        finally:
            events.append("consume-exit")

    @contextlib.contextmanager
    def lock():
        events.append("lock-enter")
        try:
            yield
        finally:
            events.append("lock-exit")

    monkeypatch.setattr(MODULE, "exclusive_deployment_lock", lock)
    monkeypatch.setattr(MODULE, "consume_admission_receipt", consume)
    args = argparse.Namespace(
        bundle=Path("/bundle"),
        binary=Path("/binary"),
        supervisor=Path("/supervisor"),
        admission_archive=Path("/candidate.tar.gz"),
        admission_authority_dir=Path("/authority"),
        supervisor_python=MODULE.DEFAULT_SUPERVISOR_PYTHON,
        expected_source_commit="c" * 40,
        expected_cargo_lock_sha256="d" * 64,
        expected_workspace_source_manifest_sha256="e" * 64,
        expected_receipt_id="f" * 64,
        trusted_signing_fingerprint="1" * 64,
        release_manifest_verifier=Path("/sorafs-validate"),
        trusted_release_manifest_verifier_sha256="2" * 64,
        health_timeout_seconds=240,
        minimum_free_bytes=MODULE.DEFAULT_MINIMUM_FREE_BYTES,
        maximum_fsync_latency_ms=250,
        allow_absent_old_child=True,
        apply=True,
    )

    assert MODULE.execute(args, ops=MODULE.SystemOps()) == {
        "admission_archive_sha256": "0" * 64,
        "admission_receipt_consumed": True,
        "admission_receipt_id": "f" * 64,
        "applied": True,
    }
    assert events == [
        "admission-verify",
        "bind-inputs",
        "lock-enter",
        "admission-verify",
        "recheck-inputs",
        "capture:True",
        "recheck-inputs",
        "consume-enter",
        "apply",
        "rollout-start",
        "consume-exit",
        "lock-exit",
    ]


def _receipt_transaction_plan(tmp_path: Path) -> MODULE.AdmissionPlan:
    archive = tmp_path / "candidate.tar.gz"
    _write(archive, b"signed candidate archive")
    ledger = tmp_path / "rollout-admission-replay-v1.json"
    ledger.write_bytes(MODULE.rollout_admission.canonical_replay_ledger_bytes([]))
    return MODULE.AdmissionPlan(
        archive=archive,
        archive_state=MODULE._stable_admission_file(archive, "test archive"),
        authority_dir=tmp_path,
        replay_ledger=ledger,
        receipt_id="a" * 64,
        archive_sha256=hashlib.sha256(archive.read_bytes()).hexdigest(),
        source_commit="b" * 40,
        cargo_lock_sha256="c" * 64,
        workspace_source_manifest_sha256="d" * 64,
        reset_manifest_sha256="e" * 64,
        binary_sha256="f" * 64,
        supervisor_sha256="1" * 64,
        validator_config_sha256=tuple(
            (slug, f"{index}" * 64)
            for index, slug in enumerate(MODULE.SLUGS, start=2)
        ),
        restart_generation="6" * 64,
        signer_fingerprint_sha256="7" * 64,
        release_manifest_verifier_sha256="8" * 64,
    )


def _use_unprivileged_transaction_ledger(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr(
        MODULE,
        "require_protected_replay_ledger",
        MODULE.rollout_admission.load_replay_ledger,
    )
    monkeypatch.setattr(
        MODULE,
        "atomic_replace_owned",
        lambda path, body, **_kwargs: path.write_bytes(body),
    )


def test_receipt_consumption_restores_exact_ledger_when_rollout_does_not_begin(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    admission = _receipt_transaction_plan(tmp_path)
    _use_unprivileged_transaction_ledger(monkeypatch)
    prior = admission.replay_ledger.read_bytes()

    with pytest.raises(MODULE.DeploymentError, match="injected pre-cutover failure"):
        with MODULE.consume_admission_receipt(admission):
            assert admission.receipt_id in MODULE.rollout_admission.load_replay_ledger(
                admission.replay_ledger
            ).consumed_receipt_ids
            raise MODULE.DeploymentError("injected pre-cutover failure")

    assert admission.replay_ledger.read_bytes() == prior


def test_receipt_consumption_remains_committed_after_rollout_begins(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    admission = _receipt_transaction_plan(tmp_path)
    _use_unprivileged_transaction_ledger(monkeypatch)

    with pytest.raises(MODULE.DeploymentError, match="injected post-cutover failure"):
        with MODULE.consume_admission_receipt(admission) as transaction:
            transaction.mark_rollout_started()
            raise MODULE.DeploymentError("injected post-cutover failure")

    consumed = MODULE.rollout_admission.load_replay_ledger(
        admission.replay_ledger
    ).consumed_receipt_ids
    assert consumed == (admission.receipt_id,)


def test_successful_receipt_transaction_rechecks_committed_ledger(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    admission = _receipt_transaction_plan(tmp_path)
    _use_unprivileged_transaction_ledger(monkeypatch)

    with MODULE.consume_admission_receipt(admission) as transaction:
        transaction.mark_rollout_started()

    assert MODULE.rollout_admission.load_replay_ledger(
        admission.replay_ledger
    ).consumed_receipt_ids == (admission.receipt_id,)


def test_receipt_consumption_cannot_succeed_without_rollout_start(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    admission = _receipt_transaction_plan(tmp_path)
    _use_unprivileged_transaction_ledger(monkeypatch)
    prior = admission.replay_ledger.read_bytes()

    with pytest.raises(MODULE.DeploymentError, match="without beginning"):
        with MODULE.consume_admission_receipt(admission):
            pass

    assert admission.replay_ledger.read_bytes() == prior


def test_rollout_start_rejects_removed_receipt_and_preserves_prior_ledger(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    admission = _receipt_transaction_plan(tmp_path)
    _use_unprivileged_transaction_ledger(monkeypatch)
    prior = admission.replay_ledger.read_bytes()

    with pytest.raises(MODULE.DeploymentError, match="changed before rollout"):
        with MODULE.consume_admission_receipt(admission) as transaction:
            admission.replay_ledger.write_bytes(prior)
            transaction.mark_rollout_started()

    assert admission.replay_ledger.read_bytes() == prior


def test_unstarted_receipt_rollback_refuses_foreign_ledger_change(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    admission = _receipt_transaction_plan(tmp_path)
    _use_unprivileged_transaction_ledger(monkeypatch)
    foreign_receipt = "b" * 64

    with pytest.raises(MODULE.DeploymentError, match="receipt rollback failed"):
        with MODULE.consume_admission_receipt(admission):
            admission.replay_ledger.write_bytes(
                MODULE.rollout_admission.canonical_replay_ledger_bytes(
                    [admission.receipt_id, foreign_receipt]
                )
            )
            raise MODULE.DeploymentError("injected failure after foreign mutation")

    assert MODULE.rollout_admission.load_replay_ledger(
        admission.replay_ledger
    ).consumed_receipt_ids == (admission.receipt_id, foreign_receipt)


def test_receipt_consumption_rejects_replay_under_lock(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    admission = _receipt_transaction_plan(tmp_path)
    admission.replay_ledger.write_bytes(
        MODULE.rollout_admission.canonical_replay_ledger_bytes(
            [admission.receipt_id]
        )
    )
    _use_unprivileged_transaction_ledger(monkeypatch)

    with pytest.raises(MODULE.DeploymentError, match="already consumed"):
        with MODULE.consume_admission_receipt(admission):
            pytest.fail("replayed receipt entered deployment transaction")


def test_receipt_consumption_rejects_ledger_capacity_before_publication(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    admission = _receipt_transaction_plan(tmp_path)
    _use_unprivileged_transaction_ledger(monkeypatch)
    prior = admission.replay_ledger.read_bytes()
    consumed = MODULE.rollout_admission.canonical_replay_ledger_bytes(
        [admission.receipt_id]
    )
    assert len(prior) < len(consumed)
    monkeypatch.setattr(
        MODULE.rollout_admission,
        "MAX_JSON_BYTES",
        len(consumed) - 1,
    )

    with pytest.raises(MODULE.DeploymentError, match="no capacity"):
        with MODULE.consume_admission_receipt(admission):
            pytest.fail("oversized replay ledger was published")

    assert admission.replay_ledger.read_bytes() == prior


def test_archive_substitution_is_rejected_before_rollout(tmp_path: Path) -> None:
    admission = _receipt_transaction_plan(tmp_path)
    replacement = tmp_path / "replacement.tar.gz"
    _write(replacement, b"signed candidate archive")
    os.replace(replacement, admission.archive)

    with pytest.raises(MODULE.DeploymentError, match="substituted"):
        MODULE.require_admission_archive_unchanged(admission)


def test_receipt_config_binding_rejects_one_peer_substitution(tmp_path: Path) -> None:
    admission = _receipt_transaction_plan(tmp_path)
    peers = tuple(
        SimpleNamespace(slug=slug, config_sha256=digest)
        for slug, digest in admission.validator_config_sha256
    )
    peers = (
        SimpleNamespace(slug=peers[0].slug, config_sha256="9" * 64),
        *peers[1:],
    )
    bundle = SimpleNamespace(
        manifest_sha256=admission.reset_manifest_sha256,
        manifest={"source_commit": admission.source_commit},
        peers=peers,
    )
    sources = SimpleNamespace(
        binary_sha256=admission.binary_sha256,
        supervisor_sha256=admission.supervisor_sha256,
    )

    with pytest.raises(MODULE.DeploymentError, match="do not match"):
        MODULE.require_inputs_match_admission(bundle, sources, admission)


def test_under_lock_recheck_rejects_python_runtime_identity_drift(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    binary = Path("/candidate/irohad")
    supervisor = Path("/candidate/supervisor.py")
    runtime = Path("/Library/Developer/CommandLineTools/Python.app/Python")
    stable = SimpleNamespace(
        st_dev=1,
        st_ino=2,
        st_mode=stat.S_IFREG | 0o555,
        st_uid=0,
        st_gid=0,
        st_nlink=1,
        st_size=3,
        st_mtime_ns=4,
        st_ctime_ns=5,
    )
    changed = copy.copy(stable)
    changed.st_ino = 9
    sources = MODULE.SourcePlan(
        binary=binary,
        binary_sha256="a" * 64,
        supervisor=supervisor,
        supervisor_sha256="b" * 64,
        python=runtime,
        python_identity=MODULE.metadata_identity(stable),
    )
    admission = SimpleNamespace(
        binary_sha256=sources.binary_sha256,
        supervisor_sha256=sources.supervisor_sha256,
    )
    monkeypatch.setattr(MODULE, "require_bundle_runtime_unchanged", lambda _bundle: None)
    monkeypatch.setattr(
        MODULE,
        "sha256_regular",
        lambda path, _maximum: (
            sources.binary_sha256 if path == binary else sources.supervisor_sha256,
            stable,
        ),
    )
    monkeypatch.setattr(
        MODULE,
        "require_root_controlled_file",
        lambda path, *, executable: changed,
    )

    with pytest.raises(MODULE.DeploymentError, match="Python changed"):
        MODULE.require_admission_bound_inputs_unchanged(
            SimpleNamespace(), sources, admission
        )


def test_exclusive_deployment_lock_refuses_contention(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    lock_path = tmp_path / "deploy.lock"
    _write(lock_path, b"")
    real_fstat = os.fstat

    def root_fstat(descriptor: int) -> SimpleNamespace:
        info = real_fstat(descriptor)
        return SimpleNamespace(
            st_mode=info.st_mode,
            st_nlink=info.st_nlink,
            st_uid=0,
            st_gid=0,
        )

    def contended_flock(_descriptor: int, operation: int) -> None:
        if operation & MODULE.fcntl.LOCK_NB:
            raise BlockingIOError

    monkeypatch.setattr(MODULE, "DEPLOYMENT_LOCK", lock_path)
    monkeypatch.setattr(MODULE, "ensure_root_directory", lambda *args, **kwargs: None)
    monkeypatch.setattr(MODULE.os, "fstat", root_fstat)
    monkeypatch.setattr(MODULE.fcntl, "flock", contended_flock)

    with pytest.raises(MODULE.DeploymentError, match="holds the deployment lock"):
        with MODULE.exclusive_deployment_lock():
            pytest.fail("contended lock was acquired")


def test_headroom_is_required_on_every_distinct_filesystem(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    first = SimpleNamespace(
        stat=lambda: SimpleNamespace(st_dev=11),
        name="first",
    )
    second = SimpleNamespace(
        stat=lambda: SimpleNamespace(st_dev=22),
        name="second",
    )
    roots = {Path("/first"): first, Path("/second"): second}
    monkeypatch.setattr(MODULE, "existing_ancestor", lambda path: roots[path])
    monkeypatch.setattr(
        MODULE.shutil,
        "disk_usage",
        lambda path: SimpleNamespace(free=20_000 if path is first else 9_999),
    )

    with pytest.raises(MODULE.DeploymentError, match="device 22"):
        MODULE.require_filesystem_headroom([Path("/first"), Path("/second")], 10_000)


class _RollbackOps:
    def __init__(
        self,
        snapshots: tuple[MODULE.PlistSnapshot, ...],
        *,
        fail_bootout_label: str | None = None,
    ) -> None:
        self.loaded = set(MODULE.LABELS)
        self.calls: list[tuple[str, str]] = []
        self.fail_bootout_label = fail_bootout_label
        self.supervisor_pids = {
            snapshot.path.stem: 40 + index for index, snapshot in enumerate(snapshots)
        }
        self.processes: dict[int, MODULE.ProcessInfo] = {}
        for index, snapshot in enumerate(snapshots):
            supervisor_pid = self.supervisor_pids[snapshot.path.stem]
            child_pid = 140 + index
            self.processes[supervisor_pid] = MODULE.ProcessInfo(
                pid=supervisor_pid,
                ppid=1,
                uid=snapshot.managed.supervisor_uid,
                argv=snapshot.managed.supervisor_argv,
            )
            self.processes[child_pid] = MODULE.ProcessInfo(
                pid=child_pid,
                ppid=supervisor_pid,
                uid=snapshot.managed.child_uid,
                argv=snapshot.managed.child_argv,
            )

    def launchd_print(self, label: str) -> str | None:
        return (
            f"\tpid = {self.supervisor_pids[label]}\n" if label in self.loaded else None
        )

    def bootout(self, label: str) -> None:
        self.calls.append(("bootout", label))
        self.loaded.discard(label)
        if label == self.fail_bootout_label:
            raise MODULE.DeploymentError("injected bootout failure")

    def bootstrap(self, path: Path) -> None:
        self.calls.append(("bootstrap", path.stem))
        self.loaded.add(path.stem)

    def inspect_process(self, pid: int) -> MODULE.ProcessInfo:
        return self.processes[pid]

    def child_pids(self, parent_pid: int) -> tuple[int, ...]:
        return tuple(
            sorted(
                process.pid
                for process in self.processes.values()
                if process.ppid == parent_pid
            )
        )


def _rollback_snapshots(tmp_path: Path) -> tuple[MODULE.PlistSnapshot, ...]:
    snapshots: list[MODULE.PlistSnapshot] = []
    for index, label in enumerate(MODULE.LABELS):
        pid_file = tmp_path / f"{label}.pid"
        _write(pid_file, f"{140 + index}\n".encode())
        binary = f"/old/bin/irohad-{index}"
        config = f"/old/config-{index}.toml"
        supervisor_argv = (
            "/usr/bin/python3",
            "/old/taira_peer_supervisor.py",
            "--binary",
            binary,
            "--config",
            config,
            "--pid-file",
            str(pid_file),
        )
        managed = MODULE.OldManagedIdentity(
            supervisor_uid=os.getuid(),
            supervisor_argv=supervisor_argv,
            child_uid=os.getuid(),
            child_argv=(binary, "--sora", "--config", config),
            pid_file=pid_file,
            pid_file_gid=os.getgid(),
            child_was_present=True,
        )
        snapshots.append(
            MODULE.PlistSnapshot(
                path=tmp_path / f"{label}.plist",
                body=f"old-{label}".encode(),
                mode=0o644,
                uid=0,
                gid=0,
                managed=managed,
            )
        )
    return tuple(snapshots)


def test_rollback_unloads_and_restores_the_whole_four_job_cohort(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    snapshots = _rollback_snapshots(tmp_path)
    restored: list[str] = []
    monkeypatch.setattr(
        MODULE,
        "atomic_replace_owned",
        lambda path, body, **kwargs: restored.append(path.stem),
    )
    ops = _RollbackOps(snapshots)

    MODULE.rollback_cohort(snapshots, ops)  # type: ignore[arg-type]

    assert restored == list(MODULE.LABELS)
    assert [label for action, label in ops.calls if action == "bootout"] == list(
        MODULE.LABELS
    )
    assert [label for action, label in ops.calls if action == "bootstrap"] == list(
        MODULE.LABELS
    )
    assert ops.loaded == set(MODULE.LABELS)


def test_rollback_attempts_full_restore_after_injected_bootout_failure(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    snapshots = _rollback_snapshots(tmp_path)
    restored: list[str] = []
    monkeypatch.setattr(
        MODULE,
        "atomic_replace_owned",
        lambda path, body, **kwargs: restored.append(path.stem),
    )
    ops = _RollbackOps(snapshots, fail_bootout_label=MODULE.LABELS[1])

    with pytest.raises(MODULE.DeploymentError, match="rollback was incomplete"):
        MODULE.rollback_cohort(snapshots, ops)  # type: ignore[arg-type]

    assert restored == list(MODULE.LABELS)
    assert [label for action, label in ops.calls if action == "bootstrap"] == list(
        MODULE.LABELS
    )


def test_cli_defaults_match_the_audited_operator_contract() -> None:
    args = MODULE.build_parser().parse_args(
        [
            "--bundle",
            "/bundle",
            "--binary",
            "/binary",
            "--supervisor",
            "/supervisor",
            "--admission-archive",
            "/candidate.tar.gz",
            "--admission-authority-dir",
            "/authority",
            "--expected-source-commit",
            "c" * 40,
            "--expected-cargo-lock-sha256",
            "d" * 64,
            "--expected-workspace-source-manifest-sha256",
            "e" * 64,
            "--expected-receipt-id",
            "f" * 64,
            "--trusted-signing-fingerprint",
            "1" * 64,
            "--release-manifest-verifier",
            "/sorafs-validate",
            "--trusted-release-manifest-verifier-sha256",
            "2" * 64,
        ]
    )
    assert args.health_timeout_seconds == 240
    assert args.minimum_free_bytes == 17_179_869_184
    assert args.maximum_fsync_latency_ms == 250
    assert args.supervisor_python == MODULE.DEFAULT_SUPERVISOR_PYTHON
    assert not hasattr(args, "restart_generation")
    assert not hasattr(args, "expected_binary_sha256")
    assert not hasattr(args, "expected_supervisor_sha256")
    assert args.allow_absent_old_child is False
    assert args.allow_framework_python_argv0_rewrite is False
    assert args.apply is False
