"""Tests for execution-free compile-unit baseline qualification."""

from __future__ import annotations

import ast
import hashlib
import importlib.util
import json
import sys
from pathlib import Path

import pytest


SCRIPT = Path(__file__).resolve().parents[1] / "qualify_compile_unit_baseline.py"
SPEC = importlib.util.spec_from_file_location("qualify_compile_unit_baseline", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
sys.path.insert(0, str(SCRIPT.parent))
try:
    SPEC.loader.exec_module(MODULE)
finally:
    sys.path.pop(0)


def profile(lane: str, *, revision: str = "a" * 40) -> dict[str, object]:
    return {
        "lane": lane,
        "compile_units": 10,
        "unit_inventory_sha256": "1" * 64,
        "sha256": ("%x" % (len(lane) % 16)) * 64,
        "message_log_bytes": 123,
        "message_log_sha256": "2" * 64,
        "revision_identity": {
            "git_revision": revision,
            "source_sha256": "3" * 64,
            "manifest_tree_sha256": "4" * 64,
            "cargo_lock_sha256": "5" * 64,
            "cargo_lock_bytes": 456,
            "cargo_cache_bundle_sha256": "8" * 64,
            "cargo_cache_bundle_bytes": 789,
            "cargo_cache_tree_sha256": "9" * 64,
            "cargo_cache_tree_bytes": 11,
            "cargo_cache_tree_files": 2,
            "cargo_cache_tree_records": 4,
            "qualification_sha256": "7" * 64,
            "qualification_bytes": 789,
            "qualification_artifact_id": "123",
            "qualification_reviewed_by": "source-reviewer",
        },
        "comparison_identity": {
            "host": {"machine": "fixture"},
            "jobs": 1,
            "path": "/sealed/tools",
            "required_rust_release": "1.93.1",
            "rustup_tree": {
                "bytes": 42,
                "files": 2,
                "records": 3,
                "sha256": "a" * 64,
            },
            "selected_env": {},
            "toolchain": {"rustc": {"sha256": "6" * 64}},
        },
    }


def paths_and_profiles(tmp_path: Path) -> tuple[list[Path], dict[Path, dict[str, object]]]:
    paths = [tmp_path / f"{lane}.json" for lane in MODULE.budget.REQUIRED_LANES]
    return paths, {
        path: profile(lane)
        for path, lane in zip(paths, MODULE.budget.REQUIRED_LANES)
    }


PROFILE_BUNDLE = MODULE.BundleIdentity(
    len(b"reviewed-profile-bundle"),
    hashlib.sha256(b"reviewed-profile-bundle").hexdigest(),
    (1, 2, 3, 1, len(b"reviewed-profile-bundle"), 4, 5),
)


def test_qualifier_has_no_process_or_cargo_execution_path() -> None:
    tree = ast.parse(SCRIPT.read_text(encoding="utf-8"))
    imported = {
        alias.name
        for node in ast.walk(tree)
        if isinstance(node, (ast.Import, ast.ImportFrom))
        for alias in node.names
    }
    assert "subprocess" not in imported


def test_four_profiles_derive_exact_qualified_baseline(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    paths, profiles = paths_and_profiles(tmp_path)
    monkeypatch.setattr(MODULE.budget, "load_profile", profiles.__getitem__)
    baseline = MODULE.qualified_baseline(
        paths,
        baseline_revision="a" * 40,
        artifact_id="123",
        profile_bundle=PROFILE_BUNDLE,
        reviewed_by="release-reviewer",
    )
    assert baseline["baseline_identity"]["status"] == "qualified"
    assert baseline["baseline_identity"]["cargo_lock_bytes"] == 456
    assert baseline["baseline_identity"]["cargo_cache_bundle_sha256"] == "8" * 64
    assert baseline["baseline_identity"]["cargo_cache_tree_sha256"] == "9" * 64
    assert baseline["baseline_identity"]["qualification_sha256"] == "7" * 64
    assert baseline["baseline_identity"]["qualification_bytes"] == 789
    assert baseline["baseline_identity"]["qualification_artifact_id"] == "123"
    assert (
        baseline["baseline_identity"]["qualification_reviewed_by"]
        == "source-reviewer"
    )
    assert set(baseline["lanes"]) == set(MODULE.budget.REQUIRED_LANES)
    assert all(row["compile_units"] == 10 for row in baseline["lanes"].values())
    assert baseline["review"]["profile_bundle_bytes"] == PROFILE_BUNDLE.bytes
    assert baseline["review"]["profile_bundle_sha256"] == PROFILE_BUNDLE.sha256
    assert len(baseline["review"]["lane_records_sha256"]) == 64


def test_duplicate_or_wrong_revision_is_rejected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    paths, profiles = paths_and_profiles(tmp_path)
    profiles[paths[-1]] = profile(next(iter(MODULE.budget.REQUIRED_LANES)))
    monkeypatch.setattr(MODULE.budget, "load_profile", profiles.__getitem__)
    with pytest.raises(MODULE.budget.CompileUnitContractError, match="duplicate"):
        MODULE.qualified_baseline(
            paths,
            baseline_revision="a" * 40,
            artifact_id="123",
            profile_bundle=PROFILE_BUNDLE,
            reviewed_by="reviewer",
        )

    paths, profiles = paths_and_profiles(tmp_path)
    monkeypatch.setattr(MODULE.budget, "load_profile", profiles.__getitem__)
    with pytest.raises(MODULE.budget.CompileUnitContractError, match="baseline-revision"):
        MODULE.qualified_baseline(
            paths,
            baseline_revision="b" * 40,
            artifact_id="123",
            profile_bundle=PROFILE_BUNDLE,
            reviewed_by="reviewer",
        )


def test_mixed_revision_or_comparison_identity_is_rejected(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    paths, profiles = paths_and_profiles(tmp_path)
    profiles[paths[-1]] = profile(list(MODULE.budget.REQUIRED_LANES)[-1], revision="b" * 40)
    monkeypatch.setattr(MODULE.budget, "load_profile", profiles.__getitem__)
    with pytest.raises(MODULE.budget.CompileUnitContractError, match="do not share one revision"):
        MODULE.qualified_baseline(
            paths,
            baseline_revision="a" * 40,
            artifact_id="123",
            profile_bundle=PROFILE_BUNDLE,
            reviewed_by="reviewer",
        )

    paths, profiles = paths_and_profiles(tmp_path)
    profiles[paths[-1]]["comparison_identity"] = {"host": {"machine": "other"}}
    monkeypatch.setattr(MODULE.budget, "load_profile", profiles.__getitem__)
    with pytest.raises(MODULE.budget.CompileUnitContractError, match="do not share one host"):
        MODULE.qualified_baseline(
            paths,
            baseline_revision="a" * 40,
            artifact_id="123",
            profile_bundle=PROFILE_BUNDLE,
            reviewed_by="reviewer",
        )


def test_publish_is_exclusive_and_byte_exact(tmp_path: Path) -> None:
    target = tmp_path / "baseline.json"
    document = {"schema_version": 3, "value": "reviewed"}
    MODULE.publish_exclusive(target, document)
    assert json.loads(target.read_text(encoding="utf-8")) == document
    assert target.stat().st_nlink == 1
    with pytest.raises(FileExistsError):
        MODULE.publish_exclusive(target, document)


def test_failed_post_link_publish_removes_only_its_owned_output(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    target = tmp_path / "baseline.json"
    real_fsync = MODULE.os.fsync
    calls = 0

    def failing_directory_fsync(descriptor: int) -> None:
        nonlocal calls
        calls += 1
        if calls == 2:
            raise OSError("forced directory sync failure")
        real_fsync(descriptor)

    monkeypatch.setattr(MODULE.os, "fsync", failing_directory_fsync)
    with pytest.raises(OSError, match="forced directory sync failure"):
        MODULE.publish_exclusive(
            target,
            {"schema_version": 3, "value": "reviewed"},
        )
    assert not target.exists()
    assert not list(tmp_path.glob(".baseline.json.qualify-*"))


def test_profile_bundle_is_deterministic_and_reauthenticated(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    reports = []
    for lane in MODULE.budget.REQUIRED_LANES:
        report = tmp_path / f"{lane}.json"
        message = tmp_path / f"{lane}.json.jsonl"
        stderr = tmp_path / f"{lane}.json.stderr.log"
        message.write_text("{}\n", encoding="utf-8")
        stderr.write_text("", encoding="utf-8")
        report.write_text(
            json.dumps(
                {
                    "result": {
                        "message_log": message.name,
                        "stderr_log": stderr.name,
                    }
                }
            ),
            encoding="utf-8",
        )
        reports.append(report)

    monkeypatch.setattr(
        MODULE.budget,
        "load_profile",
        lambda path: profile(Path(path).name.removesuffix(".json")),
    )
    first = tmp_path / "first.zip"
    second = tmp_path / "second.zip"
    first_identity = MODULE.build_bundle(first, reports)
    second_identity = MODULE.build_bundle(second, list(reversed(reports)))
    assert first_identity == second_identity

    inspection = MODULE.inspect_bundle(first, working_directory=tmp_path)
    try:
        assert inspection.identity == first_identity
        assert len(inspection.profile_paths) == len(MODULE.budget.REQUIRED_LANES)
    finally:
        MODULE.shutil.rmtree(inspection.root)

    original_read = MODULE.zipfile.ZipFile.read
    monkeypatch.setattr(
        MODULE.zipfile.ZipFile,
        "read",
        lambda *_args, **_kwargs: (_ for _ in ()).throw(
            AssertionError("qualification buffered a complete ZIP member")
        ),
    )
    streamed = MODULE.inspect_bundle(first, working_directory=tmp_path)
    MODULE.shutil.rmtree(streamed.root)
    monkeypatch.setattr(MODULE.zipfile.ZipFile, "read", original_read)

    tampered = bytearray(first.read_bytes())
    offset = tampered.index(b"{}\n")
    tampered[offset] ^= 1
    broken = tmp_path / "broken.zip"
    broken.write_bytes(tampered)
    with pytest.raises((ValueError, MODULE.zipfile.BadZipFile)):
        MODULE.inspect_bundle(broken, working_directory=tmp_path)


def test_actions_artifact_coordinate_is_downloaded_and_bound(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    inner = tmp_path / MODULE.BUNDLE_NAME
    inner.write_bytes(b"reviewed profile evidence")
    seen: list[tuple[str, str]] = []

    def download(
        repository: str,
        artifact_id: str,
        token: str,
        maximum: int,
        destination: Path,
    ) -> Path:
        seen.append((repository, artifact_id))
        assert token == "runtime-secret"
        assert maximum == MODULE.MAX_BUNDLE_BYTES + MODULE.MAX_OUTER_OVERHEAD
        if artifact_id != "314159":
            raise ValueError("GitHub artifact request failed with HTTP 404")
        with MODULE.zipfile.ZipFile(destination, "w") as archive:
            archive.writestr(MODULE.BUNDLE_NAME, inner.read_bytes())
        return destination

    monkeypatch.setattr(MODULE.artifact_transport, "download_artifact", download)
    outer, bundle, identity = MODULE.download_actions_bundle(
        "hyperledger/iroha",
        "314159",
        "runtime-secret",
        working_directory=tmp_path,
    )
    try:
        assert bundle.read_bytes() == inner.read_bytes()
        assert identity.sha256 == hashlib.sha256(inner.read_bytes()).hexdigest()
        assert seen == [("hyperledger/iroha", "314159")]
    finally:
        outer.unlink()
        bundle.unlink()

    with pytest.raises(ValueError, match="HTTP 404"):
        MODULE.download_actions_bundle(
            "hyperledger/iroha",
            "271828",
            "runtime-secret",
            working_directory=tmp_path,
        )


def test_actions_artifact_rejects_unrelated_or_extra_members(tmp_path: Path) -> None:
    outer = tmp_path / "outer.zip"
    with MODULE.zipfile.ZipFile(outer, "w") as archive:
        archive.writestr("unrelated.zip", b"not the reviewed bundle")
        archive.writestr(MODULE.BUNDLE_NAME, b"candidate")
    with pytest.raises(ValueError, match="exactly one"):
        MODULE.extract_actions_bundle(outer, tmp_path / "downloaded.zip")
