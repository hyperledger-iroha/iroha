"""Tests for the execution-free schema-v3 compile-unit evaluator."""

from __future__ import annotations

import ast
import copy
import hashlib
import importlib.util
import json
import sys
from pathlib import Path

import pytest


MODULE_PATH = Path(__file__).resolve().parents[1] / "check_compile_unit_budget.py"
SPEC = importlib.util.spec_from_file_location("check_compile_unit_budget", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)
CHECKED_BASELINE = MODULE_PATH.resolve().parents[1] / "ci" / "compile_unit_baselines.json"


def _cargo_message(index: int, *, fresh: bool = False) -> dict[str, object]:
    return {
        "reason": "compiler-artifact",
        "package_id": f"path+file:///sealed/source/crates/unit-{index}#unit-{index}@1.0.0",
        "target": {
            "name": f"unit_{index}",
            "kind": ["lib"],
            "crate_types": ["lib"],
            "src_path": f"/sealed/source/crates/unit-{index}/src/lib.rs",
        },
        "profile": {
            "opt_level": "0",
            "debuginfo": 2,
            "debug_assertions": True,
            "overflow_checks": True,
            "test": False,
        },
        "features": ["std"],
        "fresh": fresh,
    }


def test_distinct_same_version_path_packages_remain_two_compile_units() -> None:
    first = _cargo_message(0)
    first["package_id"] = "path+file:///sealed/source/crates/first#same@1.0.0"
    second = copy.deepcopy(first)
    second["package_id"] = "path+file:///sealed/source/crates/second#same@1.0.0"
    payload = b"".join(
        MODULE.canonical_json_bytes(message) + b"\n"
        for message in (first, second)
    )
    inventory, fresh, compiled = MODULE.parse_cargo_messages(payload, "fixture")
    assert len(inventory) == 2
    assert fresh == 0
    assert compiled == 2


def _profile(
    directory: Path,
    *,
    lane: str,
    units: int = 2,
    revision: str = "1" * 40,
    lock_sha256: str = "2" * 64,
    cargo_args: list[str] | None = None,
) -> Path:
    report_path = directory / f"{lane}.json"
    message_path = directory / f"{lane}.jsonl"
    messages = [_cargo_message(index) for index in range(units)]
    message_payload = b"".join(
        MODULE.canonical_json_bytes(message) + b"\n" for message in messages
    )
    message_path.write_bytes(message_payload)
    inventory, fresh, compiled = MODULE.parse_cargo_messages(
        message_payload, str(message_path)
    )
    inputs = {
        "cargo_args": cargo_args
        or [
            *MODULE.REQUIRED_LANES[lane],
            "--locked",
            "--offline",
            "--message-format",
            "json-render-diagnostics",
            "--timings",
            "--jobs",
            "1",
        ],
        "cargo_lock_bytes": 123,
        "cargo_lock_sha256": lock_sha256,
        "git_revision": revision,
        "host": {"machine": "fixture", "logical_cpus": 8},
        "jobs": 1,
        "label": lane,
        "manifest_tree": {"sha256": "3" * 64},
        "path": "/sealed/tools",
        "profile_mode": "cold",
        "qualification": {
            "artifact_id": "123",
            "bytes": 456,
            "cargo_cache_bundle_bytes": 789,
            "cargo_cache_bundle_sha256": "8" * 64,
            "cargo_cache_tree": {
                "bytes": 11,
                "files": 2,
                "records": 4,
                "sha256": "9" * 64,
            },
            "reviewed_by": "independent-reviewer",
            "sha256": "7" * 64,
        },
        "required_rust_release": "1.93.1",
        "rustup_tree": {
            "bytes": 42,
            "files": 2,
            "records": 3,
            "sha256": "a" * 64,
        },
        "private_rustup_input": {
            "bytes": 42,
            "files": 2,
            "records": 3,
            "sha256": "a" * 64,
        },
        "selected_env": {"SOURCE_DATE_EPOCH": "1"},
        "source": {"sha256": "4" * 64},
        "toolchain": {
            "cargo": {"sha256": "5" * 64, "version": "cargo 1.93.1"},
            "rustc": {"sha256": "6" * 64, "version": "rustc 1.93.1"},
        },
    }
    input_sha256 = MODULE.sha256_bytes(MODULE.canonical_json_bytes(inputs))
    report = {
        "schema_version": 3,
        "valid": True,
        "input": inputs,
        "input_sha256": input_sha256,
        "input_validation": {
            "stable": True,
            "changed_fields": [],
            "post_input": copy.deepcopy(inputs),
            "post_input_sha256": input_sha256,
        },
        "result": {
            "returncode": 0,
            "compiled_units": compiled,
            "fresh_units": fresh,
            "message_log": message_path.name,
            "message_log_bytes": len(message_payload),
            "message_log_sha256": hashlib.sha256(message_payload).hexdigest(),
            "unit_identity": MODULE.ARTIFACT_IDENTITY,
            "unit_inventory": inventory,
            "unit_inventory_sha256": MODULE.sha256_bytes(
                MODULE.canonical_json_bytes(inventory)
            ),
        },
    }
    report_path.write_text(json.dumps(report), encoding="utf-8")
    return report_path


def _comparison_identity() -> dict[str, object]:
    return {
        "host": {"machine": "fixture", "logical_cpus": 8},
        "jobs": 1,
        "path": "/sealed/tools",
        "required_rust_release": "1.93.1",
        "rustup_tree": {
            "bytes": 42,
            "files": 2,
            "records": 3,
            "sha256": "a" * 64,
        },
        "selected_env": {"SOURCE_DATE_EPOCH": "1"},
        "toolchain": {
            "cargo": {"sha256": "5" * 64, "version": "cargo 1.93.1"},
            "rustc": {"sha256": "6" * 64, "version": "rustc 1.93.1"},
        },
    }


def _baseline(path: Path, *, compile_units: int = 2, pending: bool = False) -> Path:
    if pending:
        identity: dict[str, object] = {
            "status": "pending",
            "reason": "awaiting reviewed evidence",
            "git_revision": None,
            "source_sha256": None,
            "manifest_tree_sha256": None,
            "cargo_lock_sha256": None,
            "cargo_lock_bytes": None,
            "qualification_sha256": None,
            "qualification_bytes": None,
            "qualification_artifact_id": None,
            "qualification_reviewed_by": None,
            "cargo_cache_bundle_sha256": None,
            "cargo_cache_bundle_bytes": None,
            "cargo_cache_tree_sha256": None,
            "cargo_cache_tree_bytes": None,
            "cargo_cache_tree_files": None,
            "cargo_cache_tree_records": None,
            "comparison_identity": None,
        }
    else:
        identity = {
            "status": "qualified",
            "reason": None,
            "git_revision": "1" * 40,
            "source_sha256": "4" * 64,
            "manifest_tree_sha256": "3" * 64,
            "cargo_lock_sha256": "2" * 64,
            "cargo_lock_bytes": 123,
            "qualification_sha256": "7" * 64,
            "qualification_bytes": 456,
            "qualification_artifact_id": "123",
            "qualification_reviewed_by": "independent-reviewer",
            "cargo_cache_bundle_sha256": "8" * 64,
            "cargo_cache_bundle_bytes": 789,
            "cargo_cache_tree_sha256": "9" * 64,
            "cargo_cache_tree_bytes": 11,
            "cargo_cache_tree_files": 2,
            "cargo_cache_tree_records": 4,
            "comparison_identity": _comparison_identity(),
        }
    lanes: dict[str, object] = {}
    for lane in MODULE.REQUIRED_LANES:
        if pending:
            lanes[lane] = {
                "status": "pending",
                "reason": f"awaiting {lane}",
                "compile_units": None,
                "unit_inventory_sha256": None,
                "profile_report_sha256": None,
                "cargo_message_log_sha256": None,
                "cargo_message_log_bytes": None,
            }
        else:
            lanes[lane] = {
                "status": "qualified",
                "reason": None,
                "compile_units": compile_units,
                "unit_inventory_sha256": "e" * 64,
                "profile_report_sha256": "f" * 64,
                "cargo_message_log_sha256": "0" * 64,
                "cargo_message_log_bytes": 100,
            }
    document = {
        "schema_version": 3,
        "artifact_identity": MODULE.ARTIFACT_IDENTITY,
        "required_rust_release": MODULE.REQUIRED_RUST_RELEASE,
        "policy": {
            "max_compile_unit_growth": 0,
            "required_profile_mode": "cold",
        },
        "baseline_identity": identity,
        "lanes": lanes,
        "review": (
            {
                "artifact_id": None,
                "lane_records_sha256": None,
                "profile_bundle_bytes": None,
                "profile_bundle_sha256": None,
                "reviewed_by": None,
            }
            if pending
            else {
                "artifact_id": "123",
                "lane_records_sha256": MODULE.sha256_bytes(
                    MODULE.canonical_json_bytes(
                        [{"lane": lane, **lanes[lane]} for lane in MODULE.REQUIRED_LANES]
                    )
                ),
                "profile_bundle_bytes": 456,
                "profile_bundle_sha256": "a" * 64,
                "reviewed_by": "release-reviewer",
            }
        ),
    }
    path.write_text(json.dumps(document), encoding="utf-8")
    return path


def _profiles(tmp_path: Path, *, units: int = 2) -> list[Path]:
    return [_profile(tmp_path, lane=lane, units=units) for lane in MODULE.REQUIRED_LANES]


def test_guard_has_no_process_or_cargo_execution_path() -> None:
    source = MODULE_PATH.read_text(encoding="utf-8")
    tree = ast.parse(source)
    imported = {
        alias.name
        for node in ast.walk(tree)
        if isinstance(node, (ast.Import, ast.ImportFrom))
        for alias in node.names
    }
    assert "subprocess" not in imported
    assert "cargo metadata" not in source
    assert "cargo test" not in source
    assert "rustc --version" not in source


def test_checked_in_pending_baseline_fails_closed() -> None:
    report = MODULE.evaluate(CHECKED_BASELINE, [])
    codes = {finding["code"] for finding in report["findings"]}
    assert report["valid"] is False
    assert "baseline.unqualified" in codes
    assert "baseline.lane_unqualified" in codes
    assert "profile.missing" in codes


@pytest.mark.parametrize(
    ("section", "field"),
    (
        ("baseline_identity", "qualification_sha256"),
        ("review", "profile_bundle_sha256"),
    ),
)
def test_pending_baseline_requires_explicit_null_schema_fields(
    tmp_path: Path, section: str, field: str
) -> None:
    path = _baseline(tmp_path / "baseline.json", pending=True)
    document = json.loads(path.read_text(encoding="utf-8"))
    del document[section][field]
    path.write_text(json.dumps(document), encoding="utf-8")
    with pytest.raises(MODULE.CompileUnitContractError, match="ambiguous fields"):
        MODULE.load_baseline(path)


def test_qualified_baseline_rejects_extra_identity_provenance(
    tmp_path: Path,
) -> None:
    path = _baseline(tmp_path / "baseline.json")
    document = json.loads(path.read_text(encoding="utf-8"))
    document["baseline_identity"]["unbound_coordinate"] = "ambiguous"
    path.write_text(json.dumps(document), encoding="utf-8")
    with pytest.raises(MODULE.CompileUnitContractError, match="ambiguous fields"):
        MODULE.load_baseline(path)


def test_four_actual_lane_reports_pass_exact_no_growth(tmp_path: Path) -> None:
    baseline = _baseline(tmp_path / "baseline.json")
    report = MODULE.evaluate(baseline, _profiles(tmp_path))
    assert report["valid"] is True
    assert report["findings"] == []
    assert {lane["lane"] for lane in report["lanes"]} == set(MODULE.REQUIRED_LANES)
    assert all(lane["candidate_compile_units"] == 2 for lane in report["lanes"])


def test_any_compile_unit_growth_fails(tmp_path: Path) -> None:
    baseline = _baseline(tmp_path / "baseline.json", compile_units=1)
    report = MODULE.evaluate(baseline, _profiles(tmp_path, units=2))
    growth = [
        finding for finding in report["findings"] if finding["code"] == "compile_units.growth"
    ]
    assert report["valid"] is False
    assert len(growth) == len(MODULE.REQUIRED_LANES)
    assert all(finding["allowed_growth"] == 0 for finding in growth)


def test_message_log_is_authenticated_and_recomputed(tmp_path: Path) -> None:
    baseline = _baseline(tmp_path / "baseline.json")
    profiles = _profiles(tmp_path)
    report_path = profiles[0]
    document = json.loads(report_path.read_text(encoding="utf-8"))
    message_path = report_path.parent / document["result"]["message_log"]
    message_path.write_bytes(message_path.read_bytes() + b"tampered\n")
    with pytest.raises(MODULE.CompileUnitContractError, match="authentication failed"):
        MODULE.evaluate(baseline, profiles)


def test_wrong_lane_command_is_rejected(tmp_path: Path) -> None:
    baseline = _baseline(tmp_path / "baseline.json")
    profiles = _profiles(tmp_path)
    target = profiles[0]
    document = json.loads(target.read_text(encoding="utf-8"))
    document["input"]["cargo_args"] = ["build", "--workspace"]
    document["input_sha256"] = MODULE.sha256_bytes(
        MODULE.canonical_json_bytes(document["input"])
    )
    document["input_validation"]["post_input"] = copy.deepcopy(document["input"])
    document["input_validation"]["post_input_sha256"] = document["input_sha256"]
    target.write_text(json.dumps(document), encoding="utf-8")
    with pytest.raises(MODULE.CompileUnitContractError, match="does not match lane"):
        MODULE.evaluate(baseline, profiles)


def test_candidate_lanes_must_share_revision_and_lock(tmp_path: Path) -> None:
    baseline = _baseline(tmp_path / "baseline.json")
    profiles = _profiles(tmp_path)
    replacement = _profile(
        tmp_path,
        lane="workspace_release",
        revision="9" * 40,
        lock_sha256="8" * 64,
    )
    profiles[-1] = replacement
    with pytest.raises(MODULE.CompileUnitContractError, match="one source revision"):
        MODULE.evaluate(baseline, profiles)


def test_candidate_lanes_must_share_qualification_identity(tmp_path: Path) -> None:
    baseline = _baseline(tmp_path / "baseline.json")
    profiles = _profiles(tmp_path)
    target = profiles[-1]
    document = json.loads(target.read_text(encoding="utf-8"))
    document["input"]["qualification"]["sha256"] = "9" * 64
    document["input_sha256"] = MODULE.sha256_bytes(
        MODULE.canonical_json_bytes(document["input"])
    )
    document["input_validation"]["post_input"] = copy.deepcopy(document["input"])
    document["input_validation"]["post_input_sha256"] = document["input_sha256"]
    target.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.CompileUnitContractError, match="one source revision"):
        MODULE.evaluate(baseline, profiles)


def test_candidate_lanes_must_share_complete_rustup_tree(tmp_path: Path) -> None:
    baseline = _baseline(tmp_path / "baseline.json")
    profiles = _profiles(tmp_path)
    target = profiles[-1]
    document = json.loads(target.read_text(encoding="utf-8"))
    changed = copy.deepcopy(document["input"]["rustup_tree"])
    changed["sha256"] = "b" * 64
    document["input"]["rustup_tree"] = changed
    document["input"]["private_rustup_input"] = copy.deepcopy(changed)
    document["input_sha256"] = MODULE.sha256_bytes(
        MODULE.canonical_json_bytes(document["input"])
    )
    document["input_validation"]["post_input"] = copy.deepcopy(document["input"])
    document["input_validation"]["post_input_sha256"] = document["input_sha256"]
    target.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.CompileUnitContractError, match="one host/toolchain"):
        MODULE.evaluate(baseline, profiles)


def test_later_authenticated_revision_can_compare_to_historical_baseline(
    tmp_path: Path,
) -> None:
    baseline = _baseline(tmp_path / "baseline.json")
    profiles = _profiles(tmp_path)
    for path in profiles:
        document = json.loads(path.read_text(encoding="utf-8"))
        inputs = document["input"]
        inputs["git_revision"] = "9" * 40
        inputs["source"]["sha256"] = "a" * 64
        inputs["manifest_tree"]["sha256"] = "b" * 64
        inputs["cargo_lock_sha256"] = "c" * 64
        inputs["cargo_lock_bytes"] = 321
        qualification = inputs["qualification"]
        qualification.update(
            {
                "artifact_id": "456",
                "bytes": 654,
                "cargo_cache_bundle_bytes": 987,
                "cargo_cache_bundle_sha256": "d" * 64,
                "reviewed_by": "candidate-reviewer",
                "sha256": "e" * 64,
            }
        )
        qualification["cargo_cache_tree"] = {
            "bytes": 22,
            "files": 3,
            "records": 5,
            "sha256": "f" * 64,
        }
        document["input_sha256"] = MODULE.sha256_bytes(
            MODULE.canonical_json_bytes(inputs)
        )
        document["input_validation"]["post_input"] = copy.deepcopy(inputs)
        document["input_validation"]["post_input_sha256"] = document["input_sha256"]
        path.write_text(json.dumps(document), encoding="utf-8")

    report = MODULE.evaluate(baseline, profiles)
    assert report["valid"] is True
    assert report["findings"] == []
    baseline_revision = MODULE.load_baseline(baseline)["baseline_identity"]
    assert baseline_revision["git_revision"] == "1" * 40
    assert report["candidate_revision_identity"]["git_revision"] == "9" * 40
    assert report["candidate_revision_identity"]["cargo_lock_sha256"] == "c" * 64
    assert report["candidate_revision_identity"]["qualification_sha256"] == "e" * 64


def test_duplicate_artifact_messages_count_once_and_compiled_wins() -> None:
    fresh = _cargo_message(0, fresh=True)
    compiled = _cargo_message(0, fresh=False)
    payload = b"\n".join(
        (MODULE.canonical_json_bytes(fresh), MODULE.canonical_json_bytes(compiled))
    )
    inventory, fresh_units, compiled_units = MODULE.parse_cargo_messages(
        payload, "fixture.jsonl"
    )
    assert len(inventory) == 1
    assert fresh_units == 0
    assert compiled_units == 1


def test_missing_lane_fails_closed(tmp_path: Path) -> None:
    baseline = _baseline(tmp_path / "baseline.json")
    profiles = _profiles(tmp_path)[:-1]
    report = MODULE.evaluate(baseline, profiles)
    assert report["valid"] is False
    assert any(finding["code"] == "profile.missing" for finding in report["findings"])
