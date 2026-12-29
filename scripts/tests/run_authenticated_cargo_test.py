"""Contract tests for the authenticated external-lock Cargo corridor."""

from __future__ import annotations

import importlib.util
import hashlib
import inspect
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "run_authenticated_cargo.py"
ADAPTER = ROOT / "scripts" / "run_ci_cargo.sh"
QUALIFICATION = ROOT / "ci" / "authenticated_cargo_lock.json"
TARGET_SESSION = "e" * 64
SPEC = importlib.util.spec_from_file_location("run_authenticated_cargo", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
CORRIDOR = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = CORRIDOR
sys.path.insert(0, str(SCRIPT.parent))
SPEC.loader.exec_module(CORRIDOR)


def _pending() -> dict[str, Any]:
    return {
        "cargo_cache": {
            "bundle": {"bytes": None, "sha256": None},
            "tree": {"bytes": None, "files": None, "records": None, "sha256": None},
        },
        "cargo_lock": {"bytes": None, "sha256": None},
        "manifest_tree_sha256": None,
        "qualification": "pending",
        "required_rust_release": "1.93.1",
        "review": {"artifact_id": None, "reviewed_by": None},
        "schema_version": 1,
    }


def _qualified() -> dict[str, Any]:
    return {
        "cargo_cache": {
            "bundle": {"bytes": 456, "sha256": "c" * 64},
            "tree": {"bytes": 7, "files": 1, "records": 3, "sha256": "d" * 64},
        },
        "cargo_lock": {"bytes": 123, "sha256": "a" * 64},
        "manifest_tree_sha256": "b" * 64,
        "qualification": "qualified",
        "required_rust_release": "1.93.1",
        "review": {
            "artifact_id": "123",
            "reviewed_by": "independent-reviewer",
        },
        "schema_version": 1,
    }


def _write_qualification(path: Path, payload: dict[str, Any]) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(payload), encoding="utf-8")
    return path


def _assert_rigorously_qualified(
    payload: dict[str, Any], path: Path
) -> None:
    assert set(payload) == {
        "cargo_lock",
        "cargo_cache",
        "manifest_tree_sha256",
        "qualification",
        "required_rust_release",
        "review",
        "schema_version",
    }
    assert set(payload["cargo_lock"]) == {"bytes", "sha256"}
    assert set(payload["cargo_cache"]) == {"bundle", "tree"}
    assert set(payload["review"]) == {"artifact_id", "reviewed_by"}
    qualification = CORRIDOR.load_qualification(path)
    assert qualification == CORRIDOR.Qualification(
        artifact_id=payload["review"]["artifact_id"],
        cargo_cache_bundle_bytes=payload["cargo_cache"]["bundle"]["bytes"],
        cargo_cache_bundle_sha256=payload["cargo_cache"]["bundle"]["sha256"],
        cargo_cache_tree=CORRIDOR.profile.TreeFingerprint(
            payload["cargo_cache"]["tree"]["sha256"],
            payload["cargo_cache"]["tree"]["records"],
            payload["cargo_cache"]["tree"]["files"],
            payload["cargo_cache"]["tree"]["bytes"],
        ),
        cargo_lock_bytes=payload["cargo_lock"]["bytes"],
        cargo_lock_sha256=payload["cargo_lock"]["sha256"],
        manifest_tree_sha256=payload["manifest_tree_sha256"],
        reviewed_by=payload["review"]["reviewed_by"],
        rust_release=payload["required_rust_release"],
        file=qualification.file,
    )
    assert qualification.file is not None
    assert qualification.file.path == path.resolve()
    assert qualification.file.sha256 == hashlib.sha256(path.read_bytes()).hexdigest()
    assert qualification.file.size == len(path.read_bytes())


def test_profile_surface_is_exactly_the_four_budgeted_build_lanes() -> None:
    assert CORRIDOR.PROFILE_COMMANDS == {
        "iroha_data_model_lib": (
            "cargo",
            "build",
            "--locked",
            "-p",
            "iroha_data_model",
            "--lib",
        ),
        "irohad_iroha3d": (
            "cargo",
            "build",
            "--locked",
            "-p",
            "irohad",
            "--bin",
            "iroha3d",
        ),
        "iroha_cli_iroha": (
            "cargo",
            "build",
            "--locked",
            "-p",
            "iroha_cli",
            "--bin",
            "iroha",
        ),
        "workspace_release": (
            "cargo",
            "build",
            "--locked",
            "--workspace",
            "--release",
        ),
    }


def test_checked_qualification_is_honestly_pending_or_rigorously_qualified() -> None:
    payload = json.loads(QUALIFICATION.read_text(encoding="utf-8"))
    if payload.get("qualification") == "pending":
        assert payload == _pending()
        with pytest.raises(ValueError, match="metadata is unavailable"):
            CORRIDOR.load_qualification(QUALIFICATION)
    else:
        _assert_rigorously_qualified(payload, QUALIFICATION)


def test_qualification_accepts_pretty_json(tmp_path: Path) -> None:
    payload = _qualified()
    path = tmp_path / "qualification.json"
    path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")

    _assert_rigorously_qualified(payload, path)


@pytest.mark.parametrize(
    "mutate",
    (
        lambda raw: raw.replace(
            '"qualification":"qualified"',
            '"qualification":"pending","qualification":"qualified"',
        ),
        lambda raw: raw.replace(
            '"cargo_cache":{"bundle":',
            '"cargo_cache":{"bundle":{"bytes":1,"sha256":"'
            + "e" * 64
            + '"},"bundle":',
        ),
        lambda raw: raw.replace(
            '"tree":{"bytes":7', '"tree":{"bytes":1,"bytes":7'
        ),
        lambda raw: raw.replace(
            '"review":{"artifact_id":"123"',
            '"review":{"artifact_id":"999","artifact_id":"123"',
        ),
    ),
)
def test_qualification_rejects_duplicate_keys_at_every_depth(
    tmp_path: Path, mutate: Any
) -> None:
    raw = json.dumps(_qualified(), separators=(",", ":"))
    mutated = mutate(raw)
    assert mutated != raw
    path = tmp_path / "qualification.json"
    path.write_text(mutated, encoding="utf-8")

    with pytest.raises(ValueError, match="duplicate JSON object key"):
        CORRIDOR.load_qualification(path)


@pytest.mark.parametrize(
    "mutated",
    (
        lambda raw: raw.replace(
            '"manifest_tree_sha256":"' + "b" * 64 + '"',
            '"manifest_tree_sha256":NaN',
        ),
        lambda raw: raw.replace('"bundle":{"bytes":456', '"bundle":{"bytes":Infinity'),
        lambda raw: raw.replace('"tree":{"bytes":7', '"tree":{"bytes":-Infinity'),
    ),
)
def test_qualification_rejects_nonfinite_numbers_at_every_depth(
    tmp_path: Path, mutated: Any
) -> None:
    raw = json.dumps(_qualified(), separators=(",", ":"))
    payload = mutated(raw)
    assert payload != raw
    path = tmp_path / "qualification.json"
    path.write_text(payload, encoding="utf-8")

    with pytest.raises(ValueError, match="non-finite JSON number"):
        CORRIDOR.load_qualification(path)


@pytest.mark.parametrize(
    ("field", "value", "message"),
    (
        ("qualification", "pending", "metadata is unavailable"),
        ("required_rust_release", "stable", "must require Rust 1.93.1"),
        ("manifest_tree_sha256", "b" * 63, "manifest_tree_sha256"),
    ),
)
def test_qualification_mutations_fail_closed(
    tmp_path: Path, field: str, value: Any, message: str
) -> None:
    payload = _qualified()
    payload[field] = value
    path = _write_qualification(tmp_path / "qualification.json", payload)
    with pytest.raises(ValueError, match=message):
        CORRIDOR.load_qualification(path)


@pytest.mark.parametrize(
    ("fields", "value", "message"),
    (
        (("review", "reviewed_by"), "", "reviewed_by"),
        (("cargo_lock", "bytes"), True, "cargo_lock.bytes"),
        (
            ("cargo_cache", "bundle", "bytes"),
            CORRIDOR.MAX_CACHE_BUNDLE_BYTES + 1,
            "bundle.bytes",
        ),
        (("cargo_cache", "tree", "records"), 2, "records is inconsistent"),
    ),
)
def test_nested_qualification_identity_is_strictly_bounded(
    tmp_path: Path,
    fields: tuple[str, ...],
    value: Any,
    message: str,
) -> None:
    payload = _qualified()
    target: dict[str, Any] = payload
    for field in fields[:-1]:
        target = target[field]
    target[fields[-1]] = value
    path = _write_qualification(tmp_path / "qualification.json", payload)
    with pytest.raises(ValueError, match=message):
        CORRIDOR.load_qualification(path)


def test_qualification_reauthentication_rejects_content_and_identity_mutation(
    tmp_path: Path,
) -> None:
    path = _write_qualification(tmp_path / "qualification.json", _qualified())
    qualification = CORRIDOR.load_qualification(path)
    original = path.read_bytes()

    path.write_bytes(original.replace(b"independent-reviewer", b"different--reviewer"))
    with pytest.raises(ValueError, match="qualification"):
        CORRIDOR.assert_qualification_unchanged(qualification)

    path.write_bytes(original)
    qualification = CORRIDOR.load_qualification(path)
    replacement = tmp_path / "replacement.json"
    replacement.write_bytes(original)
    os.replace(replacement, path)
    with pytest.raises(ValueError, match="qualification"):
        CORRIDOR.assert_qualification_unchanged(qualification)


def test_qualification_fd_read_rejects_path_replacement_race(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    path = _write_qualification(tmp_path / "qualification.json", _qualified())
    replacement = tmp_path / "replacement.json"
    replacement.write_bytes(path.read_bytes())
    real_read = CORRIDOR.os.read
    replaced = False

    def racing_read(descriptor: int, size: int) -> bytes:
        nonlocal replaced
        payload = real_read(descriptor, size)
        if payload and not replaced:
            replaced = True
            os.replace(replacement, path)
        return payload

    monkeypatch.setattr(CORRIDOR.os, "read", racing_read)
    with pytest.raises(ValueError, match="changed (while|identity)"):
        CORRIDOR.load_qualification(path)


def test_qualification_evidence_binds_record_digest_and_reviewer(tmp_path: Path) -> None:
    path = _write_qualification(tmp_path / "qualification.json", _qualified())
    qualification = CORRIDOR.load_qualification(path)
    evidence = CORRIDOR.qualification_evidence(qualification)

    assert evidence["sha256"] == hashlib.sha256(path.read_bytes()).hexdigest()
    assert evidence["bytes"] == len(path.read_bytes())
    assert evidence["artifact_id"] == "123"
    assert evidence["reviewed_by"] == "independent-reviewer"


def test_pending_review_precedes_every_child_process(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    calls: list[tuple[Any, ...]] = []

    def forbidden(*args: Any, **kwargs: Any) -> Any:
        calls.append(args)
        raise AssertionError("pending qualification reached subprocess")

    monkeypatch.setattr(subprocess, "run", forbidden)
    monkeypatch.setattr(subprocess, "check_output", forbidden)
    qualification = _write_qualification(
        tmp_path / "qualification.json", _pending()
    )
    status = CORRIDOR.main(
        [
            "--qualification",
            str(qualification),
            "--cargo-lock",
            str(tmp_path / "Cargo.lock"),
            "--source-commit",
            "1" * 40,
            "--target-dir",
            str(tmp_path / "target"),
            "--target-session",
            TARGET_SESSION,
            "--evidence",
            str(tmp_path / "evidence.json"),
            "--",
            "cargo",
            "build",
            "--locked",
            "--workspace",
        ]
    )
    assert status == 2
    assert calls == []
    assert not (tmp_path / "target").exists()
    assert not (tmp_path / "evidence.json").exists()


def test_pending_review_precedes_profiler_dispatch(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    calls: list[list[str]] = []

    def forbidden(arguments: list[str]) -> int:
        calls.append(arguments)
        raise AssertionError("pending qualification reached profiler")

    monkeypatch.setattr(CORRIDOR.profile, "main", forbidden)
    qualification = _write_qualification(
        tmp_path / "qualification.json", _pending()
    )
    status = CORRIDOR.main(
        [
            "--qualification",
            str(qualification),
            "--cargo-lock",
            str(tmp_path / "Cargo.lock"),
            "--source-commit",
            "1" * 40,
            "--target-dir",
            str(tmp_path / "target"),
            "--evidence",
            str(tmp_path / "profile.json"),
            "--profile-label",
            "iroha_data_model_lib",
            "--",
            *CORRIDOR.PROFILE_COMMANDS["iroha_data_model_lib"],
        ]
    )
    assert status == 2
    assert calls == []
    assert not (tmp_path / "target").exists()
    assert not (tmp_path / "profile.json").exists()


def test_pending_review_precedes_fixed_suite_dispatch(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    calls: list[tuple[Any, ...]] = []

    def forbidden(*args: Any, **kwargs: Any) -> Any:
        calls.append(args)
        raise AssertionError("pending qualification reached fixed suite")

    monkeypatch.setattr(CORRIDOR.four_validator, "execute_suite", forbidden)
    monkeypatch.setattr(subprocess, "run", forbidden)
    qualification = _write_qualification(tmp_path / "qualification.json", _pending())
    status = CORRIDOR.main(
        [
            "--qualification",
            str(qualification),
            "--cargo-lock",
            str(tmp_path / "Cargo.lock"),
            "--source-commit",
            "1" * 40,
            "--target-dir",
            str(tmp_path / "target"),
            "--target-session",
            TARGET_SESSION,
            "--evidence",
            str(tmp_path / "suite.json"),
            "--suite",
            "four-validator-release-v1",
        ]
    )
    assert status == 2
    assert calls == []
    assert not (tmp_path / "target").exists()
    assert not (tmp_path / "suite.json").exists()


@pytest.mark.parametrize(
    "extra",
    (
        ["--pass-env", "SAFE_NAME"],
        ["--control-root", str(ROOT), "--control-commit", "2" * 40],
        ["--profile-label", "workspace_release"],
        ["--", "cargo", "test", "--locked"],
    ),
)
def test_fixed_suite_rejects_every_arbitrary_surface(
    tmp_path: Path, extra: list[str]
) -> None:
    arguments = [
        "--qualification",
        str(tmp_path / "qualification.json"),
        "--cargo-lock",
        str(tmp_path / "Cargo.lock"),
        "--source-commit",
        "1" * 40,
        "--target-dir",
        str(tmp_path / "target"),
        "--target-session",
        TARGET_SESSION,
        "--evidence",
        str(tmp_path / "suite.json"),
        "--suite",
        "four-validator-release-v1",
        *extra,
    ]
    with pytest.raises(SystemExit):
        CORRIDOR.parse_args(arguments)


def test_shell_adapter_routes_profile_mode_to_a_lane_private_cold_target(
    tmp_path: Path,
) -> None:
    fixture_root = tmp_path / "checkout"
    fixture_scripts = fixture_root / "scripts"
    fixture_scripts.mkdir(parents=True)
    shutil.copy2(SCRIPT, fixture_scripts / SCRIPT.name)
    _write_qualification(
        fixture_root / "ci" / "authenticated_cargo_lock.json", _pending()
    )
    # The adapter's provisioning path has its own pending-first contract.  Seed
    # only the adapter-owned root here so this test continues to exercise the
    # Unix runner's pending-first profile dispatch without fetching an artifact.
    (tmp_path / "iroha-authenticated-cargo-inputs").mkdir()
    environment = os.environ.copy()
    environment.update(
        {
            "GITHUB_SHA": "1" * 40,
            "IROHA_CI_CARGO_LOCK": str(tmp_path / "unread-lock"),
            "PYTHONPATH": os.pathsep.join(
                filter(
                    None,
                    (str(SCRIPT.parent), environment.get("PYTHONPATH")),
                )
            ),
            "RUNNER_TEMP": str(tmp_path),
        }
    )
    result = subprocess.run(
        [
            str(ADAPTER),
            "workspace_release",
            "--profile",
            "--",
            *CORRIDOR.PROFILE_COMMANDS["workspace_release"],
        ],
        cwd=fixture_root,
        env=environment,
        check=False,
        capture_output=True,
        text=True,
    )

    assert result.returncode == 2
    assert "reviewed external Cargo.lock metadata is unavailable" in result.stderr
    target = (
        tmp_path
        / "iroha-authenticated-cargo-profile-targets"
        / "workspace_release"
    )
    assert target.is_dir()
    assert list(target.iterdir()) == []
    evidence = tmp_path / "iroha-authenticated-cargo-evidence"
    assert evidence.is_dir()
    assert list(evidence.iterdir()) == []


def test_shell_adapter_routes_only_the_fixed_four_validator_suite(tmp_path: Path) -> None:
    fixture_root = tmp_path / "checkout"
    fixture_scripts = fixture_root / "scripts"
    fixture_scripts.mkdir(parents=True)
    capture = fixture_scripts / SCRIPT.name
    capture.write_text(
        "import json, sys\nprint(json.dumps(sys.argv[1:]))\n", encoding="utf-8"
    )
    (fixture_root / "ci").mkdir()
    (fixture_root / "ci" / "authenticated_cargo_lock.json").write_text(
        "{}\n", encoding="utf-8"
    )
    prepared = tmp_path / "iroha-authenticated-cargo-inputs"
    (prepared / "cargo-home").mkdir(parents=True)
    (prepared / "Cargo.lock").write_text("fixture\n", encoding="utf-8")
    environment = os.environ.copy()
    environment.update(
        {
            "GITHUB_JOB": "four-validator",
            "GITHUB_RUN_ATTEMPT": "1",
            "GITHUB_RUN_ID": "123456",
            "GITHUB_SHA": "1" * 40,
            "IROHA_RUN_IGNORED": "1",
            "RUNNER_TEMP": str(tmp_path),
        }
    )
    result = subprocess.run(
        [
            str(ADAPTER),
            "four_validator_release_v1",
            "--suite",
            "four-validator-release-v1",
        ],
        cwd=fixture_root,
        env=environment,
        check=False,
        capture_output=True,
        text=True,
    )
    assert result.returncode == 0, result.stderr
    forwarded = json.loads(result.stdout)
    assert forwarded[-2:] == ["--suite", "four-validator-release-v1"]
    assert "--pass-env" not in forwarded
    assert "--profile-label" not in forwarded
    assert "--control-root" not in forwarded
    assert "--" not in forwarded
    target = Path(forwarded[forwarded.index("--target-dir") + 1])
    assert target == tmp_path / "iroha-authenticated-four-validator-target"


@pytest.mark.parametrize(
    "arguments",
    (
        ["wrong-label", "--suite", "four-validator-release-v1"],
        ["four_validator_release_v1", "--suite", "wrong-suite"],
        [
            "four_validator_release_v1",
            "--suite",
            "four-validator-release-v1",
            "--",
            "cargo",
        ],
    ),
)
def test_shell_adapter_rejects_weakened_suite_invocations(
    tmp_path: Path, arguments: list[str]
) -> None:
    environment = os.environ.copy()
    environment.update(
        {
            "GITHUB_JOB": "four-validator",
            "GITHUB_RUN_ATTEMPT": "1",
            "GITHUB_RUN_ID": "123456",
            "GITHUB_SHA": "1" * 40,
            "RUNNER_TEMP": str(tmp_path),
        }
    )
    result = subprocess.run(
        [str(ADAPTER), *arguments],
        cwd=ROOT,
        env=environment,
        check=False,
        capture_output=True,
        text=True,
    )
    assert result.returncode == 2


@pytest.mark.parametrize("explicit", (False, True))
def test_shell_adapter_passes_validated_stable_target_session(
    tmp_path: Path, explicit: bool
) -> None:
    fixture_root = tmp_path / "checkout"
    fixture_scripts = fixture_root / "scripts"
    fixture_scripts.mkdir(parents=True)
    capture = fixture_scripts / SCRIPT.name
    capture.write_text(
        "import json, sys\nprint(json.dumps(sys.argv[1:]))\n", encoding="utf-8"
    )
    (fixture_root / "ci").mkdir()
    (fixture_root / "ci" / "authenticated_cargo_lock.json").write_text(
        "{}\n", encoding="utf-8"
    )
    prepared = tmp_path / "iroha-authenticated-cargo-inputs"
    (prepared / "cargo-home").mkdir(parents=True)
    (prepared / "Cargo.lock").write_text("fixture\n", encoding="utf-8")
    environment = os.environ.copy()
    environment.update(
        {
            "GITHUB_JOB": "linux-test_1",
            "GITHUB_RUN_ATTEMPT": "2",
            "GITHUB_RUN_ID": "123456",
            "GITHUB_SHA": "1" * 40,
            "RUNNER_TEMP": str(tmp_path),
        }
    )
    arguments = [str(ADAPTER), "ordinary"]
    if explicit:
        arguments.extend(("--target-session", TARGET_SESSION))
    arguments.extend(("--", "cargo", "build", "--locked"))
    result = subprocess.run(
        arguments,
        cwd=fixture_root,
        env=environment,
        check=False,
        capture_output=True,
        text=True,
    )
    assert result.returncode == 0, result.stderr
    forwarded = json.loads(result.stdout)
    session = forwarded[forwarded.index("--target-session") + 1]
    if explicit:
        assert session == TARGET_SESSION
    else:
        payload = (
            b"iroha.authenticated-cargo-target-session.v1\0"
            b"123456\0"
            b"2\0"
            b"linux-test_1"
        )
        assert session == hashlib.sha256(payload).hexdigest()
    target = Path(forwarded[forwarded.index("--target-dir") + 1])
    assert target == tmp_path / "iroha-authenticated-cargo-target"
    assert not target.exists()


@pytest.mark.parametrize(
    ("name", "value", "message"),
    (
        ("GITHUB_RUN_ID", "0", "positive bounded decimal"),
        ("GITHUB_RUN_ATTEMPT", "attempt", "positive bounded decimal"),
        ("GITHUB_JOB", "job/escape", "bounded Actions job ID"),
    ),
)
def test_shell_adapter_rejects_invalid_derived_target_identity(
    tmp_path: Path, name: str, value: str, message: str
) -> None:
    fixture_root = tmp_path / "checkout"
    fixture_scripts = fixture_root / "scripts"
    fixture_scripts.mkdir(parents=True)
    (fixture_scripts / SCRIPT.name).write_text(
        "raise SystemExit('runner must not execute')\n", encoding="utf-8"
    )
    (fixture_root / "ci").mkdir()
    (fixture_root / "ci" / "authenticated_cargo_lock.json").write_text(
        "{}\n", encoding="utf-8"
    )
    prepared = tmp_path / "iroha-authenticated-cargo-inputs"
    prepared.mkdir()
    environment = os.environ.copy()
    environment.update(
        {
            "GITHUB_JOB": "linux-test",
            "GITHUB_RUN_ATTEMPT": "1",
            "GITHUB_RUN_ID": "123",
            "GITHUB_SHA": "1" * 40,
            "RUNNER_TEMP": str(tmp_path),
            name: value,
        }
    )
    result = subprocess.run(
        [str(ADAPTER), "ordinary", "--", "cargo", "build", "--locked"],
        cwd=fixture_root,
        env=environment,
        check=False,
        capture_output=True,
        text=True,
    )
    assert result.returncode != 0
    assert message in result.stderr


def test_profile_dispatch_passes_only_reviewed_identity_and_exact_lane(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    qualification_path = _write_qualification(
        tmp_path / "qualification.json", _qualified()
    )
    qualification = CORRIDOR.load_qualification(qualification_path)
    captured: list[list[str]] = []

    monkeypatch.setattr(CORRIDOR, "load_qualification", lambda path: qualification)
    monkeypatch.setattr(
        CORRIDOR.profile,
        "main",
        lambda arguments: captured.append(arguments) or 17,
    )
    monkeypatch.setenv("IROHA_CI_CARGO_HOME", str(tmp_path / "cargo-home"))
    monkeypatch.setenv("RUSTUP_HOME", str(tmp_path / "rustup-home"))
    report = tmp_path / "profile.json"
    command = list(CORRIDOR.PROFILE_COMMANDS["workspace_release"])

    status = CORRIDOR.run(
        [
            "--qualification",
            str(qualification_path),
            "--cargo-lock",
            str(tmp_path / "Cargo.lock"),
            "--source-commit",
            "1" * 40,
            "--target-dir",
            str(tmp_path / "target"),
            "--evidence",
            str(report),
            "--profile-label",
            "workspace_release",
            "--",
            *command,
        ]
    )

    assert status == 17
    assert len(captured) == 1
    arguments = captured[0]
    assert arguments == [
        "--root",
        str(ROOT),
        "--control-root",
        str(ROOT),
        "--control-commit",
        "1" * 40,
        "--target-dir",
        str(tmp_path / "target"),
        "--out",
        str(report),
        "--cargo-home",
        str(tmp_path / "cargo-home"),
        "--cargo-cache-bundle-sha256",
        "c" * 64,
        "--cargo-cache-bundle-bytes",
        "456",
        "--cargo-cache-tree-sha256",
        "d" * 64,
        "--cargo-cache-tree-bytes",
        "7",
        "--cargo-cache-tree-files",
        "1",
        "--cargo-cache-tree-records",
        "3",
        "--rustup-home",
        str(tmp_path / "rustup-home"),
        "--qualification",
        str(qualification_path),
        "--qualification-sha256",
        qualification.file.sha256,
        "--qualification-bytes",
        str(qualification.file.size),
        "--qualification-artifact-id",
        "123",
        "--qualification-reviewed-by",
        "independent-reviewer",
        "--cargo-lock",
        str(tmp_path / "Cargo.lock"),
        "--cargo-lock-sha256",
        "a" * 64,
        "--cargo-lock-bytes",
        "123",
        "--source-commit",
        "1" * 40,
        "--manifest-tree-sha256",
        "b" * 64,
        "--rust-release",
        "1.93.1",
        "--jobs",
        "1",
        "--label",
        "workspace_release",
        "--",
        *command[1:],
    ]


def test_profile_dispatch_separates_measured_and_control_commits(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    qualification_path = _write_qualification(
        tmp_path / "qualification.json", _qualified()
    )
    qualification = CORRIDOR.load_qualification(qualification_path)
    monkeypatch.setenv("IROHA_CI_CARGO_HOME", str(tmp_path / "cargo-home"))
    monkeypatch.setenv("RUSTUP_HOME", str(tmp_path / "rustup-home"))
    command = list(CORRIDOR.PROFILE_COMMANDS["workspace_release"])
    args = CORRIDOR.parse_args(
        [
            "--root",
            str(tmp_path / "historical-source"),
            "--control-root",
            str(ROOT),
            "--control-commit",
            "2" * 40,
            "--qualification",
            str(qualification_path),
            "--cargo-lock",
            str(tmp_path / "Cargo.lock"),
            "--source-commit",
            "1" * 40,
            "--target-dir",
            str(tmp_path / "target"),
            "--evidence",
            str(tmp_path / "profile.json"),
            "--profile-label",
            "workspace_release",
            "--",
            *command,
        ]
    )

    arguments = CORRIDOR.profile_arguments(args, qualification)

    assert arguments[arguments.index("--root") + 1] == str(
        tmp_path / "historical-source"
    )
    assert arguments[arguments.index("--source-commit") + 1] == "1" * 40
    assert arguments[arguments.index("--control-root") + 1] == str(ROOT)
    assert arguments[arguments.index("--control-commit") + 1] == "2" * 40


@pytest.mark.parametrize(
    "command",
    (
        ["cargo", "build", "--locked", "--workspace"],
        ["cargo", "build", "--locked", "--workspace", "--release", "--all-features"],
        ["mold", "--run", "cargo", "build", "--locked", "--workspace", "--release"],
    ),
)
def test_profile_dispatch_rejects_nearby_or_wrapped_commands(
    tmp_path: Path, command: list[str]
) -> None:
    args = CORRIDOR.parse_args(
        [
            "--cargo-lock",
            str(tmp_path / "Cargo.lock"),
            "--source-commit",
            "1" * 40,
            "--target-dir",
            str(tmp_path / "target"),
            "--evidence",
            str(tmp_path / "profile.json"),
            "--profile-label",
            "workspace_release",
            "--",
            *command,
        ]
    )
    qualification = CORRIDOR.Qualification(
        artifact_id="123",
        cargo_cache_bundle_bytes=456,
        cargo_cache_bundle_sha256="c" * 64,
        cargo_cache_tree=CORRIDOR.profile.TreeFingerprint("d" * 64, 3, 1, 7),
        cargo_lock_bytes=123,
        cargo_lock_sha256="a" * 64,
        manifest_tree_sha256="b" * 64,
        reviewed_by="reviewer",
        rust_release="1.93.1",
    )
    with pytest.raises(ValueError, match="requires exactly"):
        CORRIDOR.profile_arguments(args, qualification)


def test_external_directory_validation_has_no_creation_side_effect(
    tmp_path: Path,
) -> None:
    root = tmp_path / "source"
    root.mkdir()
    rejected = root / "would-have-been-created"

    with pytest.raises(FileNotFoundError):
        CORRIDOR._canonical_external_directory(
            rejected, label="--target-dir", root=root
        )

    assert not rejected.exists()


def test_validation_failure_publishes_closed_invalid_evidence(tmp_path: Path) -> None:
    root = tmp_path / "repo"
    root.mkdir()
    (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    qualification = _write_qualification(root / "qualification.json", _qualified())
    target = tmp_path / "target"
    target.mkdir()
    evidence_path = tmp_path / "evidence.json"

    status = CORRIDOR.main(
        [
            "--root",
            str(root),
            "--qualification",
            str(qualification),
            "--cargo-lock",
            str(tmp_path / "missing" / "Cargo.lock"),
            "--source-commit",
            "1" * 40,
            "--target-dir",
            str(target),
            "--target-session",
            TARGET_SESSION,
            "--evidence",
            str(evidence_path),
            "--",
            "cargo",
            "build",
            "--locked",
        ]
    )

    assert status == 2
    evidence = json.loads(evidence_path.read_text(encoding="utf-8"))
    assert set(evidence) == {
        "cargo_cache",
        "cargo_commands",
        "cargo_subcommand",
        "command",
        "error",
        "qualification",
            "returncode",
            "rustup_tree",
        "schema_version",
        "snapshot",
        "source",
        "source_commit",
        "target",
        "tools",
        "valid",
    }
    assert evidence["valid"] is False
    assert evidence["returncode"] is None
    assert evidence["error"].startswith("FileNotFoundError:")
    assert evidence["qualification"]["artifact_id"] == "123"


def test_evidence_write_rejects_reserved_path_replacement(tmp_path: Path) -> None:
    root = tmp_path / "root"
    root.mkdir()
    target = tmp_path / "target"
    target.mkdir()
    path = tmp_path / "evidence.json"
    descriptor, reserved, identity = CORRIDOR._reserve_evidence(
        path, root=root, target_dir=target
    )
    held = tmp_path / "held-evidence"
    foreign = tmp_path / "foreign"
    foreign.write_text("caller survives\n", encoding="utf-8")
    try:
        os.replace(path, held)
        os.replace(foreign, path)
        with pytest.raises(ValueError, match="path was replaced"):
            CORRIDOR._write_evidence(
                descriptor,
                reserved,
                identity,
                {"schema_version": 1, "valid": False},
            )
    finally:
        os.close(descriptor)
    assert path.read_text(encoding="utf-8") == "caller survives\n"
    assert held.read_bytes() == b""


def test_ordinary_state_path_is_stable_and_exclusively_owned(tmp_path: Path) -> None:
    first = CORRIDOR._private_state_path(tmp_path / "lane-a.json")
    second = CORRIDOR._private_state_path(tmp_path / "lane-b.json")
    assert first == second == tmp_path / CORRIDOR.PRIVATE_STATE_DIRECTORY

    state = CORRIDOR.profile.create_private_state(first)
    try:
        with pytest.raises(FileExistsError):
            CORRIDOR.profile.create_private_state(second)
    finally:
        CORRIDOR.profile.remove_private_state(state)
    assert not first.exists()


def test_reusable_target_is_session_and_root_bound_and_exclusively_leased(
    tmp_path: Path,
) -> None:
    source = tmp_path / "source"
    source.mkdir()
    target = tmp_path / "target"
    commit = "1" * 40
    first = CORRIDOR.cargo_target.acquire_target(
        target,
        source_root=source,
        source_commit=commit,
        session=TARGET_SESSION,
    )
    try:
        assert first.reused is False
        assert CORRIDOR.cargo_target.fingerprint_json(first.fingerprint()) == {
            "bytes": 0,
            "files": 0,
            "hardlink_sets": 0,
            "hardlinked_files": 0,
            "records": 0,
            "sha256": hashlib.sha256(b"").hexdigest(),
        }
        with pytest.raises(ValueError, match="concurrent use"):
            CORRIDOR.cargo_target.acquire_target(
                target,
                source_root=source,
                source_commit=commit,
                session=TARGET_SESSION,
            )
    finally:
        first.release()

    artifact = target / "debug" / "artifact"
    artifact.parent.mkdir()
    artifact.write_bytes(b"ordinary cargo output")
    second = CORRIDOR.cargo_target.acquire_target(
        target,
        source_root=source,
        source_commit=commit,
        session=TARGET_SESSION,
    )
    try:
        assert second.reused is True
        assert second.fingerprint().files == 1
        with pytest.raises(ValueError, match="wrong session or root identity"):
            CORRIDOR.cargo_target.acquire_target(
                target,
                source_root=source,
                source_commit=commit,
                session="f" * 64,
            )
    finally:
        second.release()


def test_target_rejects_preplant_links_and_escaping_hardlinks(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    preplanted = tmp_path / "preplanted"
    preplanted.mkdir()
    preplanted.chmod(0o700)
    with pytest.raises(ValueError, match="lacks the exclusive provenance marker"):
        CORRIDOR.cargo_target.acquire_target(
            preplanted,
            source_root=source,
            source_commit="1" * 40,
            session=TARGET_SESSION,
        )

    target = tmp_path / "target"
    lease = CORRIDOR.cargo_target.acquire_target(
        target,
        source_root=source,
        source_commit="1" * 40,
        session=TARGET_SESSION,
    )
    try:
        outside = tmp_path / "outside"
        outside.write_bytes(b"shared inode")
        os.link(outside, target / "hardlink")
        with pytest.raises(ValueError, match="hardlink escapes"):
            lease.fingerprint()
        (target / "hardlink").unlink()
        link = target / "symlink"
        try:
            link.symlink_to(outside)
        except OSError:
            pytest.skip("host cannot create symlinks")
        with pytest.raises(ValueError, match="contains a link"):
            lease.fingerprint()
        link.unlink()
    finally:
        lease.release()


def test_cargo_child_ancestor_configuration_is_forbidden(tmp_path: Path) -> None:
    child = tmp_path / "runner" / "evidence" / "state"
    child.mkdir(parents=True)
    CORRIDOR.cargo_target.assert_no_ancestor_cargo_config(child)
    cargo_config = tmp_path / "runner" / ".cargo" / "config.toml"
    cargo_config.parent.mkdir()
    cargo_config.write_text('[build]\nrustc-wrapper = "attacker"\n', encoding="utf-8")
    with pytest.raises(ValueError, match="ancestor configuration is forbidden"):
        CORRIDOR.cargo_target.assert_no_ancestor_cargo_config(child)


def test_snapshot_lock_content_or_identity_mutation_fails_closed(
    tmp_path: Path,
) -> None:
    snapshot = tmp_path / "snapshot"
    snapshot.mkdir()
    lock = snapshot / "Cargo.lock"
    payload = b'version = 4\n\n[[package]]\nname = "fixture"\nversion = "1.0.0"\n'
    lock.write_bytes(payload)
    lock.chmod(0o400)
    qualification = CORRIDOR.Qualification(
        artifact_id="123",
        cargo_cache_bundle_bytes=456,
        cargo_cache_bundle_sha256="c" * 64,
        cargo_cache_tree=CORRIDOR.profile.TreeFingerprint("d" * 64, 3, 1, 7),
        cargo_lock_bytes=len(payload),
        cargo_lock_sha256=hashlib.sha256(payload).hexdigest(),
        manifest_tree_sha256="b" * 64,
        reviewed_by="fixture-reviewer",
        rust_release="1.93.1",
    )
    opening = CORRIDOR.snapshot_lock_identity(snapshot, qualification)
    CORRIDOR.assert_snapshot_lock_unchanged(snapshot, qualification, opening)

    lock.chmod(0o600)
    lock.write_bytes(payload.replace(b"fixture", b"mutated"))
    lock.chmod(0o400)
    with pytest.raises(ValueError, match="SHA-256 changed"):
        CORRIDOR.assert_snapshot_lock_unchanged(snapshot, qualification, opening)


def test_exact_clean_source_rejects_tracked_and_untracked_bytes(
    tmp_path: Path,
) -> None:
    git = shutil.which("git")
    assert git is not None
    root = tmp_path / "repo"
    root.mkdir()
    (root / ".gitignore").write_text("ignored.tmp\n", encoding="utf-8")
    tracked = root / "tracked.txt"
    tracked.write_text("sealed\n", encoding="utf-8")
    environment = os.environ.copy()
    environment.update(
        {
            "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
            "GIT_AUTHOR_NAME": "Fixture",
            "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
            "GIT_COMMITTER_NAME": "Fixture",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_NOSYSTEM": "1",
        }
    )
    subprocess.run([git, "init", "-q", str(root)], env=environment, check=True)
    subprocess.run([git, "-C", str(root), "add", "."], env=environment, check=True)
    subprocess.run(
        [git, "-C", str(root), "commit", "-q", "-m", "fixture"],
        env=environment,
        check=True,
    )
    revision = subprocess.check_output(
        [git, "-C", str(root), "rev-parse", "HEAD"],
        env=environment,
        text=True,
    ).strip()
    safe_cwd = tmp_path

    paths = CORRIDOR.profile.require_clean_source_at_commit(
        root, environment, git, safe_cwd, revision
    )
    assert paths == [".gitignore", "tracked.txt"]
    (root / "ignored.tmp").write_text("allowed\n", encoding="utf-8")
    CORRIDOR.profile.require_clean_source_at_commit(
        root, environment, git, safe_cwd, revision
    )

    tracked.write_text("modified\n", encoding="utf-8")
    with pytest.raises(ValueError, match="exactly clean"):
        CORRIDOR.profile.require_clean_source_at_commit(
            root, environment, git, safe_cwd, revision
        )
    tracked.write_text("sealed\n", encoding="utf-8")
    (root / "untracked.txt").write_text("unreviewed\n", encoding="utf-8")
    with pytest.raises(ValueError, match="exactly clean"):
        CORRIDOR.profile.require_clean_source_at_commit(
            root, environment, git, safe_cwd, revision
        )


@pytest.mark.parametrize("index_flag", ("--assume-unchanged", "--skip-worktree"))
def test_exact_clean_source_rejects_hidden_index_entries(
    tmp_path: Path, index_flag: str
) -> None:
    git = shutil.which("git")
    assert git is not None
    root = tmp_path / "repo"
    root.mkdir()
    tracked = root / "tracked.txt"
    tracked.write_text("sealed\n", encoding="utf-8")
    environment = os.environ.copy()
    environment.update(
        {
            "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
            "GIT_AUTHOR_NAME": "Fixture",
            "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
            "GIT_COMMITTER_NAME": "Fixture",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_NOSYSTEM": "1",
        }
    )
    subprocess.run([git, "init", "-q", str(root)], env=environment, check=True)
    subprocess.run([git, "-C", str(root), "add", "."], env=environment, check=True)
    subprocess.run(
        [git, "-C", str(root), "commit", "-q", "-m", "fixture"],
        env=environment,
        check=True,
    )
    revision = subprocess.check_output(
        [git, "-C", str(root), "rev-parse", "HEAD"],
        env=environment,
        text=True,
    ).strip()
    subprocess.run(
        [git, "-C", str(root), "update-index", index_flag, "tracked.txt"],
        env=environment,
        check=True,
    )
    tracked.write_text("hidden mutation\n", encoding="utf-8")

    with pytest.raises(ValueError, match="hidden, sparse"):
        CORRIDOR.profile.require_clean_source_at_commit(
            root, environment, git, tmp_path, revision
        )


def test_exact_clean_source_hashes_commit_blobs_without_clean_filters(
    tmp_path: Path,
) -> None:
    git = shutil.which("git")
    assert git is not None
    root = tmp_path / "repo"
    root.mkdir()
    (root / ".gitattributes").write_text(
        "tracked.txt filter=conceal\n", encoding="utf-8"
    )
    tracked = root / "tracked.txt"
    tracked.write_text("sealed\n", encoding="utf-8")
    environment = os.environ.copy()
    environment.update(
        {
            "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
            "GIT_AUTHOR_NAME": "Fixture",
            "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
            "GIT_COMMITTER_NAME": "Fixture",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_NOSYSTEM": "1",
        }
    )
    subprocess.run([git, "init", "-q", str(root)], env=environment, check=True)
    subprocess.run(
        [
            git,
            "-C",
            str(root),
            "config",
            "filter.conceal.clean",
            "sed 's/.*/sealed/'",
        ],
        env=environment,
        check=True,
    )
    subprocess.run(
        [git, "-C", str(root), "config", "filter.conceal.smudge", "cat"],
        env=environment,
        check=True,
    )
    subprocess.run([git, "-C", str(root), "add", "."], env=environment, check=True)
    subprocess.run(
        [git, "-C", str(root), "commit", "-q", "-m", "fixture"],
        env=environment,
        check=True,
    )
    revision = subprocess.check_output(
        [git, "-C", str(root), "rev-parse", "HEAD"],
        env=environment,
        text=True,
    ).strip()
    tracked.write_text("mutant\n", encoding="utf-8")
    assert subprocess.check_output(
        [git, "-C", str(root), "status", "--porcelain=v1"], env=environment
    ) == b""

    with pytest.raises(ValueError, match="tracked bytes differ"):
        CORRIDOR.profile.require_clean_source_at_commit(
            root, environment, git, tmp_path, revision
        )


def test_exact_clean_source_snapshots_inert_gitlink_without_checkout(
    tmp_path: Path,
) -> None:
    git = shutil.which("git")
    assert git is not None
    root = tmp_path / "repo"
    root.mkdir()
    (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    environment = os.environ.copy()
    environment.update(
        {
            "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
            "GIT_AUTHOR_NAME": "Fixture",
            "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
            "GIT_COMMITTER_NAME": "Fixture",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_NOSYSTEM": "1",
        }
    )
    subprocess.run([git, "init", "-q", str(root)], env=environment, check=True)
    subprocess.run([git, "-C", str(root), "add", "."], env=environment, check=True)
    subprocess.run(
        [git, "-C", str(root), "commit", "-q", "-m", "fixture"],
        env=environment,
        check=True,
    )
    gitlink_oid = subprocess.check_output(
        [git, "-C", str(root), "rev-parse", "HEAD"],
        env=environment,
        text=True,
    ).strip()
    subprocess.run(
        [
            git,
            "-C",
            str(root),
            "update-index",
            "--add",
            "--cacheinfo",
            f"160000,{gitlink_oid},optional-docs",
        ],
        env=environment,
        check=True,
    )
    subprocess.run(
        [git, "-C", str(root), "commit", "-q", "-m", "add gitlink"],
        env=environment,
        check=True,
    )
    revision = subprocess.check_output(
        [git, "-C", str(root), "rev-parse", "HEAD"],
        env=environment,
        text=True,
    ).strip()
    paths = CORRIDOR.profile.require_clean_source_at_commit(
        root, environment, git, tmp_path, revision
    )
    gitlinks = CORRIDOR.profile.gitlinks_at_commit(
        root, environment, git, tmp_path, revision
    )
    assert paths == ["Cargo.toml", "optional-docs"]
    assert gitlinks == {"optional-docs": gitlink_oid}

    opening = CORRIDOR.profile.source_fingerprint(root, paths, gitlinks=gitlinks)
    snapshot = tmp_path / "snapshot"
    copied = CORRIDOR.profile.capture_source_snapshot(
        root, paths, snapshot, gitlinks=gitlinks
    )
    assert copied == opening
    assert (snapshot / "optional-docs").is_dir()
    assert list((snapshot / "optional-docs").iterdir()) == []
    CORRIDOR.profile.build_minimal_git_database(
        caller_root=root,
        snapshot=snapshot,
        git=git,
        environment=environment,
        safe_cwd=tmp_path,
        expected_commit=revision,
    )
    assert subprocess.check_output(
        [git, "-C", str(snapshot), "rev-parse", "HEAD"],
        env=environment,
        text=True,
    ).strip() == revision
    assert subprocess.check_output(
        [git, "-C", str(snapshot), "show", "HEAD:Cargo.toml"],
        env=environment,
    ) == b"[workspace]\n"
    assert subprocess.check_output(
        [git, "-C", str(snapshot), "ls-files", "--stage", "optional-docs"],
        env=environment,
        text=True,
    ).startswith(f"160000 {gitlink_oid} 0\t")
    CORRIDOR.profile.assert_snapshot_git_unchanged(
        snapshot=snapshot,
        git=git,
        expected_commit=revision,
        safe_cwd=tmp_path,
        environment=environment,
    )

    (root / "optional-docs").mkdir()
    CORRIDOR.profile.require_clean_source_at_commit(
        root, environment, git, tmp_path, revision
    )
    (root / "optional-docs" / "unreviewed").write_text("bytes\n", encoding="utf-8")
    with pytest.raises(ValueError, match="inert and empty"):
        CORRIDOR.profile.require_clean_source_at_commit(
            root, environment, git, tmp_path, revision
        )


def test_child_environment_overrides_commit_spoofing(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("IROHA_GIT_COMMIT_HASH", "0" * 40)
    monkeypatch.setenv("VERGEN_GIT_SHA", "0" * 40)
    sealed = "a" * 40
    environment = CORRIDOR._child_environment(
        snapshot=tmp_path / "snapshot",
        target_dir=tmp_path / "target",
        cargo=tmp_path / "cargo",
        cargo_home=tmp_path / "private-cargo-home",
        rustup_home=tmp_path / "private-rustup-home",
        rustc=tmp_path / "rustc",
        state=tmp_path / "state",
        pass_env=(),
        source_commit=sealed,
    )
    assert environment["IROHA_GIT_COMMIT_HASH"] == sealed
    assert environment["VERGEN_GIT_SHA"] == sealed
    assert environment["RUSTUP_HOME"] == str(tmp_path / "private-rustup-home")

    with pytest.raises(SystemExit):
        CORRIDOR.parse_args(
            [
                "--cargo-lock",
                str(tmp_path / "Cargo.lock"),
                "--source-commit",
                sealed,
                "--target-dir",
                str(tmp_path / "target"),
                "--target-session",
                TARGET_SESSION,
                "--evidence",
                str(tmp_path / "evidence.json"),
                "--pass-env",
                "VERGEN_GIT_SHA",
                "--",
                "cargo",
                "build",
                "--locked",
            ]
        )


@pytest.mark.parametrize(
    "command",
    (
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        ["cargo", "fmt", "--all", "--", "--check"],
        ["cargo", "build", "--locked", "--workspace"],
        ["mold", "--run", "cargo", "llvm-cov", "nextest", "--locked"],
        [
            "rust-ci",
            "--packages",
            "iroha_core,iroha_data_model",
            "--checks",
            "clippy,build,test,doc",
        ],
    ),
)
def test_supported_commands_are_finite_and_locked(command: list[str]) -> None:
    CORRIDOR.validate_command(command)


def test_supplemental_tool_inventory_covers_every_wired_cargo_lane() -> None:
    commands = [
        ["cargo", "fmt", "--all", "--", "--check"],
        ["cargo", "clippy", "--locked", "--workspace"],
        ["cargo", "llvm-cov", "nextest", "--locked", "--doc"],
        ["cargo", "doc", "--locked", "--workspace"],
        ["mold", "--run", "cargo", "build", "--locked"],
    ]
    assert CORRIDOR.required_supplemental_tools(commands) == (
        "cargo-clippy",
        "cargo-fmt",
        "cargo-llvm-cov",
        "cargo-nextest",
        "clippy-driver",
        "mold",
        "rustdoc",
        "rustfmt",
    )


def test_required_cargo_release_parser_is_exact() -> None:
    assert CORRIDOR.profile.cargo_release("cargo 1.93.1 (fixture)\n") == "1.93.1"
    with pytest.raises(ValueError, match="valid release"):
        CORRIDOR.profile.cargo_release("cargo 1.93.1\n")


@pytest.mark.parametrize(
    "command",
    (
        ["cargo", "build", "--workspace"],
        ["cargo", "+nightly", "build", "--locked"],
        ["cargo", "install", "cargo-fuzz", "--locked"],
        ["env", "cargo", "build", "--locked"],
        ["cargo", "test", "--locked", "--offline"],
        ["cargo", "build", "--locked", "--target-dir", "/tmp/escape"],
        ["mold", "--run", "cargo", "llvm-cov", "nextest"],
        ["rust-ci", "--packages", "iroha_core;touch-pwned", "--checks", "build"],
    ),
)
def test_unsupported_or_ambiguous_commands_fail_closed(command: list[str]) -> None:
    with pytest.raises((ValueError, CORRIDOR._rust_ci_module().ClassificationError)):
        CORRIDOR.validate_command(command)


def test_direct_corridor_import_needs_no_optional_site_packages() -> None:
    """A stock hosted-runner Python can validate direct Cargo lanes."""

    source = inspect.getsource(CORRIDOR)
    assert "\nimport rust_ci\n" not in source
    result = subprocess.run(
        [sys.executable, "-S", str(ROOT / "scripts/run_authenticated_cargo.py"), "--help"],
        cwd=ROOT,
        check=False,
        capture_output=True,
        text=True,
    )
    assert result.returncode == 0, result.stderr


def test_execution_order_has_pre_and_post_identity_checkpoints() -> None:
    source = inspect.getsource(CORRIDOR.run)
    qualification = source.index("qualification = load_qualification")
    first_child_capable_read = source.index("root = args.root.resolve")
    first_checkpoint = source.index("checkpoint()", source.index("for raw_command"))
    child = source.index("subprocess.run(command", first_checkpoint)
    second_checkpoint = source.index("checkpoint()", child)
    assert qualification < first_child_capable_read
    assert first_checkpoint < child < second_checkpoint
    assert "assert_authenticated_lock_unchanged" in inspect.getsource(
        CORRIDOR.run
    )
    assert "assert_snapshot_lock_unchanged" in inspect.getsource(CORRIDOR.run)
    assert "assert_qualification_unchanged" in inspect.getsource(CORRIDOR.run)
