"""Tests for diagnostic schema-v3 and qualifying schema-v4 Cargo profiles."""

from __future__ import annotations

import copy
import hashlib
import importlib.util
import json
import os
import sys
from pathlib import Path

import pytest


SCRIPT = Path(__file__).resolve().parents[1] / "compare_cargo_profiles.py"
SPEC = importlib.util.spec_from_file_location("compare_cargo_profiles", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def _artifact(index: int, *, fresh: bool) -> dict[str, object]:
    return {
        "reason": "compiler-artifact",
        "package_id": (
            f"registry+https://example.invalid/index#unit-{index}@1.0.0"
        ),
        "target": {
            "name": f"unit_{index}",
            "kind": ["lib"],
            "crate_types": ["lib"],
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


def _message_payload(units: int, *, fresh: bool) -> bytes:
    return b"".join(
        json.dumps(
            _artifact(index, fresh=fresh), sort_keys=True, separators=(",", ":")
        ).encode()
        + b"\n"
        for index in range(units)
    )


def _sha256(label: str) -> str:
    return hashlib.sha256(label.encode()).hexdigest()


def _source_fingerprint(label: str) -> dict[str, object]:
    return {
        "bytes": 100,
        "deleted": 0,
        "files": 2,
        "sha256": _sha256(label),
    }


def _tree_fingerprint(label: str, *, size: int = 100) -> dict[str, object]:
    return {
        "bytes": size,
        "files": 2,
        "records": 3,
        "sha256": _sha256(label),
    }


def _tool_identity(name: str, *, versioned: bool) -> dict[str, object]:
    identity = {
        "discovered_path": f"/sealed/bin/{name}",
        "launcher_path": f"/sealed/bin/{name}",
        "launcher_sha256": _sha256(f"launcher:{name}"),
        "resolved_path": f"/sealed/toolchain/bin/{name}",
        "sha256": _sha256(f"tool:{name}"),
    }
    if versioned:
        identity["version"] = f"{name} 1.93.1 fixture"
    return identity


EMPTY_TREE = {
    "bytes": 0,
    "files": 0,
    "records": 0,
    "sha256": MODULE.EMPTY_TREE_SHA256,
}


def test_distinct_same_version_path_packages_remain_two_compile_units() -> None:
    first = _artifact(0, fresh=False)
    first["package_id"] = "path+file:///sealed/source/crates/first#same@1.0.0"
    second = copy.deepcopy(first)
    second["package_id"] = "path+file:///sealed/source/crates/second#same@1.0.0"
    payload = b"".join(
        json.dumps(message, sort_keys=True, separators=(",", ":")).encode() + b"\n"
        for message in (first, second)
    )

    inventory, fresh, compiled = MODULE._cargo_inventory(payload, "fixture")

    assert len(inventory) == 2
    assert {unit["package_id"] for unit in inventory} == {
        "path+file:///sealed/source/crates/first#same@1.0.0",
        "path+file:///sealed/source/crates/second#same@1.0.0",
    }
    assert fresh == 0
    assert compiled == 2


def test_schema_v4_normalizes_private_root_without_merging_path_packages() -> None:
    first = _artifact(0, fresh=False)
    first["package_id"] = (
        "path+file:///private/session-a/source/crates/first#same@1.0.0"
    )
    second = copy.deepcopy(first)
    second["package_id"] = (
        "path+file:///private/session-a/source/crates/second#same@1.0.0"
    )
    payload = b"".join(_canonical_bytes(message) + b"\n" for message in (first, second))

    inventory, fresh, compiled = MODULE._cargo_inventory(
        payload,
        "fixture",
        schema_version=MODULE.PAIRED_SCHEMA_VERSION,
        source_root="/private/session-a/source",
    )

    assert {unit["package_id"] for unit in inventory} == {
        "path+file:///workspace/crates/first#same@1.0.0",
        "path+file:///workspace/crates/second#same@1.0.0",
    }
    assert fresh == 0
    assert compiled == 2


def test_schema_v4_package_normalization_preserves_encoded_path_semantics() -> None:
    package_id = "path+file:///private/state/source/crates/caf%C3%A9#cafe@1.0.0"

    normalized = MODULE._normalized_package_id(
        package_id,
        schema_version=MODULE.PAIRED_SCHEMA_VERSION,
        source_root="/private/state/source",
    )

    assert normalized == "path+file:///workspace/crates/caf%C3%A9#cafe@1.0.0"
    registry = "registry+https://github.com/rust-lang/crates.io-index#unit@1.0.0"
    assert (
        MODULE._normalized_package_id(
            registry,
            schema_version=MODULE.PAIRED_SCHEMA_VERSION,
            source_root="/private/state/source",
        )
        == registry
    )


@pytest.mark.parametrize(
    "package_id,match",
    (
        (
            "path+file:///private/state/other#unit@1.0.0",
            "escapes package_id_source_root",
        ),
        (
            "path+file:///private/state/source/%2e%2e/other#unit@1.0.0",
            "not canonically escaped",
        ),
        (
            "path+file:///private/state/source/bad%ZZ#unit@1.0.0",
            "not canonically escaped",
        ),
        (
            "path+file:///private/state/source/./unit#unit@1.0.0",
            "not a normalized absolute path",
        ),
        (
            "path+file:///private/state/source//unit#unit@1.0.0",
            "not a normalized absolute path",
        ),
        (
            "path+file:///private/state/source/unit/#unit@1.0.0",
            "not a normalized absolute path",
        ),
    ),
)
def test_schema_v4_rejects_escaping_or_malformed_path_package_ids(
    package_id: str, match: str
) -> None:
    with pytest.raises(MODULE.ProfileContractError, match=match):
        MODULE._normalized_package_id(
            package_id,
            schema_version=MODULE.PAIRED_SCHEMA_VERSION,
            source_root="/private/state/source",
        )


def _profile(
    path: Path,
    *,
    lane: str,
    mode: str,
    started: int,
    units: int,
    elapsed: int,
    cpu: float,
    rss: int,
    target: int,
    revision: str,
    repetition: int,
) -> None:
    message_path = path.with_suffix(".jsonl")
    stderr_path = path.with_suffix(path.suffix + ".stderr.log")
    message_payload = _message_payload(units, fresh=mode == "warm")
    message_path.write_bytes(message_payload)
    stderr_path.write_bytes(b"")
    inventory, fresh_units, compiled_units = MODULE._cargo_inventory(
        message_payload, str(message_path)
    )
    inventory_digest = hashlib.sha256(
        json.dumps(
            inventory, ensure_ascii=False, sort_keys=True, separators=(",", ":")
        ).encode()
    ).hexdigest()
    source_digit = "a" if revision.startswith("a") else "b"
    cargo_cache = _tree_fingerprint(f"cargo-cache:{revision}")
    rustup_tree = _tree_fingerprint("rustup-tree", size=1_000)
    target_state = _tree_fingerprint(
        f"target:{revision}:{lane}:{repetition}", size=target
    )
    inputs = {
        "cargo_args": [
            MODULE.REQUIRED_LANES[lane][0],
            "--locked",
            "--offline",
            *MODULE.REQUIRED_LANES[lane][1:],
            "--message-format",
            "json-render-diagnostics",
            "--timings",
            "--jobs",
            "1",
        ],
        "cargo_cache": cargo_cache,
        "cargo_lock_bytes": 123,
        "cargo_lock_sha256": source_digit * 64,
        "control": {
            "git_revision": "c" * 40,
            "qualification_path": (
                f"ci/authenticated_cargo_lock.{source_digit}.json"
            ),
            "source": _source_fingerprint("audited-control"),
        },
        "execution_source": _tree_fingerprint(f"execution-source:{revision}"),
        "git_revision": revision,
        "host": {
            "logical_cpus": 8,
            "machine": "fixture",
            "platform": "fixture-platform",
            "processor": "fixture-processor",
            "python_implementation": "CPython",
            "python_version": "3.11.0",
            "system": "Linux",
        },
        "jobs": 1,
        "label": lane,
        "manifest_tree": _source_fingerprint(f"manifest-tree:{revision}"),
        "path": "/sealed/tools",
        "private_cargo_input": copy.deepcopy(cargo_cache),
        "private_rustup_input": copy.deepcopy(rustup_tree),
        "profile_mode": mode,
        "qualification": {
            "artifact_id": "101" if revision.startswith("a") else "202",
            "bytes": 200,
            "cargo_cache_bundle_bytes": 300,
            "cargo_cache_bundle_sha256": _sha256(
                f"cargo-cache-bundle:{revision}"
            ),
            "cargo_cache_tree": copy.deepcopy(cargo_cache),
            "reviewed_by": "fixture-reviewer",
            "sha256": _sha256(f"qualification:{revision}"),
        },
        "required_rust_release": "1.93.1",
        "rustup_tree": rustup_tree,
        "selected_env": {"SOURCE_DATE_EPOCH": "1"},
        "source": _source_fingerprint(f"source:{revision}"),
        "target_initial": (
            copy.deepcopy(EMPTY_TREE)
            if mode == "cold"
            else copy.deepcopy(target_state)
        ),
        "toolchain": {
            "cargo": _tool_identity("cargo", versioned=True),
            "git": _tool_identity("git", versioned=False),
            "rustc": _tool_identity("rustc", versioned=True),
        },
    }
    input_sha256 = hashlib.sha256(
        json.dumps(
            inputs, ensure_ascii=False, sort_keys=True, separators=(",", ":")
        ).encode()
    ).hexdigest()
    report = {
        "schema_version": 3,
        "valid": True,
        "input": inputs,
        "input_sha256": input_sha256,
        "input_validation": {
            "stable": True,
            "changed_fields": [],
            "error": None,
            "post_input": copy.deepcopy(inputs),
            "post_input_sha256": input_sha256,
            "private_state_cleanup_error": None,
        },
        "result": {
            "returncode": 0,
            "compiled_units": compiled_units,
            "fresh_units": fresh_units,
            "elapsed_ns": elapsed,
            "started_at_unix_ns": started,
            "ended_at_unix_ns": started + elapsed,
            "max_rss_raw_before": 0,
            "max_rss_raw": rss,
            "max_rss_unit": "KiB",
            "message_log": message_path.name,
            "message_log_bytes": len(message_payload),
            "message_log_sha256": hashlib.sha256(message_payload).hexdigest(),
            "platform": "fixture-platform",
            "user_cpu_seconds": cpu * 0.75,
            "system_cpu_seconds": cpu * 0.25,
            "stderr_log": path.with_suffix(path.suffix + ".stderr.log").name,
            "target_final": target_state,
            "timings_html": None,
            "unit_identity": MODULE.COMPILE_UNIT_IDENTITY,
            "unit_inventory": inventory,
            "unit_inventory_sha256": inventory_digest,
        },
    }
    path.write_text(json.dumps(report), encoding="utf-8")


def _qualification_set(tmp_path: Path) -> tuple[list[Path], list[Path]]:
    baseline: list[Path] = []
    candidate: list[Path] = []
    started = 1_000_000_000
    for lane_index, lane in enumerate(MODULE.REQUIRED_LANES):
        for repetition in range(3):
            for mode in MODULE.REQUIRED_MODES:
                for revision_name, revision, collection, multiplier in (
                    ("baseline", "a" * 40, baseline, 1.0),
                    ("candidate", "b" * 40, candidate, 0.95),
                ):
                    path = tmp_path / f"{lane}-{mode}-{repetition}-{revision_name}.json"
                    _profile(
                        path,
                        lane=lane,
                        mode=mode,
                        started=started,
                        units=100 - lane_index - (1 if revision_name == "candidate" else 0),
                        elapsed=int(1_000_000 * multiplier),
                        cpu=2.0 * multiplier,
                        rss=int(100_000 * multiplier),
                        target=int(1_000_000 * multiplier),
                        revision=revision,
                        repetition=repetition,
                    )
                    collection.append(path)
                    started += 2_000_000
    return baseline, candidate


def _canonical_bytes(value: object) -> bytes:
    return json.dumps(
        value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode("utf-8")


def _upgrade_to_schema_v4(
    baseline: list[Path], candidate: list[Path], session_root: Path
) -> str:
    session_id = _sha256("paired-session")
    baseline_set = set(baseline)
    documents = {
        path: json.loads(path.read_text(encoding="utf-8"))
        for path in baseline + candidate
    }
    baseline_input = documents[baseline[0]]["input"]
    for path, document in documents.items():
        document["input"]["package_id_source_root"] = "/sealed/source"
        result = document["result"]
        message_path = path.parent / result["message_log"]
        inventory, fresh_units, compiled_units = MODULE._cargo_inventory(
            message_path.read_bytes(),
            str(message_path),
            schema_version=MODULE.PAIRED_SCHEMA_VERSION,
            source_root="/sealed/source",
        )
        result["unit_inventory"] = inventory
        result["unit_identity"] = MODULE.PAIRED_COMPILE_UNIT_IDENTITY
        result["unit_inventory_sha256"] = hashlib.sha256(
            _canonical_bytes(inventory)
        ).hexdigest()
        result["fresh_units"] = fresh_units
        result["compiled_units"] = compiled_units
    for path in candidate:
        document = documents[path]
        inputs = document["input"]
        inputs["cargo_cache"] = copy.deepcopy(baseline_input["cargo_cache"])
        inputs["private_cargo_input"] = copy.deepcopy(
            baseline_input["private_cargo_input"]
        )
        for field in (
            "cargo_cache_bundle_bytes",
            "cargo_cache_bundle_sha256",
            "cargo_cache_tree",
        ):
            inputs["qualification"][field] = copy.deepcopy(
                baseline_input["qualification"][field]
            )
        digest = hashlib.sha256(_canonical_bytes(inputs)).hexdigest()
        document["input_sha256"] = digest
        document["input_validation"]["post_input"] = copy.deepcopy(inputs)
        document["input_validation"]["post_input_sha256"] = digest
    for document in documents.values():
        digest = hashlib.sha256(_canonical_bytes(document["input"])).hexdigest()
        document["input_sha256"] = digest
        document["input_validation"]["post_input"] = copy.deepcopy(
            document["input"]
        )
        document["input_validation"]["post_input_sha256"] = digest
    ordered = sorted(
        documents,
        key=lambda path: documents[path]["result"]["started_at_unix_ns"],
    )
    schedule = MODULE._paired_schedule()
    slots: dict[tuple[str, str, int, str], tuple[Path, int]] = {}
    for ordinal, (path, (lane, repetition, mode, role)) in enumerate(
        zip(ordered, schedule), start=1
    ):
        assert ("baseline" if path in baseline_set else "candidate") == role
        document = documents[path]
        assert document["input"]["label"] == lane
        assert document["input"]["profile_mode"] == mode
        slots[(role, lane, repetition, mode)] = (path, ordinal)

    pair_index = 0
    for lane in MODULE.REQUIRED_LANES:
        for repetition in range(1, MODULE.REPETITIONS_PER_MODE + 1):
            for role in ("baseline", "candidate"):
                pair_index += 1
                cold_path, cold_ordinal = slots[(role, lane, repetition, "cold")]
                warm_path, warm_ordinal = slots[(role, lane, repetition, "warm")]
                cold = documents[cold_path]
                warm = documents[warm_path]
                pair_id = MODULE._derived_pair_id(
                    session_id, role, lane, repetition
                )
                source_root = (
                    session_root / "continuations" / pair_id / "state" / "source"
                ).as_posix()
                for mate in (cold, warm):
                    mate["input"]["package_id_source_root"] = source_root
                    mate_input_sha256 = hashlib.sha256(
                        _canonical_bytes(mate["input"])
                    ).hexdigest()
                    mate["input_sha256"] = mate_input_sha256
                    mate["input_validation"]["post_input"] = copy.deepcopy(
                        mate["input"]
                    )
                    mate["input_validation"]["post_input_sha256"] = (
                        mate_input_sha256
                    )
                cold_capture_id = MODULE._derived_capture_id(
                    session_id, pair_id, "cold", cold_ordinal
                )
                warm_capture_id = MODULE._derived_capture_id(
                    session_id, pair_id, "warm", warm_ordinal
                )
                state_identity = {"device": 7, "inode": pair_index * 2 + 1}
                target_identity = {"device": 7, "inode": pair_index * 2 + 2}
                continuation = {
                    "execution_source": copy.deepcopy(
                        cold["input"]["execution_source"]
                    ),
                    "cargo_cache": _tree_fingerprint(f"cold-cache:{pair_id}"),
                    "rustup": _tree_fingerprint(f"cold-rustup:{pair_id}"),
                    "tools": _tree_fingerprint(f"cold-tools:{pair_id}"),
                    "home": _tree_fingerprint(f"cold-home:{pair_id}"),
                    "tmp": _tree_fingerprint(f"cold-tmp:{pair_id}"),
                    "target": copy.deepcopy(cold["result"]["target_final"]),
                }
                receipt = {
                    "schema": MODULE.COLD_RECEIPT_SCHEMA,
                    "session_id": session_id,
                    "pair_id": pair_id,
                    "revision_role": role,
                    "lane": lane,
                    "repetition": repetition,
                    "cold_capture_id": cold_capture_id,
                    "warm_capture_id": warm_capture_id,
                    "cold_ordinal": cold_ordinal,
                    "warm_ordinal": warm_ordinal,
                    "state_root_identity": state_identity,
                    "target_root_identity": target_identity,
                    "cold_input_sha256": cold["input_sha256"],
                    "cold_final": continuation,
                }
                receipt_payload = _canonical_bytes(receipt)
                receipt_name = f"{pair_id}.cold-final-receipt.json"
                (cold_path.parent / receipt_name).write_bytes(receipt_payload)
                receipt_reference = {
                    "file": receipt_name,
                    "bytes": len(receipt_payload),
                    "sha256": hashlib.sha256(receipt_payload).hexdigest(),
                }
                common = {
                    "schema": MODULE.PAIR_SCHEMA,
                    "session_id": session_id,
                    "revision_role": role,
                    "lane": lane,
                    "repetition": repetition,
                    "pair_id": pair_id,
                    "state_root_identity": state_identity,
                    "target_root_identity": target_identity,
                    "cold_final_receipt": receipt_reference,
                }
                cold["schema_version"] = MODULE.PAIRED_SCHEMA_VERSION
                cold["pair"] = {
                    **common,
                    "session_ordinal": cold_ordinal,
                    "mode": "cold",
                    "capture_id": cold_capture_id,
                    "mate_capture_id": warm_capture_id,
                    "mate_ordinal": warm_ordinal,
                }
                warm["schema_version"] = MODULE.PAIRED_SCHEMA_VERSION
                warm["input"]["private_cargo_input"] = copy.deepcopy(
                    continuation["cargo_cache"]
                )
                warm["input"]["private_rustup_input"] = copy.deepcopy(
                    continuation["rustup"]
                )
                warm_input_sha256 = hashlib.sha256(
                    _canonical_bytes(warm["input"])
                ).hexdigest()
                warm["input_sha256"] = warm_input_sha256
                warm["input_validation"]["post_input"] = copy.deepcopy(warm["input"])
                warm["input_validation"]["post_input_sha256"] = warm_input_sha256
                warm["pair"] = {
                    **common,
                    "session_ordinal": warm_ordinal,
                    "mode": "warm",
                    "capture_id": warm_capture_id,
                    "mate_capture_id": cold_capture_id,
                    "mate_ordinal": cold_ordinal,
                    "warm_initial": copy.deepcopy(continuation),
                }
    for path, document in documents.items():
        path.write_text(json.dumps(document), encoding="utf-8")
    return session_id


def _paired_set(tmp_path: Path) -> tuple[list[Path], list[Path], str]:
    session_id = _sha256("paired-session")
    session_root = tmp_path / f"paired-{session_id}"
    reports_root = session_root / "reports"
    reports_root.mkdir(parents=True)
    (session_root / "continuations").mkdir()
    (session_root / "pairs").mkdir()
    (session_root / "session.lock").write_bytes(b"iroha-paired-profile-lease-v1\n")
    baseline, candidate = _qualification_set(tmp_path)
    session_id = _upgrade_to_schema_v4(baseline, candidate, session_root)
    relocated: dict[Path, Path] = {}
    for path in baseline + candidate:
        document = json.loads(path.read_text(encoding="utf-8"))
        pair_id = document["pair"]["pair_id"]
        destination_root = reports_root / pair_id
        destination_root.mkdir(exist_ok=True)
        destination = destination_root / path.name
        for evidence in (
            path,
            path.parent / document["result"]["message_log"],
            path.parent / document["result"]["stderr_log"],
        ):
            if evidence.exists():
                evidence.rename(destination_root / evidence.name)
        receipt_name = document["pair"]["cold_final_receipt"]["file"]
        receipt = path.parent / receipt_name
        receipt_destination = destination_root / receipt_name
        if receipt.exists() and not receipt_destination.exists():
            receipt.rename(receipt_destination)
        relocated[path] = destination
    baseline = [relocated[path] for path in baseline]
    candidate = [relocated[path] for path in candidate]
    ordered = sorted(
        baseline + candidate,
        key=lambda path: json.loads(path.read_text(encoding="utf-8"))["pair"][
            "session_ordinal"
        ],
    )
    session_schedule = []
    pair_documents: dict[str, list[dict[str, object]]] = {}
    for path in ordered:
        document = json.loads(path.read_text(encoding="utf-8"))
        pair = document["pair"]
        session_schedule.append(
            {
                "capture_id": pair["capture_id"],
                "lane": pair["lane"],
                "mate_capture_id": pair["mate_capture_id"],
                "mate_ordinal": pair["mate_ordinal"],
                "mode": pair["mode"],
                "ordinal": pair["session_ordinal"],
                "pair_id": pair["pair_id"],
                "repetition": pair["repetition"],
                "revision_role": pair["revision_role"],
            }
        )
        pair_documents.setdefault(pair["pair_id"], []).append(document)
    (session_root / "session.marker.json").write_bytes(
        _canonical_bytes(
            {
                "schema": "iroha-cargo-paired-profile-session-v1",
                "session_id": session_id,
                "schedule": session_schedule,
            }
        )
    )
    for pair_id, documents in pair_documents.items():
        cold = next(document for document in documents if document["pair"]["mode"] == "cold")
        warm = next(document for document in documents if document["pair"]["mode"] == "warm")
        pair = cold["pair"]
        (session_root / "continuations" / pair_id).mkdir()
        (session_root / "pairs" / f"{pair_id}.lock").write_bytes(
            b"iroha-paired-profile-pair-lease-v1\n"
        )
        (reports_root / pair_id / "pair.marker.json").write_bytes(
            _canonical_bytes(
                {
                    "schema": MODULE.PAIR_SCHEMA,
                    "session_id": session_id,
                    "pair_id": pair_id,
                    "revision_role": pair["revision_role"],
                    "lane": pair["lane"],
                    "repetition": pair["repetition"],
                    "cold_capture_id": pair["capture_id"],
                    "warm_capture_id": warm["pair"]["capture_id"],
                    "cold_ordinal": pair["session_ordinal"],
                    "warm_ordinal": warm["pair"]["session_ordinal"],
                    "state_root_identity": pair["state_root_identity"],
                    "target_root_identity": pair["target_root_identity"],
                    "package_id_source_root": cold["input"]["package_id_source_root"],
                }
            )
        )
    _refresh_session_manifest(baseline, candidate)
    return baseline, candidate, session_id


def _refresh_session_manifest(baseline: list[Path], candidate: list[Path]) -> None:
    ordered = sorted(
        baseline + candidate,
        key=lambda path: json.loads(path.read_text(encoding="utf-8"))["pair"][
            "session_ordinal"
        ],
    )
    session_root = ordered[0].parents[2]
    typed_paths: dict[Path, str] = {
        session_root / "session.marker.json": "session_marker"
    }
    for path in ordered:
        document = json.loads(path.read_text(encoding="utf-8"))
        typed_paths[path] = "profile_report"
        typed_paths[path.parent / document["result"]["message_log"]] = "cargo_messages"
        typed_paths[path.parent / document["result"]["stderr_log"]] = "cargo_stderr"
        typed_paths[path.parent / "pair.marker.json"] = "pair_marker"
        typed_paths[
            path.parent / document["pair"]["cold_final_receipt"]["file"]
        ] = "cold_final_receipt"
    members = []
    for path, kind in typed_paths.items():
        payload = path.read_bytes()
        members.append(
            {
                "bytes": len(payload),
                "kind": kind,
                "path": path.relative_to(session_root).as_posix(),
                "sha256": hashlib.sha256(payload).hexdigest(),
            }
        )
    members.sort(key=lambda row: row["path"])
    assert len(members) == 193
    manifest_path = session_root / "reports.manifest.json"
    manifest_payload = _canonical_bytes(
        {
            "members": members,
            "schema": "iroha-cargo-paired-profile-report-set-v2",
            "session_id": ordered[0].parents[2].name.removeprefix("paired-"),
        }
    )
    manifest_path.write_bytes(manifest_payload)
    (session_root / "session.complete.json").write_bytes(
        _canonical_bytes(
            {
                "manifest_bytes": len(manifest_payload),
                "manifest_sha256": hashlib.sha256(manifest_payload).hexdigest(),
                "reports": 48,
                "schema": "iroha-cargo-paired-profile-complete-v1",
                "session_id": ordered[0].parents[2].name.removeprefix("paired-"),
            }
        )
    )


def _pair_members(paths: list[Path], pair_id: str) -> list[Path]:
    return [
        path
        for path in paths
        if json.loads(path.read_text(encoding="utf-8"))["pair"]["pair_id"]
        == pair_id
    ]


def _rewrite_pair_receipt(
    members: list[Path], mutate: object
) -> None:
    first = json.loads(members[0].read_text(encoding="utf-8"))
    reference = first["pair"]["cold_final_receipt"]
    receipt_path = members[0].parent / reference["file"]
    receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
    assert callable(mutate)
    mutate(receipt)
    payload = _canonical_bytes(receipt)
    receipt_path.write_bytes(payload)
    for member in members:
        document = json.loads(member.read_text(encoding="utf-8"))
        document["pair"]["cold_final_receipt"]["bytes"] = len(payload)
        document["pair"]["cold_final_receipt"]["sha256"] = hashlib.sha256(
            payload
        ).hexdigest()
        member.write_text(json.dumps(document), encoding="utf-8")


def _rewrite_units(path: Path, units: int) -> None:
    document = json.loads(path.read_text(encoding="utf-8"))
    fresh = document["input"]["profile_mode"] == "warm"
    payload = _message_payload(units, fresh=fresh)
    message_path = path.parent / document["result"]["message_log"]
    message_path.write_bytes(payload)
    inventory, fresh_units, compiled_units = MODULE._cargo_inventory(payload, str(message_path))
    result = document["result"]
    result["message_log_bytes"] = len(payload)
    result["message_log_sha256"] = hashlib.sha256(payload).hexdigest()
    result["unit_inventory"] = inventory
    result["unit_inventory_sha256"] = hashlib.sha256(
        json.dumps(inventory, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()
    result["fresh_units"] = fresh_units
    result["compiled_units"] = compiled_units
    path.write_text(json.dumps(document), encoding="utf-8")


def _refresh_input_identity(path: Path, document: dict[str, object]) -> None:
    digest = hashlib.sha256(
        json.dumps(
            document["input"], ensure_ascii=False, sort_keys=True, separators=(",", ":")
        ).encode()
    ).hexdigest()
    document["input_sha256"] = digest
    document["input_validation"]["post_input"] = copy.deepcopy(document["input"])
    document["input_validation"]["post_input_sha256"] = digest
    path.write_text(json.dumps(document), encoding="utf-8")


def test_complete_schema_v3_profiles_remain_fail_closed_without_pair_receipt(
    tmp_path: Path,
) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    report = MODULE.compare(baseline, candidate)
    assert report["valid"] is False
    assert [finding["code"] for finding in report["findings"]] == [
        MODULE.UNQUALIFIED_PAIR_RECEIPT_CODE
    ]
    assert {lane["lane"] for lane in report["lanes"]} == set(MODULE.REQUIRED_LANES)
    assert report["baseline_revision_identity"]["git_revision"] == "a" * 40
    assert report["candidate_revision_identity"]["git_revision"] == "b" * 40


def test_complete_schema_v4_paired_profiles_fail_closed_without_kernel_isolation(
    tmp_path: Path,
) -> None:
    baseline, candidate, session_id = _paired_set(tmp_path)

    report = MODULE.compare(baseline, candidate)

    assert report["valid"] is False
    assert [finding["code"] for finding in report["findings"]] == [
        MODULE.UNQUALIFIED_KERNEL_ISOLATION_CODE
    ]
    assert report["profile_schema_version"] == MODULE.PAIRED_SCHEMA_VERSION
    assert report["paired_session_id"] == session_id
    assert {lane["lane"] for lane in report["lanes"]} == set(MODULE.REQUIRED_LANES)


def test_cli_requires_twenty_four_reports_per_revision(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    args = MODULE.parse_args(
        [
            "--baseline",
            *(str(path) for path in baseline),
            "--candidate",
            *(str(path) for path in candidate),
            "--json-out",
            str(tmp_path / "out.json"),
        ]
    )
    assert len(args.baseline) == MODULE.EXPECTED_REPORTS_PER_REVISION == 24
    assert len(args.candidate) == 24


def test_compare_requires_complete_bounded_path_sets(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)

    with pytest.raises(MODULE.ProfileContractError, match="baseline requires exactly 24"):
        MODULE.compare(baseline[:-1], candidate)
    with pytest.raises(MODULE.ProfileContractError, match="finite and non-negative"):
        MODULE.compare(baseline, candidate, max_regression_percent=float("nan"))


def test_cli_never_qualifies_current_schema_v3_reports(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    output = tmp_path / "comparison.json"

    status = MODULE.main(
        [
            "--baseline",
            *(str(path) for path in baseline),
            "--candidate",
            *(str(path) for path in candidate),
            "--json-out",
            str(output),
        ]
    )

    report = json.loads(output.read_text(encoding="utf-8"))
    assert status == 1
    assert report["valid"] is False
    assert any(
        finding["code"] == MODULE.UNQUALIFIED_PAIR_RECEIPT_CODE
        for finding in report["findings"]
    )


def test_cli_schema_v4_emits_strict_json_for_unbounded_regression(
    tmp_path: Path,
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    for path in baseline:
        document = json.loads(path.read_text(encoding="utf-8"))
        if (
            document["input"]["label"] == "workspace_release"
            and document["input"]["profile_mode"] == "cold"
        ):
            document["result"]["user_cpu_seconds"] = 0.0
            document["result"]["system_cpu_seconds"] = 0.0
            path.write_text(json.dumps(document), encoding="utf-8")
    _refresh_session_manifest(baseline, candidate)
    output = tmp_path / "comparison.json"

    status = MODULE.main(
        [
            "--baseline",
            *(str(path) for path in baseline),
            "--candidate",
            *(str(path) for path in candidate),
            "--json-out",
            str(output),
        ]
    )

    payload = output.read_text(encoding="utf-8")
    assert status == 1
    assert "Infinity" not in payload
    assert "NaN" not in payload
    report = json.loads(
        payload,
        parse_constant=lambda value: pytest.fail(f"non-finite JSON: {value}"),
    )
    finding = next(
        item
        for item in report["findings"]
        if item["code"] == "metric.regression"
        and item["lane"] == "workspace_release"
        and item["mode"] == "cold"
        and item["metric"] == "child_cpu_seconds"
    )
    assert finding["percent_change"] is None
    assert finding["unbounded_regression"] is True


def test_rejects_invalid_profile(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    document["valid"] = False
    baseline[0].write_text(json.dumps(document), encoding="utf-8")
    with pytest.raises(MODULE.ProfileContractError, match="valid schema-v3"):
        MODULE.compare(baseline, candidate)


@pytest.mark.parametrize(
    "field",
    (
        "control",
        "qualification",
        "cargo_cache",
        "rustup_tree",
        "execution_source",
        "private_cargo_input",
        "private_rustup_input",
    ),
)
def test_rejects_missing_audited_identity(tmp_path: Path, field: str) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    path = candidate[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    del document["input"][field]
    _refresh_input_identity(path, document)

    with pytest.raises(MODULE.ProfileContractError, match=rf"input\.{field}"):
        MODULE.compare(baseline, candidate)


@pytest.mark.parametrize(
    "identity",
    (
        "control",
        "qualification",
        "cargo_cache",
        "private_state",
        "execution_source",
    ),
)
def test_rejects_mixed_audited_identity(
    tmp_path: Path, identity: str
) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    path = candidate[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    if identity == "control":
        document["input"]["control"]["git_revision"] = "d" * 40
    elif identity == "qualification":
        document["input"]["qualification"]["artifact_id"] = "303"
    elif identity == "cargo_cache":
        replacement = _tree_fingerprint("different-private-cargo-cache")
        document["input"]["cargo_cache"] = replacement
        document["input"]["private_cargo_input"] = copy.deepcopy(replacement)
    elif identity == "private_state":
        replacement = _tree_fingerprint("different-private-rustup")
        document["input"]["rustup_tree"] = replacement
        document["input"]["private_rustup_input"] = copy.deepcopy(replacement)
    else:
        document["input"]["execution_source"] = _tree_fingerprint(
            "different-execution-source"
        )
    _refresh_input_identity(path, document)

    with pytest.raises(
        MODULE.ProfileContractError, match="complete audited input identity"
    ):
        MODULE.compare(baseline, candidate)


def test_rejects_private_cache_copy_mismatch(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    path = candidate[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    document["input"]["private_cargo_input"] = _tree_fingerprint(
        "unrelated-private-cache"
    )
    _refresh_input_identity(path, document)

    with pytest.raises(MODULE.ProfileContractError, match="audited cache copy"):
        MODULE.compare(baseline, candidate)


def test_rejects_ad_hoc_pair_receipt_on_schema_v3(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    path = baseline[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    document["input"]["cold_warm_pair_receipt"] = {"sha256": "0" * 64}
    _refresh_input_identity(path, document)

    with pytest.raises(MODULE.ProfileContractError, match="does not define"):
        MODULE.compare(baseline, candidate)


def test_rejects_candidate_first_capture_order(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    first = json.loads(baseline[0].read_text(encoding="utf-8"))
    first["result"]["started_at_unix_ns"] = 1_003_000_000
    first["result"]["ended_at_unix_ns"] = 1_003_500_000
    baseline[0].write_text(json.dumps(first), encoding="utf-8")
    with pytest.raises(MODULE.ProfileContractError, match="baseline-first"):
        MODULE.compare(baseline, candidate)


def test_rejects_wrong_global_pair_order_even_when_revisions_alternate(
    tmp_path: Path,
) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    first_path, second_path = candidate[:2]
    first = json.loads(first_path.read_text(encoding="utf-8"))
    second = json.loads(second_path.read_text(encoding="utf-8"))
    first_times = (
        first["result"]["started_at_unix_ns"],
        first["result"]["ended_at_unix_ns"],
    )
    second_times = (
        second["result"]["started_at_unix_ns"],
        second["result"]["ended_at_unix_ns"],
    )
    (
        first["result"]["started_at_unix_ns"],
        first["result"]["ended_at_unix_ns"],
    ) = second_times
    (
        second["result"]["started_at_unix_ns"],
        second["result"]["ended_at_unix_ns"],
    ) = first_times
    first_path.write_text(json.dumps(first), encoding="utf-8")
    second_path.write_text(json.dumps(second), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="global capture 2"):
        MODULE.compare(baseline, candidate)


def test_rejects_unlinked_warm_target(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    warm_path = next(path for path in candidate if "-warm-0-" in path.name)
    document = json.loads(warm_path.read_text(encoding="utf-8"))
    document["input"]["target_initial"] = _tree_fingerprint(
        "unrelated-warm-target"
    )
    _refresh_input_identity(warm_path, document)

    with pytest.raises(MODULE.ProfileContractError, match="warm target"):
        MODULE.compare(baseline, candidate)


def test_rejects_overlapping_capture(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    first = json.loads(baseline[0].read_text(encoding="utf-8"))
    first["result"]["ended_at_unix_ns"] = 1_003_000_001
    baseline[0].write_text(json.dumps(first), encoding="utf-8")
    with pytest.raises(MODULE.ProfileContractError, match="overlap"):
        MODULE.compare(baseline, candidate)


def test_reports_metric_and_compile_unit_regression(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    for path in candidate:
        if "workspace_release-cold" in path.name:
            _rewrite_units(path, 150)
    target_path = next(path for path in candidate if "workspace_release-cold-1" in path.name)
    document = json.loads(target_path.read_text(encoding="utf-8"))
    document["result"]["elapsed_ns"] = 2_000_000
    target_path.write_text(json.dumps(document), encoding="utf-8")
    second_path = next(path for path in candidate if "workspace_release-cold-2" in path.name)
    second = json.loads(second_path.read_text(encoding="utf-8"))
    second["result"]["elapsed_ns"] = 2_000_000
    second_path.write_text(json.dumps(second), encoding="utf-8")
    report = MODULE.compare(baseline, candidate)
    codes = {finding["code"] for finding in report["findings"]}
    assert report["valid"] is False
    assert "compile_units.growth" in codes
    assert "metric.regression" in codes


def test_requires_strict_improvement_for_shipping_lanes(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    for candidate_path in candidate:
        if "irohad_iroha3d" not in candidate_path.name:
            continue
        baseline_path = next(
            path
            for path in baseline
            if path.name.replace("-baseline", "-candidate") == candidate_path.name
        )
        baseline_document = json.loads(baseline_path.read_text(encoding="utf-8"))
        candidate_document = json.loads(candidate_path.read_text(encoding="utf-8"))
        baseline_log = baseline_path.parent / baseline_document["result"]["message_log"]
        candidate_log = candidate_path.parent / candidate_document["result"]["message_log"]
        candidate_log.write_bytes(baseline_log.read_bytes())
        for key in (
            "compiled_units",
            "fresh_units",
            "elapsed_ns",
            "max_rss_raw",
            "message_log_bytes",
            "message_log_sha256",
            "user_cpu_seconds",
            "system_cpu_seconds",
            "unit_inventory",
            "unit_inventory_sha256",
        ):
            candidate_document["result"][key] = copy.deepcopy(
                baseline_document["result"][key]
            )
        candidate_path.write_text(json.dumps(candidate_document), encoding="utf-8")
    report = MODULE.compare(baseline, candidate)
    assert any(
        finding["code"] == "compiler_work.no_strict_improvement"
        and finding["lane"] == "irohad_iroha3d"
        for finding in report["findings"]
    )


def test_rejects_host_or_environment_mismatch(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    for path in candidate:
        document = json.loads(path.read_text(encoding="utf-8"))
        document["input"]["host"]["machine"] = "different"
        _refresh_input_identity(path, document)
    with pytest.raises(MODULE.ProfileContractError, match="identity differs: host"):
        MODULE.compare(baseline, candidate)


def test_revision_requires_one_matching_lock(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    target = candidate[0]
    document = json.loads(target.read_text(encoding="utf-8"))
    document["input"]["cargo_lock_sha256"] = "9" * 64
    _refresh_input_identity(target, document)
    with pytest.raises(MODULE.ProfileContractError, match="revision-matched"):
        MODULE.compare(baseline, candidate)


def test_rejects_same_baseline_and_candidate_revision(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    for path in candidate:
        document = json.loads(path.read_text(encoding="utf-8"))
        document["input"]["git_revision"] = "a" * 40
        _refresh_input_identity(path, document)

    with pytest.raises(MODULE.ProfileContractError, match="distinct Git revisions"):
        MODULE.compare(baseline, candidate)


def test_tampered_message_log_is_rejected(tmp_path: Path) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    document = json.loads(candidate[0].read_text(encoding="utf-8"))
    message_path = candidate[0].parent / document["result"]["message_log"]
    message_path.write_bytes(message_path.read_bytes() + b"tampered\n")
    with pytest.raises(MODULE.ProfileContractError, match="authentication failed"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_mixed_report_schema(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(candidate[0].read_text(encoding="utf-8"))
    document["schema_version"] = MODULE.SCHEMA_VERSION
    del document["pair"]
    candidate[0].write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="cannot mix report schemas"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_tampered_receipt_bytes(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    receipt = baseline[0].parent / document["pair"]["cold_final_receipt"]["file"]
    receipt.write_bytes(receipt.read_bytes() + b" ")

    with pytest.raises(MODULE.ProfileContractError, match="authentication failed"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_noncanonical_receipt_bytes(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    pair_id = document["pair"]["pair_id"]
    members = _pair_members(baseline + candidate, pair_id)
    reference = document["pair"]["cold_final_receipt"]
    receipt_path = baseline[0].parent / reference["file"]
    payload = receipt_path.read_bytes() + b"\n"
    receipt_path.write_bytes(payload)
    for member in members:
        paired = json.loads(member.read_text(encoding="utf-8"))
        paired["pair"]["cold_final_receipt"]["bytes"] = len(payload)
        paired["pair"]["cold_final_receipt"]["sha256"] = hashlib.sha256(
            payload
        ).hexdigest()
        member.write_text(json.dumps(paired), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="not canonical JSON bytes"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_forged_receipt_binding(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    members = _pair_members(baseline + candidate, document["pair"]["pair_id"])
    _rewrite_pair_receipt(
        members,
        lambda receipt: receipt.__setitem__("cold_input_sha256", "f" * 64),
    )

    with pytest.raises(MODULE.ProfileContractError, match="receipt binding differs"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_receipt_mixed_from_another_pair(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    first = json.loads(baseline[0].read_text(encoding="utf-8"))
    second = json.loads(baseline[2].read_text(encoding="utf-8"))
    first_pair_members = _pair_members(
        baseline + candidate, first["pair"]["pair_id"]
    )
    first_reference = first["pair"]["cold_final_receipt"]
    second_receipt = baseline[2].parent / second["pair"]["cold_final_receipt"]["file"]
    replacement_payload = second_receipt.read_bytes()
    (baseline[0].parent / first_reference["file"]).write_bytes(replacement_payload)
    for member in first_pair_members:
        document = json.loads(member.read_text(encoding="utf-8"))
        document["pair"]["cold_final_receipt"]["bytes"] = len(replacement_payload)
        document["pair"]["cold_final_receipt"]["sha256"] = hashlib.sha256(
            replacement_payload
        ).hexdigest()
        member.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="receipt binding differs"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_missing_receipt_reference_field(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    del document["pair"]["cold_final_receipt"]["sha256"]
    baseline[0].write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="missing sha256"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_mixed_session(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(candidate[0].read_text(encoding="utf-8"))
    document["pair"]["session_id"] = _sha256("other-session")
    candidate[0].write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="multiple session IDs"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_wrong_global_ordinal(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    document["pair"]["session_ordinal"] = 2
    baseline[0].write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="exactly 1 through 48"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_wrong_mate_link(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    document["pair"]["mate_capture_id"] = _sha256("not-the-mate")
    baseline[0].write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="mate links"):
        MODULE.compare(baseline, candidate)


@pytest.mark.parametrize("identity", ("state_root_identity", "target_root_identity"))
def test_schema_v4_rejects_retained_inode_drift(
    tmp_path: Path, identity: str
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    warm_path = next(path for path in baseline if "-warm-0-" in path.name)
    document = json.loads(warm_path.read_text(encoding="utf-8"))
    document["pair"][identity]["inode"] += 1000
    warm_path.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="inode identity drifted"):
        MODULE.compare(baseline, candidate)


@pytest.mark.parametrize("state", MODULE.CONTINUATION_FIELDS)
def test_schema_v4_rejects_cold_warm_state_drift(
    tmp_path: Path, state: str
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    warm_path = next(path for path in candidate if "-warm-0-" in path.name)
    document = json.loads(warm_path.read_text(encoding="utf-8"))
    document["pair"]["warm_initial"][state] = _tree_fingerprint(
        f"drifted:{state}"
    )
    warm_path.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="warm initial state"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_missing_warm_initial(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    warm_path = next(path for path in candidate if "-warm-0-" in path.name)
    document = json.loads(warm_path.read_text(encoding="utf-8"))
    del document["pair"]["warm_initial"]
    warm_path.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="missing warm_initial"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_unexpected_report_field(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(candidate[0].read_text(encoding="utf-8"))
    document["unbounded_extension"] = []
    candidate[0].write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="unexpected unbounded_extension"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_tool_identity_drift(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    path = candidate[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    document["input"]["toolchain"]["rustc"]["sha256"] = "e" * 64
    _refresh_input_identity(path, document)

    with pytest.raises(MODULE.ProfileContractError, match="audited input identity"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_execution_source_identity_drift(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    path = candidate[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    document["input"]["execution_source"] = _tree_fingerprint(
        "drifted-execution-source"
    )
    _refresh_input_identity(path, document)

    with pytest.raises(MODULE.ProfileContractError, match="audited input identity"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_package_source_root_drift_within_pair(
    tmp_path: Path,
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    warm_path = next(path for path in candidate if "-warm-0-" in path.name)
    document = json.loads(warm_path.read_text(encoding="utf-8"))
    document["input"]["package_id_source_root"] = "/another/private/source"
    _refresh_input_identity(warm_path, document)

    with pytest.raises(
        MODULE.ProfileContractError,
        match=(
            "escapes package_id_source_root|unit inventory|source root differs|"
            "not its retained source"
        ),
    ):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_same_revision(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    for path in candidate:
        document = json.loads(path.read_text(encoding="utf-8"))
        document["input"]["git_revision"] = "a" * 40
        _refresh_input_identity(path, document)

    with pytest.raises(MODULE.ProfileContractError, match="distinct Git revisions"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_overlapping_capture(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    document["result"]["ended_at_unix_ns"] = 1_003_000_001
    baseline[0].write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="captures overlap"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_capture_time_order_drift(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    first = json.loads(baseline[0].read_text(encoding="utf-8"))
    second = json.loads(candidate[0].read_text(encoding="utf-8"))
    first_times = (
        first["result"]["started_at_unix_ns"],
        first["result"]["ended_at_unix_ns"],
    )
    second_times = (
        second["result"]["started_at_unix_ns"],
        second["result"]["ended_at_unix_ns"],
    )
    first["result"]["started_at_unix_ns"], first["result"]["ended_at_unix_ns"] = (
        second_times
    )
    second["result"]["started_at_unix_ns"], second["result"]["ended_at_unix_ns"] = (
        first_times
    )
    baseline[0].write_text(json.dumps(first), encoding="utf-8")
    candidate[0].write_text(json.dumps(second), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="capture time order"):
        MODULE.compare(baseline, candidate)


@pytest.mark.parametrize("identifier", ("pair_id", "capture_id"))
def test_schema_v4_rejects_non_derived_identifiers(
    tmp_path: Path, identifier: str
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    document["pair"][identifier] = _sha256(f"forged:{identifier}")
    baseline[0].write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match=f"non-derived {identifier.split('_')[0]}"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_allows_distinct_revision_authenticated_caches(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    replacement = _tree_fingerprint("different-audited-cache")
    for path in candidate:
        document = json.loads(path.read_text(encoding="utf-8"))
        document["input"]["cargo_cache"] = copy.deepcopy(replacement)
        document["input"]["qualification"]["cargo_cache_tree"] = copy.deepcopy(
            replacement
        )
        if document["input"]["profile_mode"] == "cold":
            document["input"]["private_cargo_input"] = copy.deepcopy(replacement)
        _refresh_input_identity(path, document)

    # Update the candidate cold-final receipts because the altered audited cache
    # changes each cold input digest, but does not change the retained mutation.
    pair_ids = {
        json.loads(path.read_text(encoding="utf-8"))["pair"]["pair_id"]
        for path in candidate
    }
    for pair_id in pair_ids:
        members = _pair_members(candidate, pair_id)
        cold_path = next(
            path
            for path in members
            if json.loads(path.read_text(encoding="utf-8"))["pair"]["mode"]
            == "cold"
        )
        cold = json.loads(cold_path.read_text(encoding="utf-8"))
        _rewrite_pair_receipt(
            members,
            lambda receipt, digest=cold["input_sha256"]: receipt.__setitem__(
                "cold_input_sha256", digest
            ),
        )
    _refresh_session_manifest(baseline, candidate)

    report = MODULE.compare(baseline, candidate)
    assert report["valid"] is False
    assert [finding["code"] for finding in report["findings"]] == [
        MODULE.UNQUALIFIED_KERNEL_ISOLATION_CODE
    ]


def test_schema_v4_rejects_hardlinked_receipt(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    receipt_path = baseline[0].parent / document["pair"]["cold_final_receipt"]["file"]
    source = tmp_path / "outside-receipt-copy.json"
    source.write_bytes(receipt_path.read_bytes())
    receipt_path.unlink()
    os.link(source, receipt_path)

    with pytest.raises(MODULE.ProfileContractError, match="single-link regular file"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_duplicate_json_fields(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    baseline[0].write_bytes(b'{"schema_version":4,"schema_version":4}')

    with pytest.raises(MODULE.ProfileContractError, match="duplicate field"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_reports_from_two_session_roots(tmp_path: Path) -> None:
    baseline, _, _ = _paired_set(tmp_path / "first")
    _, candidate, _ = _paired_set(tmp_path / "second")

    with pytest.raises(MODULE.ProfileContractError, match="share one session root"):
        MODULE.compare(baseline, candidate)


@pytest.mark.parametrize("marker", ("session.failed.json", "session.unusable.json"))
def test_schema_v4_rejects_disqualifying_session_marker(
    tmp_path: Path, marker: str
) -> None:
    baseline, candidate, session_id = _paired_set(tmp_path)
    session_root = tmp_path / f"paired-{session_id}"
    (session_root / marker).symlink_to(session_root / "missing-target")

    with pytest.raises(MODULE.ProfileContractError, match="disqualifying marker"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_invalid_session_complete_marker(tmp_path: Path) -> None:
    baseline, candidate, session_id = _paired_set(tmp_path)
    session_root = tmp_path / f"paired-{session_id}"
    complete = json.loads(
        (session_root / "session.complete.json").read_text(encoding="utf-8")
    )
    complete["reports"] = 47
    (session_root / "session.complete.json").write_bytes(_canonical_bytes(complete))

    with pytest.raises(MODULE.ProfileContractError, match="complete marker is invalid"):
        MODULE.compare(baseline, candidate)


@pytest.mark.parametrize("mutation", ("order", "hash", "duplicate"))
def test_schema_v4_rejects_inexact_session_manifest(
    tmp_path: Path, mutation: str
) -> None:
    baseline, candidate, session_id = _paired_set(tmp_path)
    session_root = tmp_path / f"paired-{session_id}"
    manifest_path = session_root / "reports.manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if mutation == "order":
        manifest["members"][0], manifest["members"][1] = (
            manifest["members"][1],
            manifest["members"][0],
        )
    elif mutation == "hash":
        manifest["members"][0]["sha256"] = "f" * 64
    else:
        manifest["members"][1] = copy.deepcopy(manifest["members"][0])
    manifest_payload = _canonical_bytes(manifest)
    manifest_path.write_bytes(manifest_payload)
    complete_path = session_root / "session.complete.json"
    complete = json.loads(complete_path.read_text(encoding="utf-8"))
    complete["manifest_bytes"] = len(manifest_payload)
    complete["manifest_sha256"] = hashlib.sha256(manifest_payload).hexdigest()
    complete_path.write_bytes(_canonical_bytes(complete))

    with pytest.raises(MODULE.ProfileContractError, match="manifest"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_bounds_report_bytes(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    monkeypatch.setattr(MODULE, "MAX_PROFILE_REPORT_BYTES", 16)

    with pytest.raises(MODULE.ProfileContractError, match="validation limit"):
        MODULE.compare(baseline, candidate)


@pytest.mark.parametrize(
    "payload,match",
    (
        (b"not-json\n", "unable to read"),
        (b"[]\n", "must be a Cargo JSON object"),
        (
            b'{"reason":"compiler-artifact","reason":"build-finished"}\n',
            "duplicate field",
        ),
    ),
)
def test_schema_v4_rejects_malformed_cargo_messages(
    tmp_path: Path, payload: bytes, match: str
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    path = baseline[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    message_path = path.parent / document["result"]["message_log"]
    message_path.write_bytes(payload)
    document["result"]["message_log_bytes"] = len(payload)
    document["result"]["message_log_sha256"] = hashlib.sha256(payload).hexdigest()
    path.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match=match):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_non_boolean_artifact_fresh(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    path = baseline[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    artifact = _artifact(0, fresh=False)
    artifact["fresh"] = "false"
    payload = _canonical_bytes(artifact) + b"\n"
    message_path = path.parent / document["result"]["message_log"]
    message_path.write_bytes(payload)
    document["result"]["message_log_bytes"] = len(payload)
    document["result"]["message_log_sha256"] = hashlib.sha256(payload).hexdigest()
    path.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="fresh must be a boolean"):
        MODULE.compare(baseline, candidate)


def test_cargo_log_loader_never_uses_whole_file_read(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    original = MODULE._stable_evidence_file

    def refuse_message_log(path: Path, label: str, *, maximum_bytes: int):
        if "Cargo message log" in label:
            raise AssertionError("Cargo message log used whole-file evidence read")
        return original(path, label, maximum_bytes=maximum_bytes)

    monkeypatch.setattr(MODULE, "_stable_evidence_file", refuse_message_log)

    report = MODULE.compare(baseline, candidate)
    assert report["valid"] is False
    assert [finding["code"] for finding in report["findings"]] == [
        MODULE.UNQUALIFIED_KERNEL_ISOLATION_CODE
    ]


def test_streamed_cargo_log_rejects_overlong_line(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    path = baseline[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    message_path = path.parent / document["result"]["message_log"]
    payload = b"x" * 33 + b"\n"
    message_path.write_bytes(payload)
    document["result"]["message_log_bytes"] = len(payload)
    document["result"]["message_log_sha256"] = hashlib.sha256(payload).hexdigest()
    path.write_text(json.dumps(document), encoding="utf-8")
    monkeypatch.setattr(MODULE, "MAX_MESSAGE_LINE_BYTES", 32)

    with pytest.raises(MODULE.ProfileContractError, match="oversized or unterminated"):
        MODULE.compare(baseline, candidate)


def test_cold_receipt_byte_limit_accepts_boundary_and_rejects_plus_one(
    tmp_path: Path,
) -> None:
    report_path = tmp_path / "report.json"
    overhead = len(_canonical_bytes({"padding": ""}))
    payload = _canonical_bytes(
        {"padding": "x" * (MODULE.MAX_RECEIPT_BYTES - overhead)}
    )
    assert len(payload) == MODULE.MAX_RECEIPT_BYTES
    receipt_path = tmp_path / "cold-final-receipt.json"
    receipt_path.write_bytes(payload)
    reference = {
        "bytes": len(payload),
        "file": receipt_path.name,
        "sha256": hashlib.sha256(payload).hexdigest(),
    }

    parsed = MODULE._receipt_reference(reference, report_path, "receipt")
    assert parsed[0] == reference

    too_large = copy.deepcopy(reference)
    too_large["bytes"] += 1
    with pytest.raises(MODULE.ProfileContractError, match="validation limit"):
        MODULE._receipt_reference(too_large, report_path, "receipt")


@pytest.mark.parametrize(
    "mutation",
    ("missing_locked", "duplicate_offline", "wrong_jobs", "extra_argument"),
)
def test_schema_v4_requires_exact_fixed_cargo_arguments(
    tmp_path: Path, mutation: str
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    path = baseline[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    arguments = document["input"]["cargo_args"]
    if mutation == "missing_locked":
        arguments.remove("--locked")
    elif mutation == "duplicate_offline":
        arguments.insert(arguments.index("--offline"), "--offline")
    elif mutation == "wrong_jobs":
        arguments[arguments.index("--jobs") + 1] = "2"
    else:
        arguments.append("--verbose")
    _refresh_input_identity(path, document)

    with pytest.raises(MODULE.ProfileContractError, match="fixed paired lane"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_requires_jobs_one(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    path = baseline[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    document["input"]["jobs"] = 2
    _refresh_input_identity(path, document)

    with pytest.raises(MODULE.ProfileContractError, match="jobs must be 1"):
        MODULE.compare(baseline, candidate)


@pytest.mark.parametrize("mode,forged_fresh", (("cold", True), ("warm", False)))
def test_schema_v4_rejects_forged_cold_warm_freshness(
    tmp_path: Path, mode: str, forged_fresh: bool
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    path = next(path for path in baseline if f"-{mode}-0-" in path.name)
    document = json.loads(path.read_text(encoding="utf-8"))
    units = len(document["result"]["unit_inventory"])
    payload = _message_payload(units, fresh=forged_fresh)
    message_path = path.parent / document["result"]["message_log"]
    message_path.write_bytes(payload)
    inventory, fresh, compiled = MODULE._cargo_inventory(payload, str(message_path))
    document["result"]["message_log_bytes"] = len(payload)
    document["result"]["message_log_sha256"] = hashlib.sha256(payload).hexdigest()
    document["result"]["unit_inventory"] = inventory
    document["result"]["unit_inventory_sha256"] = hashlib.sha256(
        _canonical_bytes(inventory)
    ).hexdigest()
    document["result"]["fresh_units"] = fresh
    document["result"]["compiled_units"] = compiled
    path.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match=f"{mode} capture must"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_empty_compiler_inventory(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    path = baseline[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    message_path = path.parent / document["result"]["message_log"]
    message_path.write_bytes(b"")
    result = document["result"]
    result["message_log_bytes"] = 0
    result["message_log_sha256"] = hashlib.sha256(b"").hexdigest()
    result["unit_inventory"] = []
    result["unit_inventory_sha256"] = hashlib.sha256(b"[]").hexdigest()
    result["fresh_units"] = 0
    result["compiled_units"] = 0
    path.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match="inventory is empty"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_rejects_cache_not_bound_to_qualification(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    path = baseline[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    replacement = _tree_fingerprint("unreviewed-cache")
    document["input"]["cargo_cache"] = replacement
    document["input"]["private_cargo_input"] = copy.deepcopy(replacement)
    _refresh_input_identity(path, document)

    with pytest.raises(MODULE.ProfileContractError, match="reviewed qualification cache"):
        MODULE.compare(baseline, candidate)


@pytest.mark.parametrize(
    "mutation,match",
    (
        ("platform", "authenticated host platform"),
        ("rss_unit", "Linux paired contract"),
        ("rss_before", "Linux paired contract"),
        ("rustc_release", "not Rust 1.93.1"),
        ("host_system", "must be Linux"),
    ),
)
def test_schema_v4_rejects_out_of_domain_host_tool_and_rss(
    tmp_path: Path, mutation: str, match: str
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    path = baseline[0]
    document = json.loads(path.read_text(encoding="utf-8"))
    if mutation == "platform":
        document["result"]["platform"] = "different-platform"
    elif mutation == "rss_unit":
        document["result"]["max_rss_unit"] = "bytes"
    elif mutation == "rss_before":
        document["result"]["max_rss_raw_before"] = 1
    elif mutation == "rustc_release":
        document["input"]["toolchain"]["rustc"]["version"] = "rustc 1.92.0"
        _refresh_input_identity(path, document)
    else:
        document["input"]["host"]["system"] = "Darwin"
        _refresh_input_identity(path, document)
    if mutation not in ("rustc_release", "host_system"):
        path.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(MODULE.ProfileContractError, match=match):
        MODULE.compare(baseline, candidate)


def test_schema_v4_accepts_closed_unknown_processor_sentinel(tmp_path: Path) -> None:
    baseline, _ = _qualification_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    host = document["input"]["host"]
    host["processor"] = "unknown"

    assert MODULE._strict_host(host, "host")["processor"] == "unknown"


def test_schema_v4_peak_rss_is_diagnostic_not_a_qualification_metric(
    tmp_path: Path,
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    for path in candidate:
        document = json.loads(path.read_text(encoding="utf-8"))
        document["result"]["max_rss_raw"] *= 1000
        path.write_text(json.dumps(document), encoding="utf-8")
    _refresh_session_manifest(baseline, candidate)

    report = MODULE.compare(baseline, candidate)
    assert report["valid"] is False
    assert [finding["code"] for finding in report["findings"]] == [
        MODULE.UNQUALIFIED_KERNEL_ISOLATION_CODE
    ]
    assert all(
        metric["metric"] != "peak_rss_bytes"
        for lane in report["lanes"]
        for mode in lane["modes"]
        for metric in mode["metrics"]
    )


def test_json_output_reservation_rejects_collisions_and_symlinks(
    tmp_path: Path,
) -> None:
    baseline, candidate = _qualification_set(tmp_path)
    collision = tmp_path / "collision.json"
    collision.write_bytes(b"preserve")
    symlink = tmp_path / "symlink.json"
    symlink.symlink_to(collision)
    original_report = baseline[0].read_bytes()
    for output in (collision, symlink, baseline[0]):
        status = MODULE.main(
            [
                "--baseline",
                *(str(path) for path in baseline),
                "--candidate",
                *(str(path) for path in candidate),
                "--json-out",
                str(output),
            ]
        )
        assert status == 2
    assert collision.read_bytes() == b"preserve"
    assert baseline[0].read_bytes() == original_report


def test_json_output_must_be_outside_paired_session(tmp_path: Path) -> None:
    baseline, candidate, session_id = _paired_set(tmp_path)
    output = tmp_path / f"paired-{session_id}" / "injected.json"

    status = MODULE.main(
        [
            "--baseline",
            *(str(path) for path in baseline),
            "--candidate",
            *(str(path) for path in candidate),
            "--json-out",
            str(output),
        ]
    )

    assert status == 2
    assert not output.exists()


def test_reserved_json_output_detects_name_replacement(tmp_path: Path) -> None:
    output = tmp_path / "comparison.json"
    reservation = MODULE._reserve_json_output(output, [])
    assert reservation is not None
    moved = tmp_path / "moved-owned-output.json"
    output.rename(moved)
    output.write_bytes(b"replacement")
    try:
        with pytest.raises(MODULE.ProfileContractError, match="changed before"):
            MODULE._write_reserved_output(reservation, b"{}\n")
    finally:
        MODULE._close_reserved_output(reservation, remove_owned=True)
    assert output.read_bytes() == b"replacement"


def test_anchored_evidence_read_detects_leaf_aba_swap(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    evidence = tmp_path / "evidence.json"
    replacement = tmp_path / "replacement.json"
    displaced = tmp_path / "displaced.json"
    evidence.write_bytes(b'{"value":"original"}')
    replacement.write_bytes(b'{"value":"replacement"}')
    original_open = MODULE.os.open
    swapped = False

    def racing_open(path: object, flags: int, *args: object, **kwargs: object) -> int:
        nonlocal swapped
        if path == evidence.name and kwargs.get("dir_fd") is not None and not swapped:
            swapped = True
            evidence.rename(displaced)
            replacement.rename(evidence)
            descriptor = original_open(path, flags, *args, **kwargs)
            evidence.rename(replacement)
            displaced.rename(evidence)
            return descriptor
        return original_open(path, flags, *args, **kwargs)

    monkeypatch.setattr(MODULE.os, "open", racing_open)

    with pytest.raises(MODULE.ProfileContractError, match="changed before it was opened"):
        MODULE._stable_evidence_file(
            evidence, "evidence", maximum_bytes=MODULE.MAX_SESSION_CONTROL_BYTES
        )


def test_schema_v4_final_recheck_covers_stderr_member(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    document = json.loads(baseline[0].read_text(encoding="utf-8"))
    stderr_path = baseline[0].parent / document["result"]["stderr_log"]
    original = MODULE._stream_regular_digest
    observations = 0

    def mutate_after_first_authentication(
        path: Path, label: str, *, maximum_bytes: int
    ) -> tuple[int, str, tuple[int, ...]]:
        nonlocal observations
        result = original(path, label, maximum_bytes=maximum_bytes)
        if path == stderr_path:
            observations += 1
            if observations == 1:
                stderr_path.write_bytes(b"late mutation")
        return result

    monkeypatch.setattr(MODULE, "_stream_regular_digest", mutate_after_first_authentication)

    with pytest.raises(MODULE.ProfileContractError, match="authentication failed|changed"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_binds_session_marker_schedule_semantics(tmp_path: Path) -> None:
    baseline, candidate, session_id = _paired_set(tmp_path)
    marker_path = tmp_path / f"paired-{session_id}" / "session.marker.json"
    marker = json.loads(marker_path.read_text(encoding="utf-8"))
    marker["schedule"][0]["mate_ordinal"] += 1
    marker_path.write_bytes(_canonical_bytes(marker))
    _refresh_session_manifest(baseline, candidate)

    with pytest.raises(MODULE.ProfileContractError, match="schedule row 1 differs"):
        MODULE.compare(baseline, candidate)


def test_schema_v4_binds_pair_marker_semantics(tmp_path: Path) -> None:
    baseline, candidate, _ = _paired_set(tmp_path)
    marker_path = baseline[0].parent / "pair.marker.json"
    marker = json.loads(marker_path.read_text(encoding="utf-8"))
    marker["cold_capture_id"] = "f" * 64
    marker_path.write_bytes(_canonical_bytes(marker))
    _refresh_session_manifest(baseline, candidate)

    with pytest.raises(MODULE.ProfileContractError, match="marker differs from reports"):
        MODULE.compare(baseline, candidate)
