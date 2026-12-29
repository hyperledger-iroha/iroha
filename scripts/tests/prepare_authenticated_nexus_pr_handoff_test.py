"""Tests for the network-free external Nexus qualification handoff."""

from __future__ import annotations

from contextlib import contextmanager
from copy import deepcopy
import hashlib
import importlib.util
import json
import marshal
import os
from pathlib import Path
import shutil
import subprocess
import struct
import sys
from types import SimpleNamespace
from typing import Any, Callable, Dict, Optional

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "scripts"
sys.path.insert(0, str(SCRIPTS))
import authenticated_nexus_handoff as CONTRACT  # noqa: E402
import authenticated_source_identity as SOURCE_IDENTITY  # noqa: E402
import prepare_authenticated_nexus_pr_handoff as MODULE  # noqa: E402


def _git(root: Path, *arguments: str) -> str:
    return subprocess.check_output(
        ["git", *arguments], cwd=root, text=True, stderr=subprocess.STDOUT
    ).strip()


def _commit(root: Path) -> str:
    _git(root, "init", "-q")
    _git(root, "add", "--all")
    _git(
        root,
        "-c",
        "user.name=Nexus Test",
        "-c",
        "user.email=nexus@example.invalid",
        "commit",
        "-q",
        "-m",
        "fixture",
    )
    return _git(root, "rev-parse", "HEAD")


def _pending(source_payloads: Dict[str, bytes]) -> Dict[str, Any]:
    pending = json.loads((ROOT / CONTRACT.PENDING_PATH).read_text(encoding="utf-8"))
    for item in pending["suites"].values():
        item["source_files"] = {
            relative: {
                "bytes": len(source_payloads[relative]),
                "sha256": hashlib.sha256(source_payloads[relative]).hexdigest(),
            }
            for relative in sorted(item["source_files"])
        }
    CONTRACT.validate_pending_template(pending)
    return pending


def _qualified(
    pending: Dict[str, Any], source_commit: str, source_sha256: str
) -> Dict[str, Any]:
    suites: Dict[str, Any] = {}
    for index, suite in enumerate(CONTRACT.SUITES, start=1):
        expected = pending["suites"][suite]
        tree = {
            "bytes": 1,
            "files": 1,
            "records": 1,
            "sha256": str(index) * 64,
        }
        tools = {
            name: {
                "bytes": 1,
                "relative_path": relative,
                "sha256": str(index + 2) * 64,
            }
            for name, relative in CONTRACT.TOOL_PATHS.items()
        }
        suites[suite] = {
            "cargo_cache": {"tree": deepcopy(tree)},
            "cargo_lock": {"bytes": 1, "sha256": str(index + 4) * 64},
            "contract": deepcopy(expected["contract"]),
            "input_bundle": {
                "artifact_id": str(index * 101),
                "bytes": 1,
                "name": CONTRACT.BUNDLE_NAMES[suite],
                "sha256": str(index + 6) * 64,
            },
            "required_source_commit": source_commit,
            "reviewed_by": "independent-reviewer",
            "source_files": deepcopy(expected["source_files"]),
            "toolchain": {
                "host": CONTRACT.REQUIRED_HOST,
                "release": CONTRACT.REQUIRED_RUST_RELEASE,
                "root": "toolchain",
                "tools": tools,
                "tree": deepcopy(tree),
            },
            "workspace_source_manifest_sha256": source_sha256,
        }
    document = {
        "qualification": "qualified",
        "reason": CONTRACT.QUALIFIED_REASON,
        "schema_version": CONTRACT.QUALIFICATION_SCHEMA_VERSION,
        "suites": suites,
    }
    CONTRACT.validate_qualified_overlay(document, pending)
    return document


def _write_json(path: Path, document: Dict[str, Any]) -> bytes:
    payload = (
        json.dumps(document, indent=2, sort_keys=True, allow_nan=False) + "\n"
    ).encode("utf-8")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(payload)
    return payload


def _copy_control_modules(
    control: Path, *, skip: Optional[str] = None
) -> None:
    for relative in MODULE.CONTROL_TRACKED_FILES:
        if relative in {CONTRACT.PENDING_PATH, skip}:
            continue
        destination = control / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, destination)


def _fixture(tmp_path: Path) -> SimpleNamespace:
    source_paths = {
        relative
        for item in json.loads(
            (ROOT / CONTRACT.PENDING_PATH).read_text(encoding="utf-8")
        )["suites"].values()
        for relative in item["source_files"]
    }
    source_payloads = {
        relative: ("fixture:" + relative + "\n").encode("utf-8")
        for relative in source_paths
    }
    pending = _pending(source_payloads)

    control = tmp_path / "control"
    (control / "ci").mkdir(parents=True)
    (control / ".gitignore").write_text("Cargo.lock\n", encoding="utf-8")
    _copy_control_modules(control)
    _write_json(control / CONTRACT.PENDING_PATH, pending)
    control_commit = _commit(control)

    source = tmp_path / "source"
    source.mkdir()
    (source / ".gitignore").write_text("Cargo.lock\n", encoding="utf-8")
    for relative, payload in source_payloads.items():
        destination = source / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_bytes(payload)
    source_commit = _commit(source)
    source_document = SOURCE_IDENTITY.source_identity_document(source, source_commit)
    source_sha256 = source_document["workspace_source_manifest"]["sha256"]

    qualified = _qualified(pending, source_commit, source_sha256)
    qualification = tmp_path / "external" / "nexus-qualified.json"
    qualification_payload = _write_json(qualification, qualified)
    output_parent = tmp_path / "handoff"
    output_parent.mkdir(mode=0o700)
    output = output_parent / "nexus-handoff.json"
    return SimpleNamespace(
        control=control,
        control_commit=control_commit,
        source=source,
        source_commit=source_commit,
        source_sha256=source_sha256,
        pending=pending,
        qualified=qualified,
        qualification=qualification,
        qualification_payload=qualification_payload,
        output=output,
    )


def _arguments(fixture: SimpleNamespace, **overrides: Any) -> list[str]:
    values: Dict[str, Any] = {
        "suite": "cross-lane",
        "control_root": fixture.control,
        "control_commit": fixture.control_commit,
        "source_root": fixture.source,
        "source_commit": fixture.source_commit,
        "external_qualification": fixture.qualification,
        "qualification_artifact_id": "303",
        "qualification_bytes": str(len(fixture.qualification_payload)),
        "qualification_sha256": hashlib.sha256(
            fixture.qualification_payload
        ).hexdigest(),
        "out": fixture.output,
    }
    values.update(overrides)
    arguments = []
    for key, value in values.items():
        arguments.extend(("--" + key.replace("_", "-"), str(value)))
    return arguments


def _replace_qualification(
    fixture: SimpleNamespace,
    mutate: Callable[[Dict[str, Any]], None],
) -> list[str]:
    document = deepcopy(fixture.qualified)
    mutate(document)
    payload = _write_json(fixture.qualification, document)
    fixture.qualification_payload = payload
    return _arguments(fixture)


def _run(
    fixture: SimpleNamespace,
    monkeypatch: pytest.MonkeyPatch,
    arguments: Optional[list[str]] = None,
) -> int:
    monkeypatch.setattr(MODULE, "CONTROL_SCRIPT_ROOT", fixture.control)
    monkeypatch.setattr(MODULE, "_require_control_modules", lambda _root: None)
    monkeypatch.setattr(
        MODULE,
        "_require_late_control_modules",
        lambda _root, _source_helper, _profile: None,
    )

    @contextmanager
    def existing_modules(_held_files: Dict[str, Any]) -> Any:
        yield SOURCE_IDENTITY

    monkeypatch.setattr(
        MODULE, "_execute_authenticated_control_modules", existing_modules
    )
    return MODULE.main(arguments or _arguments(fixture))


class _FakePipe:
    def __init__(self, payload: bytes) -> None:
        self.payload = payload
        self.closed = False

    def read(self, maximum: int) -> bytes:
        chunk = self.payload[:maximum]
        self.payload = self.payload[maximum:]
        return chunk

    def close(self) -> None:
        self.closed = True


class _FakeChild:
    def __init__(self, payload: bytes, returncode: int) -> None:
        self.stdout = _FakePipe(payload)
        self.final_returncode = returncode
        self.returncode: Optional[int] = None
        self.killed = False
        self.wait_calls = 0

    def poll(self) -> Optional[int]:
        return self.returncode

    def kill(self) -> None:
        self.killed = True
        self.returncode = -9

    def wait(self) -> int:
        self.wait_calls += 1
        if self.returncode is None:
            self.returncode = self.final_returncode
        return self.returncode


def test_bounded_child_output_kills_and_reaps_oversized_child(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    child = _FakeChild(b"x" * 9, 0)
    monkeypatch.setattr(
        MODULE.subprocess, "Popen", lambda *_args, **_kwargs: child
    )
    with pytest.raises(ValueError, match="exceeds its byte limit"):
        MODULE._bounded_child_output(
            ["git"],
            cwd=tmp_path,
            environment={},
            maximum=8,
            label="test Git",
        )
    assert child.killed
    assert child.wait_calls == 1
    assert child.stdout.closed


def test_bounded_child_output_reaps_nonzero_child_without_kill(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    child = _FakeChild(b"bounded failure\n", 7)
    monkeypatch.setattr(
        MODULE.subprocess, "Popen", lambda *_args, **_kwargs: child
    )
    with pytest.raises(subprocess.CalledProcessError) as failure:
        MODULE._bounded_child_output(
            ["git"],
            cwd=tmp_path,
            environment={},
            maximum=64,
            label="test Git",
        )
    assert failure.value.returncode == 7
    assert failure.value.output == b"bounded failure\n"
    assert not child.killed
    assert child.wait_calls == 1
    assert child.stdout.closed


def test_control_modules_resolve_from_the_real_control_checkout() -> None:
    MODULE._require_control_modules(ROOT)
    MODULE._require_late_control_modules(
        ROOT, SOURCE_IDENTITY, SOURCE_IDENTITY._profile_module()
    )


@pytest.mark.parametrize("startup_flags", ((), ("-I",), ("-S",)))
def test_unisolated_entrypoint_fails_before_local_bootstrap(
    tmp_path: Path, startup_flags: tuple[str, ...]
) -> None:
    scripts = tmp_path / "scripts"
    scripts.mkdir()
    for name in (
        "authenticated_nexus_handoff.py",
        "prepare_authenticated_nexus_pr_handoff.py",
    ):
        shutil.copy2(SCRIPTS / name, scripts / name)
    marker = tmp_path / "startup-shadow-executed"
    (scripts / "sitecustomize.py").write_text(
        "open(" + repr(str(marker)) + ", 'w').write('unsafe')\n",
        encoding="utf-8",
    )
    result = subprocess.run(
        [
            sys.executable,
            *startup_flags,
            str(scripts / "prepare_authenticated_nexus_pr_handoff.py"),
            "--help",
        ],
        cwd=tmp_path,
        capture_output=True,
        text=True,
        timeout=20,
        check=False,
    )
    assert result.returncode == 2
    assert "requires CPython -I -S" in result.stderr
    assert not marker.exists()
    assert not (scripts / "__pycache__").exists()


def test_isolated_entrypoint_ignores_startup_shadows_and_bytecode(
    tmp_path: Path,
) -> None:
    scripts = tmp_path / "scripts"
    scripts.mkdir()
    for name in (
        "authenticated_nexus_handoff.py",
        "prepare_authenticated_nexus_pr_handoff.py",
    ):
        shutil.copy2(SCRIPTS / name, scripts / name)
    shadow_marker = tmp_path / "stdlib-shadow-executed"
    (scripts / "secrets.py").write_text(
        "open(" + repr(str(shadow_marker)) + ", 'w').write('unsafe')\n",
        encoding="utf-8",
    )
    attacker = tmp_path / "attacker"
    attacker.mkdir()
    site_marker = tmp_path / "sitecustomize-executed"
    (attacker / "sitecustomize.py").write_text(
        "open(" + repr(str(site_marker)) + ", 'w').write('unsafe')\n",
        encoding="utf-8",
    )
    environment = dict(os.environ)
    environment.pop("PYTHONDONTWRITEBYTECODE", None)
    environment.pop("PYTHONPYCACHEPREFIX", None)
    environment["PYTHONPATH"] = str(attacker)
    result = subprocess.run(
        [
            sys.executable,
            "-I",
            "-S",
            str(scripts / "prepare_authenticated_nexus_pr_handoff.py"),
            "--help",
        ],
        cwd=tmp_path,
        env=environment,
        capture_output=True,
        text=True,
        timeout=20,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    assert "python3 -I -S" in result.stdout
    assert not shadow_marker.exists()
    assert not site_marker.exists()
    assert not (scripts / "__pycache__").exists()


def test_entrypoint_ignores_preexisting_contract_bytecode(tmp_path: Path) -> None:
    scripts = tmp_path / "scripts"
    scripts.mkdir()
    for name in (
        "authenticated_nexus_handoff.py",
        "prepare_authenticated_nexus_pr_handoff.py",
    ):
        shutil.copy2(SCRIPTS / name, scripts / name)
    contract_path = scripts / "authenticated_nexus_handoff.py"
    marker = tmp_path / "contract-pyc-executed"
    malicious = compile(
        "open(" + repr(str(marker)) + ", 'w').write('unsafe')\n",
        str(contract_path),
        "exec",
    )
    metadata = contract_path.stat()
    pyc_path = scripts / "__pycache__" / (
        "authenticated_nexus_handoff." + sys.implementation.cache_tag + ".pyc"
    )
    pyc_path.parent.mkdir(parents=True)
    pyc_payload = (
        importlib.util.MAGIC_NUMBER
        + struct.pack("<III", 0, int(metadata.st_mtime), metadata.st_size)
        + marshal.dumps(malicious)
    )
    pyc_path.write_bytes(pyc_payload)
    environment = dict(os.environ)
    environment.pop("PYTHONDONTWRITEBYTECODE", None)
    environment.pop("PYTHONPYCACHEPREFIX", None)
    result = subprocess.run(
        [
            sys.executable,
            "-I",
            "-S",
            str(scripts / "prepare_authenticated_nexus_pr_handoff.py"),
            "--help",
        ],
        cwd=tmp_path,
        env=environment,
        capture_output=True,
        text=True,
        timeout=20,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    assert not marker.exists()
    assert pyc_path.read_bytes() == pyc_payload


@pytest.mark.parametrize("suite", CONTRACT.SUITES)
def test_prepares_canonical_execution_blocked_handoff(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, suite: str
) -> None:
    fixture = _fixture(tmp_path)
    assert _run(
        fixture,
        monkeypatch,
        _arguments(fixture, suite=suite),
    ) == 0
    payload = fixture.output.read_bytes()
    handoff = json.loads(payload)
    assert payload == CONTRACT.canonical_json_bytes(handoff)
    CONTRACT.validate_handoff(handoff)
    assert handoff["status"] == "blocked"
    assert handoff["blockers"] == ["kernel_write_isolation_unavailable"]
    assert handoff["source"]["commit"] == fixture.source_commit
    assert (
        handoff["source"]["workspace_source_manifest"]["sha256"]
        == fixture.source_sha256
    )
    assert handoff["pending_template"]["relative_path"] == CONTRACT.PENDING_PATH
    assert handoff["external_qualification"]["artifact_id"] == "303"
    assert handoff["selected_suite"]["input_bundle"] == fixture.qualified[
        "suites"
    ][suite]["input_bundle"]
    for field in (
        "cargo_started",
        "network_started",
        "test_started",
        "tools_resolved",
        "workload_started",
    ):
        assert handoff[field] is False
    assert stat_mode(fixture.output) == 0o600


def test_late_modules_execute_from_authenticated_held_bytes(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    monkeypatch.setattr(MODULE, "CONTROL_SCRIPT_ROOT", fixture.control)
    monkeypatch.setattr(MODULE, "_require_control_modules", lambda _root: None)
    assert MODULE.main(_arguments(fixture)) == 0
    assert fixture.output.exists()
    assert not (fixture.control / "scripts/__pycache__").exists()


def stat_mode(path: Path) -> int:
    return path.stat().st_mode & 0o777


def test_pending_is_loaded_before_q_and_invalid_q_starts_no_git(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    fixture.qualification.write_bytes(
        b'{"qualification":"qualified","qualification":"qualified"}\n'
    )
    payload = fixture.qualification.read_bytes()
    arguments = _arguments(
        fixture,
        qualification_bytes=str(len(payload)),
        qualification_sha256=hashlib.sha256(payload).hexdigest(),
    )
    calls = []

    def forbidden(*_args: Any, **_kwargs: Any) -> Dict[str, Any]:
        calls.append("git")
        raise AssertionError("source helper must remain unreachable")

    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        forbidden,
    )
    monkeypatch.setattr(MODULE, "_require_control_files_tracked", forbidden)
    monkeypatch.setattr(MODULE.subprocess, "Popen", forbidden)
    assert _run(fixture, monkeypatch, arguments) == 2
    assert calls == []
    assert not fixture.output.exists()


@pytest.mark.parametrize(
    "payload",
    (
        b'{"x":NaN}\n',
        b'{"x":Infinity}\n',
        b'[]\n',
    ),
)
def test_external_q_rejects_nonfinite_and_nonobject_without_git(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    payload: bytes,
) -> None:
    fixture = _fixture(tmp_path)
    fixture.qualification.write_bytes(payload)
    calls = []
    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        lambda *_args, **_kwargs: calls.append("git"),
    )
    assert _run(
        fixture,
        monkeypatch,
        _arguments(
            fixture,
            qualification_bytes=str(len(payload)),
            qualification_sha256=hashlib.sha256(payload).hexdigest(),
        ),
    ) == 2
    assert calls == []


def test_deep_external_q_is_a_controlled_pre_git_error(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    payload = b"[" * 2000 + b"0" + b"]" * 2000 + b"\n"
    fixture.qualification.write_bytes(payload)
    calls = []

    def forbidden(*_args: Any, **_kwargs: Any) -> Any:
        calls.append("child")
        raise AssertionError("pre-Q input must not start a child")

    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        forbidden,
    )
    monkeypatch.setattr(MODULE.subprocess, "Popen", forbidden)
    assert _run(
        fixture,
        monkeypatch,
        _arguments(
            fixture,
            qualification_bytes=str(len(payload)),
            qualification_sha256=hashlib.sha256(payload).hexdigest(),
        ),
    ) == 2
    assert calls == []


@pytest.mark.parametrize(
    ("field", "value"),
    (
        ("qualification_artifact_id", "0"),
        ("qualification_artifact_id", str(1 << 63)),
        ("qualification_bytes", "01"),
        ("qualification_bytes", "1"),
        ("qualification_sha256", "A" * 64),
    ),
)
def test_q_artifact_tuple_mismatch_is_pre_git(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    field: str,
    value: str,
) -> None:
    fixture = _fixture(tmp_path)
    calls = []
    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        lambda *_args, **_kwargs: calls.append("git"),
    )
    assert _run(fixture, monkeypatch, _arguments(fixture, **{field: value})) == 2
    assert calls == []


@pytest.mark.parametrize("location", ("control", "source"))
def test_q_must_be_external_to_both_roots_without_git(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    location: str,
) -> None:
    fixture = _fixture(tmp_path)
    destination = getattr(fixture, location) / "external-q.json"
    shutil.copyfile(fixture.qualification, destination)
    payload = destination.read_bytes()
    calls = []
    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        lambda *_args, **_kwargs: calls.append("git"),
    )
    assert _run(
        fixture,
        monkeypatch,
        _arguments(
            fixture,
            external_qualification=destination,
            qualification_bytes=str(len(payload)),
            qualification_sha256=hashlib.sha256(payload).hexdigest(),
        ),
    ) == 2
    assert calls == []


def test_control_and_source_roots_must_not_overlap(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    calls = []
    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        lambda *_args, **_kwargs: calls.append("git"),
    )
    assert _run(
        fixture,
        monkeypatch,
        _arguments(fixture, source_root=fixture.control),
    ) == 2
    assert calls == []


@pytest.mark.parametrize(
    "mutation",
    (
        lambda value: value.update(reason="old unsupported reason"),
        lambda value: value["suites"]["cross-lane"].update(reviewed_by="other"),
        lambda value: value["suites"]["cross-lane"]["cargo_cache"]["tree"].update(files=True),
        lambda value: value["suites"]["cross-lane"].update(extra=True),
        lambda value: value["suites"]["cross-lane"]["input_bundle"].update(artifact_id="101"),
    ),
)
def test_exact_overlay_rejects_schema_and_cross_suite_drift_before_git(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    mutation: Callable[[Dict[str, Any]], None],
) -> None:
    fixture = _fixture(tmp_path)
    arguments = _replace_qualification(fixture, mutation)
    calls = []
    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        lambda *_args, **_kwargs: calls.append("git"),
    )
    assert _run(fixture, monkeypatch, arguments) == 2
    assert calls == []


def test_q_source_commit_is_bound_before_git(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)

    def mutate(value: Dict[str, Any]) -> None:
        for suite in CONTRACT.SUITES:
            value["suites"][suite]["required_source_commit"] = "d" * 40

    arguments = _replace_qualification(fixture, mutate)
    calls = []
    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        lambda *_args, **_kwargs: calls.append("git"),
    )
    assert _run(fixture, monkeypatch, arguments) == 2
    assert calls == []


def test_q_source_manifest_is_bound_to_full_source_fingerprint(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)

    def mutate(value: Dict[str, Any]) -> None:
        for suite in CONTRACT.SUITES:
            value["suites"][suite]["workspace_source_manifest_sha256"] = "e" * 64

    arguments = _replace_qualification(fixture, mutate)
    assert _run(fixture, monkeypatch, arguments) == 2
    assert not fixture.output.exists()


def test_selected_sources_must_be_regular_blobs_in_source_commit(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    selected_paths = sorted(
        fixture.pending["suites"]["cross-lane"]["source_files"]
    )
    payloads = {
        relative: (fixture.source / relative).read_bytes()
        for relative in selected_paths
    }
    for relative in selected_paths:
        (fixture.source / relative).unlink()
    with (fixture.source / ".gitignore").open("a", encoding="utf-8") as stream:
        for relative in selected_paths:
            stream.write("/" + relative + "\n")
    fixture.source_commit = _commit(fixture.source)
    for relative, payload in payloads.items():
        destination = fixture.source / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_bytes(payload)
    source_document = SOURCE_IDENTITY.source_identity_document(
        fixture.source, fixture.source_commit
    )
    fixture.source_sha256 = source_document["workspace_source_manifest"][
        "sha256"
    ]
    for suite in CONTRACT.SUITES:
        claims = fixture.qualified["suites"][suite]
        claims["required_source_commit"] = fixture.source_commit
        claims["workspace_source_manifest_sha256"] = fixture.source_sha256
    fixture.qualification_payload = _write_json(
        fixture.qualification, fixture.qualified
    )

    assert _run(fixture, monkeypatch) == 2
    assert not fixture.output.exists()


@pytest.mark.parametrize("root_name", ("control", "source"))
def test_ignored_root_cargo_lock_is_rejected_explicitly(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    root_name: str,
) -> None:
    fixture = _fixture(tmp_path)
    (getattr(fixture, root_name) / "Cargo.lock").write_text("version = 4\n")
    calls = []
    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        lambda *_args, **_kwargs: calls.append("git"),
    )
    assert _run(fixture, monkeypatch) == 2
    assert calls == []


def test_pending_template_must_be_tracked_by_control_commit(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    control = tmp_path / "ignored-control"
    control.mkdir()
    (control / ".gitignore").write_text(
        "Cargo.lock\n" + CONTRACT.PENDING_PATH + "\n", encoding="utf-8"
    )
    _copy_control_modules(control)
    control_commit = _commit(control)
    _write_json(control / CONTRACT.PENDING_PATH, fixture.pending)
    fixture.control = control
    fixture.control_commit = control_commit
    assert _run(fixture, monkeypatch) == 2
    assert not fixture.output.exists()


@pytest.mark.parametrize(
    "missing_relative",
    (
        "scripts/authenticated_nexus_handoff.py",
        "scripts/profile_cargo_build.py",
    ),
)
def test_executed_control_module_must_be_tracked_before_source_helper(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    missing_relative: str,
) -> None:
    fixture = _fixture(tmp_path)
    control = tmp_path / "ignored-module-control"
    control.mkdir()
    (control / ".gitignore").write_text(
        "Cargo.lock\n" + missing_relative + "\n", encoding="utf-8"
    )
    _copy_control_modules(control, skip=missing_relative)
    _write_json(control / CONTRACT.PENDING_PATH, fixture.pending)
    control_commit = _commit(control)
    missing = control / missing_relative
    missing.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / missing_relative, missing)
    fixture.control = control
    fixture.control_commit = control_commit
    helper_calls = []
    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        lambda *_args, **_kwargs: helper_calls.append("source-helper"),
    )
    assert _run(fixture, monkeypatch) == 2
    assert helper_calls == []
    assert not fixture.output.exists()


def test_dirty_tracked_late_module_is_rejected_before_execution(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    late_module = fixture.control / "scripts/profile_cargo_build.py"
    late_module.write_bytes(late_module.read_bytes() + b"\nDIRTY = True\n")
    executed = False

    @contextmanager
    def forbidden_loader(_held_files: Dict[str, Any]) -> Any:
        nonlocal executed
        executed = True
        raise AssertionError("dirty late module bytes must not execute")
        yield

    monkeypatch.setattr(MODULE, "CONTROL_SCRIPT_ROOT", fixture.control)
    monkeypatch.setattr(MODULE, "_require_control_modules", lambda _root: None)
    monkeypatch.setattr(
        MODULE, "_execute_authenticated_control_modules", forbidden_loader
    )
    assert MODULE.main(_arguments(fixture)) == 2
    assert not executed
    assert not fixture.output.exists()


def test_q_path_replacement_is_detected_before_publication(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    real_identity = SOURCE_IDENTITY.source_identity_document
    replaced = False

    def replace_q(root: Path, commit: str) -> Dict[str, Any]:
        nonlocal replaced
        document = real_identity(root, commit)
        if root == fixture.control and not replaced:
            payload = fixture.qualification.read_bytes()
            fixture.qualification.unlink()
            fixture.qualification.write_bytes(payload)
            replaced = True
        return document

    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        replace_q,
    )
    assert _run(fixture, monkeypatch) == 2
    assert replaced
    assert not fixture.output.exists()


def test_source_root_path_swap_is_detected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    real_identity = SOURCE_IDENTITY.source_identity_document
    saved: Optional[Dict[str, Any]] = None

    def replace_source(root: Path, commit: str) -> Dict[str, Any]:
        nonlocal saved
        if root == fixture.source and saved is not None:
            return saved
        document = real_identity(root, commit)
        if root == fixture.source:
            saved = document
            moved = fixture.source.with_name("source-held")
            fixture.source.rename(moved)
            fixture.source.mkdir()
        return document

    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        replace_source,
    )
    assert _run(fixture, monkeypatch) == 2
    assert saved is not None
    assert not fixture.output.exists()


def test_existing_output_is_never_clobbered(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    fixture.output.write_text("keep\n", encoding="utf-8")
    assert _run(fixture, monkeypatch) == 2
    assert fixture.output.read_text(encoding="utf-8") == "keep\n"


def test_output_parent_must_be_disjoint_from_q_parent_before_git(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    calls = []
    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        lambda *_args, **_kwargs: calls.append("git"),
    )
    output = fixture.qualification.parent / "handoff.json"
    assert _run(
        fixture,
        monkeypatch,
        _arguments(fixture, out=output),
    ) == 2
    assert calls == []
    assert not output.exists()


def test_output_parent_must_be_private_before_git(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    fixture.output.parent.chmod(0o755)
    calls = []

    def forbidden(*_args: Any, **_kwargs: Any) -> Any:
        calls.append("git")
        raise AssertionError("non-private output parent must not start Git")

    monkeypatch.setattr(MODULE.subprocess, "Popen", forbidden)
    assert _run(fixture, monkeypatch) == 2
    assert calls == []
    assert not fixture.output.exists()


def test_pre_return_publication_failure_rolls_back_once(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    parent = tmp_path / "output"
    parent.mkdir(mode=0o700)
    output = parent / "handoff.json"
    real_fsync = MODULE.os.fsync
    calls = 0

    def fail_final_fsync(descriptor: int) -> None:
        nonlocal calls
        calls += 1
        if calls == 3:
            raise ValueError("pre-return publication failure")
        real_fsync(descriptor)

    monkeypatch.setattr(MODULE.os, "fsync", fail_final_fsync)
    with MODULE._held_directory(
        parent, label="test output parent", mutable=True
    ) as held:
        with pytest.raises(ValueError, match="pre-return publication failure"):
            MODULE._publish_handoff(output, held, b'{"blocked":true}\n')
    assert calls == 4
    assert not output.exists()


def test_pre_identity_write_failure_removes_owned_temporary(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    parent = tmp_path / "output"
    parent.mkdir(mode=0o700)
    output = parent / "handoff.json"

    def fail_write(_descriptor: int, _payload: Any) -> int:
        raise OSError("injected write failure")

    monkeypatch.setattr(MODULE.os, "write", fail_write)
    with MODULE._held_directory(
        parent, label="test output parent", mutable=True
    ) as held:
        with pytest.raises(OSError, match="injected write failure"):
            MODULE._publish_handoff(output, held, b'{"blocked":true}\n')
    assert list(parent.iterdir()) == []


def test_close_failure_cannot_skip_owned_output_and_temp_cleanup(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    parent = tmp_path / "output"
    parent.mkdir(mode=0o700)
    output = parent / "handoff.json"
    real_close = MODULE.os.close
    failed = False

    def fail_first_close(descriptor: int) -> None:
        nonlocal failed
        real_close(descriptor)
        if not failed:
            failed = True
            raise OSError("injected close failure")

    with MODULE._held_directory(
        parent, label="test output parent", mutable=True
    ) as held:
        monkeypatch.setattr(MODULE.os, "close", fail_first_close)
        with pytest.raises(OSError, match="injected close failure"):
            MODULE._publish_handoff(output, held, b'{"blocked":true}\n')
        monkeypatch.setattr(MODULE.os, "close", real_close)
    assert failed
    assert list(parent.iterdir()) == []


def test_retained_output_fd_prevents_replacement_adoption(
    tmp_path: Path,
) -> None:
    parent = tmp_path / "output"
    parent.mkdir(mode=0o700)
    output = parent / "handoff.json"
    payload = b'{"blocked":true}\n'
    with MODULE._held_directory(
        parent, label="test output parent", mutable=True
    ) as held:
        published = MODULE._publish_handoff(output, held, payload)
        output.unlink()
        output.write_bytes(b"replacement\n")
        try:
            with pytest.raises(ValueError, match="changed before final acceptance"):
                MODULE._validate_published(published, payload)
            MODULE._rollback_published(published)
        finally:
            try:
                os.close(published.file_descriptor)
            finally:
                os.close(published.parent_descriptor)
    assert output.read_bytes() == b"replacement\n"


def test_final_named_output_recheck_detects_read_time_replacement(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    parent = tmp_path / "output"
    parent.mkdir(mode=0o700)
    output = parent / "handoff.json"
    payload = b'{"blocked":true}\n'
    with MODULE._held_directory(
        parent, label="test output parent", mutable=True
    ) as held:
        published = MODULE._publish_handoff(output, held, payload)
        real_read = MODULE._read_descriptor
        replaced = False

        def replace_during_read(
            descriptor: int, *, maximum: int, label: str
        ) -> bytes:
            nonlocal replaced
            observed = real_read(descriptor, maximum=maximum, label=label)
            if descriptor == published.file_descriptor and not replaced:
                output.unlink()
                output.write_bytes(b"replacement\n")
                replaced = True
            return observed

        monkeypatch.setattr(MODULE, "_read_descriptor", replace_during_read)
        try:
            with pytest.raises(ValueError, match="changed before final acceptance"):
                MODULE._validate_published(published, payload)
            MODULE._rollback_published(published)
        finally:
            try:
                os.close(published.file_descriptor)
            finally:
                os.close(published.parent_descriptor)
    assert replaced
    assert output.read_bytes() == b"replacement\n"


def test_final_validation_rejects_renamed_output_parent(tmp_path: Path) -> None:
    parent = tmp_path / "output"
    parent.mkdir(mode=0o700)
    output = parent / "handoff.json"
    moved = tmp_path / "moved-output"
    payload = b'{"blocked":true}\n'
    with MODULE._held_directory(
        parent, label="test output parent", mutable=True
    ) as held:
        published = MODULE._publish_handoff(output, held, payload)
        parent.rename(moved)
        try:
            with pytest.raises(ValueError, match="parent disappeared"):
                MODULE._validate_published(published, payload)
            MODULE._rollback_published(published)
        finally:
            try:
                os.close(published.file_descriptor)
            finally:
                os.close(published.parent_descriptor)
        moved.rename(parent)
    assert not output.exists()


@pytest.mark.parametrize(
    "descriptor_field", ("file_descriptor", "parent_descriptor")
)
def test_retained_close_failure_rolls_back_published_handoff(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    descriptor_field: str,
) -> None:
    parent = tmp_path / "output"
    parent.mkdir(mode=0o700)
    output = parent / "handoff.json"
    payload = b'{"blocked":true}\n'
    real_close = MODULE.os.close
    with MODULE._held_directory(
        parent, label="test output parent", mutable=True
    ) as held:
        published = MODULE._publish_handoff(output, held, payload)
        target = getattr(published, descriptor_field)
        failed = False

        def close_then_fail(descriptor: int) -> None:
            nonlocal failed
            real_close(descriptor)
            if descriptor == target and not failed:
                failed = True
                raise OSError("injected retained close failure")

        monkeypatch.setattr(MODULE.os, "close", close_then_fail)
        with pytest.raises(OSError, match="injected retained close failure"):
            MODULE._close_accepted_published(published)
        monkeypatch.setattr(MODULE.os, "close", real_close)
    assert failed
    assert not output.exists()


def test_spare_close_failure_does_not_invalidate_accepted_handoff(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    parent = tmp_path / "output"
    parent.mkdir(mode=0o700)
    output = parent / "handoff.json"
    payload = b'{"blocked":true}\n'
    real_close = MODULE.os.close
    with MODULE._held_directory(
        parent, label="test output parent", mutable=True
    ) as held:
        published = MODULE._publish_handoff(output, held, payload)
        calls = 0

        def fail_third_close(descriptor: int) -> None:
            nonlocal calls
            calls += 1
            real_close(descriptor)
            if calls == 3:
                raise OSError("injected spare close failure")

        monkeypatch.setattr(MODULE.os, "close", fail_third_close)
        MODULE._close_accepted_published(published)
        monkeypatch.setattr(MODULE.os, "close", real_close)
    assert calls == 3
    assert output.read_bytes() == payload


def test_handoff_validator_rejects_serialized_aliases_and_nested_roots(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    assert _run(fixture, monkeypatch) == 0
    handoff = json.loads(fixture.output.read_text(encoding="utf-8"))

    nested = deepcopy(handoff)
    nested["source"]["root"] = handoff["control"]["root"] + "/nested"
    with pytest.raises(ValueError, match="roots must be disjoint"):
        CONTRACT.validate_handoff(nested)

    root_alias = deepcopy(handoff)
    root_alias["source"]["root_identity"]["st_dev"] = handoff["control"][
        "root_identity"
    ]["st_dev"]
    root_alias["source"]["root_identity"]["st_ino"] = handoff["control"][
        "root_identity"
    ]["st_ino"]
    with pytest.raises(ValueError, match="roots must be disjoint"):
        CONTRACT.validate_handoff(root_alias)

    file_alias = deepcopy(handoff)
    file_alias["external_qualification"]["file_identity"]["st_dev"] = handoff[
        "pending_template"
    ]["file_identity"]["st_dev"]
    file_alias["external_qualification"]["file_identity"]["st_ino"] = handoff[
        "pending_template"
    ]["file_identity"]["st_ino"]
    with pytest.raises(ValueError, match="aliases the pending template"):
        CONTRACT.validate_handoff(file_alias)

    q_inside = deepcopy(handoff)
    q_inside["external_qualification"]["path"] = (
        handoff["source"]["root"] + "/qualified.json"
    )
    with pytest.raises(ValueError, match="path is not external"):
        CONTRACT.validate_handoff(q_inside)

    q_parent_contains_roots = deepcopy(handoff)
    q_parent_contains_roots["external_qualification"]["path"] = str(
        Path(handoff["control"]["root"]).parent / "qualified.json"
    )
    with pytest.raises(ValueError, match="path is not external"):
        CONTRACT.validate_handoff(q_parent_contains_roots)


def test_output_parent_swap_during_git_rolls_back_held_destination(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    real_identity = SOURCE_IDENTITY.source_identity_document
    moved_parent = fixture.output.parent.with_name("handoff-held")
    replaced = False

    def replace_output_parent(root: Path, commit: str) -> Dict[str, Any]:
        nonlocal replaced
        document = real_identity(root, commit)
        if root == fixture.control and not replaced:
            fixture.output.parent.rename(moved_parent)
            fixture.output.parent.mkdir(mode=0o700)
            replaced = True
        return document

    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        replace_output_parent,
    )
    assert _run(fixture, monkeypatch) == 2
    assert replaced
    assert not fixture.output.exists()
    assert not (moved_parent / fixture.output.name).exists()


@pytest.mark.skipif(
    not Path("/users").exists()
    or not os.path.samefile("/Users", "/users"),
    reason="case-insensitive /Users alias is unavailable",
)
def test_case_alias_cannot_hide_q_inside_source(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    inside = fixture.source / "case-aliased-q.json"
    shutil.copyfile(fixture.qualification, inside)
    aliased = Path(str(inside).replace("/Users/", "/users/", 1))
    payload = inside.read_bytes()
    calls = []
    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        lambda *_args, **_kwargs: calls.append("git"),
    )
    assert _run(
        fixture,
        monkeypatch,
        _arguments(
            fixture,
            external_qualification=aliased,
            qualification_bytes=str(len(payload)),
            qualification_sha256=hashlib.sha256(payload).hexdigest(),
        ),
    ) == 2
    assert calls == []


def test_publication_replacement_is_not_adopted_or_deleted(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    real_link = MODULE.os.link

    def replace_then_link(
        source: str,
        destination: str,
        *,
        src_dir_fd: int,
        dst_dir_fd: int,
        follow_symlinks: bool,
    ) -> None:
        os.unlink(source, dir_fd=src_dir_fd)
        descriptor = os.open(
            source,
            os.O_WRONLY | os.O_CREAT | os.O_EXCL,
            0o600,
            dir_fd=src_dir_fd,
        )
        try:
            os.write(descriptor, b"attacker replacement\n")
        finally:
            os.close(descriptor)
        real_link(
            source,
            destination,
            src_dir_fd=src_dir_fd,
            dst_dir_fd=dst_dir_fd,
            follow_symlinks=follow_symlinks,
        )

    monkeypatch.setattr(MODULE.os, "link", replace_then_link)
    assert _run(fixture, monkeypatch) == 2
    assert fixture.output.read_bytes() == b"attacker replacement\n"


def test_qualification_artifact_is_distinct_from_bundle_artifacts(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fixture = _fixture(tmp_path)
    calls = []
    monkeypatch.setattr(
        SOURCE_IDENTITY,
        "source_identity_document",
        lambda *_args, **_kwargs: calls.append("git"),
    )
    assert _run(
        fixture,
        monkeypatch,
        _arguments(fixture, qualification_artifact_id="101"),
    ) == 2
    assert calls == []
