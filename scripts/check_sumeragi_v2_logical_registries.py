#!/usr/bin/env python3
"""Authenticate the large Sumeragi v2 logical-case registries."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import re
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MANIFEST = Path("ci/sumeragi_v2_logical_registries.v1.json")
EXPECTED_OPENING_LINES = 122_413
EXPECTED_CLOSING_LINES = 101_429
EXPECTED_GROSS_DELETION = 21_323
EXPECTED_REPLACEMENT = 339
EXPECTED_NET_REDUCTION = 20_984
EXPECTED_LOGICAL_CASES = 618
EXPECTED_EXTERNAL_WRAPPERS = 321
EXPECTED_STABLE_CASES = 297
AUTHORIZED_EXTERNAL_RENAMES = {
    "completed_exact_serve_episode_reopens_once_for_new_runtime_witness":
        "exact_serve_predecessor_admission_is_transient_and_barrier_bound",
    "exact_serve_claim_waits_out_full_control_prefix_before_older_causal_admission":
        "exact_serve_admission_waits_out_full_control_prefix_before_older_causal_work",
    "exact_serve_predecessor_episode_services_older_local_without_admitting_later_io":
        "exact_serve_predecessor_admission_services_older_local_without_admitting_later_io",
    "late_passive_fetch_completion_issues_one_serve_predecessor_episode_and_steps":
        "late_passive_fetch_completion_opens_one_serve_predecessor_admission_and_steps",
    "repeated_exact_serve_claims_close_all_older_sources_before_later_io":
        "repeated_exact_serve_admissions_close_all_older_sources_before_later_io",
}
AUTHORIZED_REVIEWED_POSTIMAGE_PROVENANCE = {
    "base_revision": "c2599ce52c4f66162bbebfb99961e04c63b10410",
    "overlay_revision": "d248cbd127b0188282b761c85239a62c0c4c3d80",
    "review_method": "preserve the c259 consolidation layout and apply the d248 semantic source delta",
    "sources": [
        {
            "base_closing_sha256": "8e426b7f81e919e3adfd730eb88e7bbdbe2216121499c80046d651a969cb41ef",
            "closing_sha256": "3bf0eadbdef88da4d3ebad97bd628b2e68e08fd7d7b5857e629c7f68a5f93e8d",
            "overlay_opening_sha256": "3a7218521153eac953f002e7e9215c092f693101d217e771acd4fea6a0267dfe",
            "path": "crates/iroha_core/src/sumeragi/tests/v2_worker_equivocation_and_selected_serve_fixture.rs",
            "semantic_delta": "replace predecessor-admission helpers with exact episode witness, claim, and finish helpers",
        },
        {
            "base_closing_sha256": "b4e023c528ce068df688c6470a27a25ba14df45fb7553f053f8877cdda253fa9",
            "closing_sha256": "a512258454aed5eebed75c4a546aeaf4c34d41aaa3bd4353ebcc88e9b888234a",
            "overlay_opening_sha256": "a512258454aed5eebed75c4a546aeaf4c34d41aaa3bd4353ebcc88e9b888234a",
            "path": "crates/iroha_core/src/sumeragi/tests/v2_worker_nonzero_view_restart.rs",
            "semantic_delta": "use the d248 live-clock activation API without the retired test permit argument",
        },
        {
            "base_closing_sha256": "65c47cdfb4ef5f55a80970a06ddf987380013c6753eea7511d469d9c2484dd63",
            "closing_sha256": "0017799251ff0e4919aea03aef34c4a36c73f53f14673c7d16b63030b4c0f094",
            "overlay_opening_sha256": "8869209a8a964cca2c30ddc06edcaae21bc1569a7fa87b29f3d55d4195d3c62e",
            "path": "crates/iroha_core/src/sumeragi/tests/v2_runtime_unsealed_01b_lifecycle_bounds.rs",
            "semantic_delta": "name the exact Serve predecessor unit an episode in the reviewed assertion",
        },
    ],
}
FIELDS = [
    "opening_name",
    "classification",
    "candidate_target",
    "source_path",
    "attribute_sha256",
    "body_token_sha256",
    "assertion_token_sha256",
    "candidate_body_token_sha256",
]


def _sha256(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def _read_regular(root: Path, relative: Path) -> tuple[bytes, str]:
    path = root / relative
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"required registry input is not a regular file: {relative}")
    payload = path.read_bytes()
    try:
        text = payload.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ValueError(f"registry input is not UTF-8: {relative}") from error
    return payload, text


def _column_hash(rows: list[dict[str, str]], field: str) -> str:
    return _sha256("".join(f"{row[field]}\n" for row in rows).encode())


def check(root: Path) -> list[str]:
    """Return deterministic Sumeragi v2 registry violations for ``root``."""

    root = root.resolve()
    errors: list[str] = []
    try:
        manifest_payload, manifest_text = _read_regular(root, MANIFEST)
        manifest = json.loads(manifest_text)
    except (ValueError, json.JSONDecodeError) as error:
        return [str(error)]
    if manifest.get("schema_version") != 2:
        errors.append(f"{MANIFEST}: expected schema_version 2")
        return errors
    if manifest.get("upstream_replay_revision") != "c2599ce52c4f66162bbebfb99961e04c63b10410":
        errors.append(f"{MANIFEST}: unexpected upstream replay revision")
    if manifest.get("external_renames") != AUTHORIZED_EXTERNAL_RENAMES:
        errors.append(f"{MANIFEST}: authorized external rename map drifted")
    if (
        manifest.get("reviewed_postimage_provenance")
        != AUTHORIZED_REVIEWED_POSTIMAGE_PROVENANCE
    ):
        errors.append(f"{MANIFEST}: reviewed postimage provenance drifted")

    all_sources: dict[Path, str] = {}
    opening_lines = closing_lines = gross = replacement = 0
    governed_paths: set[Path] = set()
    for item in manifest.get("sources", []):
        relative = Path(item["path"])
        if relative in governed_paths:
            errors.append(f"{MANIFEST}: duplicate source {relative}")
            continue
        governed_paths.add(relative)
        opening_lines += item["opening_lines"]
        closing_lines += item["closing_lines"]
        gross += item["gross_deletion"]
        replacement += item["replacement_lines"]
        try:
            payload, text = _read_regular(root, relative)
        except ValueError as error:
            errors.append(str(error))
            continue
        all_sources[relative] = text
        lines = len(text.splitlines())
        if lines != item["closing_lines"]:
            errors.append(f"{relative}: expected {item['closing_lines']} lines, found {lines}")
        actual_sha = _sha256(payload)
        if actual_sha != item["closing_sha256"]:
            errors.append(
                f"{relative}: SHA-256 mismatch: expected {item['closing_sha256']}, found {actual_sha}"
            )
    if (opening_lines, closing_lines, gross, replacement) != (
        EXPECTED_OPENING_LINES,
        EXPECTED_CLOSING_LINES,
        EXPECTED_GROSS_DELETION,
        EXPECTED_REPLACEMENT,
    ):
        errors.append(f"{MANIFEST}: aggregate source accounting mismatch")
    if opening_lines - closing_lines != EXPECTED_NET_REDUCTION:
        errors.append(f"{MANIFEST}: opening/closing reduction mismatch")
    if gross - replacement != EXPECTED_NET_REDUCTION:
        errors.append(f"{MANIFEST}: gross/replacement reduction mismatch")

    logical = external = stable = 0
    all_rows: list[dict[str, str]] = []
    combined = "\n".join(all_sources.values())
    for family in manifest.get("families", []):
        name = family["name"]
        asset = Path(family["inventory"])
        try:
            payload, text = _read_regular(root, asset)
        except ValueError as error:
            errors.append(str(error))
            continue
        if len(payload) != family["inventory_bytes"]:
            errors.append(
                f"{asset}: expected {family['inventory_bytes']} bytes, found {len(payload)}"
            )
        actual_sha = _sha256(payload)
        if actual_sha != family["inventory_sha256"]:
            errors.append(
                f"{asset}: SHA-256 mismatch: expected {family['inventory_sha256']}, found {actual_sha}"
            )
        reader = csv.DictReader(text.splitlines(), delimiter="\t")
        if reader.fieldnames != FIELDS:
            errors.append(f"{asset}: unexpected schema {reader.fieldnames!r}")
            continue
        rows = list(reader)
        all_rows.extend(rows)
        internal = [row for row in rows if row["classification"] == "internal"]
        family_external = [row for row in rows if row["classification"] == "external"]
        logical += len(rows)
        stable += len(internal)
        external += len(family_external)
        if (len(rows), len(internal), len(family_external)) != (
            family["logical_cases"],
            family["stable_cases"],
            family["external_wrappers"],
        ):
            errors.append(f"{asset}: family case counts mismatch")
        for field, expected_hash in family["column_sha256"].items():
            actual_hash = _column_hash(rows, field)
            if actual_hash != expected_hash:
                errors.append(
                    f"{asset}: {field} inventory mismatch: expected {expected_hash}, found {actual_hash}"
                )
        expected_ids = [
            f"sumeragi_{name}_case_{index:04d}"
            for index in range(1, family["stable_cases"] + 1)
        ]
        if [row["candidate_target"] for row in internal] != expected_ids:
            errors.append(f"{asset}: stable IDs must be sequential and ordered")
        observed_renames = {
            row["opening_name"]: row["candidate_target"]
            for row in family_external
            if row["candidate_target"] != row["opening_name"]
        }
        expected_renames = {
            opening: target
            for opening, target in AUTHORIZED_EXTERNAL_RENAMES.items()
            if any(row["opening_name"] == opening for row in family_external)
        }
        if observed_renames != expected_renames:
            errors.append(f"{asset}: external wrapper rename map drifted")
        for row in rows:
            for field in (
                "attribute_sha256",
                "body_token_sha256",
                "assertion_token_sha256",
                "candidate_body_token_sha256",
            ):
                if not re.fullmatch(r"[0-9a-f]{64}", row[field]):
                    errors.append(f"{asset}: {row['opening_name']} has malformed {field}")
        if any(Path(row["source_path"]) not in governed_paths for row in rows):
            errors.append(f"{asset}: source path escapes the governed closure")
        macro = f"sumeragi_{name}_logical_case!"
        if combined.count(f"{macro}(") != family["stable_cases"]:
            errors.append(f"{name}: typed invocation count mismatch")
        pattern = re.compile(
            rf"{re.escape(macro)}\([^\n]*?"
            rf"(?P<target>sumeragi_{re.escape(name)}_case_\d{{4}}),\s*"
            rf'"(?P<opening>[A-Za-z0-9_]+)",\s*'
            rf'"(?P<attribute>[0-9a-f]{{64}})",\s*'
            rf'"(?P<body>[0-9a-f]{{64}})",\s*'
            rf'"(?P<assertion>[0-9a-f]{{64}})"\s*=>',
        )
        observed_invocations = {
            match["target"]: (
                match["opening"],
                match["attribute"],
                match["body"],
                match["assertion"],
            )
            for match in pattern.finditer(combined)
        }
        expected_invocations = {
            row["candidate_target"]: (
                row["opening_name"],
                row["attribute_sha256"],
                row["body_token_sha256"],
                row["assertion_token_sha256"],
            )
            for row in internal
        }
        if observed_invocations != expected_invocations:
            errors.append(f"{name}: typed invocation evidence drifted")
        consumer = f'include_str!("{name}_logical_case_inventory.v1.tsv")'
        if combined.count(consumer) != 1:
            errors.append(f"{asset}: inventory must have exactly one include_str! consumer")
        if family["inventory_sha256"] not in combined:
            errors.append(f"{name}: exact inventory SHA-256 is not source-bound")

    if (logical, stable, external) != (
        EXPECTED_LOGICAL_CASES,
        EXPECTED_STABLE_CASES,
        EXPECTED_EXTERNAL_WRAPPERS,
    ):
        errors.append(f"{MANIFEST}: aggregate logical-case counts mismatch")
    names = [row["opening_name"] for row in all_rows]
    targets = [row["candidate_target"] for row in all_rows]
    if len(names) != len(set(names)):
        errors.append(f"{MANIFEST}: opening names must be unique")
    if len(targets) != len(set(targets)):
        errors.append(f"{MANIFEST}: candidate targets must be unique")
    for row in all_rows:
        if row["classification"] == "external":
            count = len(
                re.findall(rf"\bfn\s+{re.escape(row['candidate_target'])}\s*\(", combined)
            )
            if count != 1:
                errors.append(
                    f"external wrapper {row['candidate_target']} must have one literal definition, found {count}"
                )
            if row["candidate_target"] != row["opening_name"] and re.search(
                rf"\bfn\s+{re.escape(row['opening_name'])}\s*\(", combined
            ):
                errors.append(f"renamed external wrapper {row['opening_name']} remains literal")
        elif re.search(rf"\bfn\s+{re.escape(row['opening_name'])}\s*\(", combined):
            errors.append(
                f"internal opening name {row['opening_name']} must map only to its stable ID"
            )
    if _sha256(manifest_payload) != manifest["self_sha256_excluding_field"]:
        # The field authenticates a canonical copy with this value blank.
        canonical = dict(manifest)
        canonical["self_sha256_excluding_field"] = ""
        payload = (json.dumps(canonical, indent=2, sort_keys=True) + "\n").encode()
        if _sha256(payload) != manifest["self_sha256_excluding_field"]:
            errors.append(f"{MANIFEST}: canonical manifest SHA-256 mismatch")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Verify the Sumeragi v2 logical-case registries"
    )
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args()
    errors = check(args.root)
    if errors:
        print("Sumeragi v2 logical-case registry violations:")
        for error in errors:
            print(f"  - {error}")
        return 1
    print(
        "Sumeragi v2 logical-case registries passed: "
        f"{EXPECTED_LOGICAL_CASES} cases, {EXPECTED_STABLE_CASES} stable IDs, "
        f"{EXPECTED_EXTERNAL_WRAPPERS} external wrappers, "
        f"{EXPECTED_NET_REDUCTION} Rust lines removed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
