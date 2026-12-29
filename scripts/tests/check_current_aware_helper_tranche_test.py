"""Mutation tests for the current-aware helper-tranche guard."""

from __future__ import annotations

import importlib.util
import json
import shutil
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts/check_current_aware_helper_tranche.py"
SPEC = importlib.util.spec_from_file_location("current_aware_guard", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
guard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guard)


def _fixture(tmp_path: Path) -> Path:
    rows = (REPO_ROOT / guard.INVENTORY).read_text().splitlines()[2:]
    relatives = [guard.INVENTORY]
    relatives.extend(Path(row.split("\t", 1)[0]) for row in rows)
    relatives.extend(asset[0] for asset in guard.ASSETS)
    relatives.extend(asset[0] for asset in guard.LOGICAL_CASE_ASSETS)
    for relative in relatives:
        destination = tmp_path / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(REPO_ROOT / relative, destination)
    return tmp_path


def test_live_tranche_passes() -> None:
    assert guard.check(REPO_ROOT) == []


def test_exact_tranche_entry_matches_guard() -> None:
    document = json.loads((REPO_ROOT / "ci/source_reduction_tranches.json").read_text())
    entry = next(
        item
        for item in document["tranches"]
        if item["id"] == "current-aware-three-way-helper-consolidation-v1"
    )
    assert entry["opening_revision"] == guard.OPENING_REVISION
    assert entry["opening_rust_lines"] == guard.OPENING_RUST_LINES
    assert entry["closing_rust_lines"] == guard.CLOSING_RUST_LINES
    assert entry["gross_deletion"] == guard.GROSS_DELETED_RUST_LINES
    assert entry["replacement_rust_lines"] == guard.REPLACEMENT_RUST_LINES
    assert entry["net_reduction"] == guard.NET_RUST_LINE_REDUCTION
    assert entry["logical_test_count"] == guard.TEST_COUNT
    assert entry["api_test_inventory_sha256"] == guard.TEST_INVENTORY_SHA256
    assert entry["file_inventory"] == {
        "bytes": guard.INVENTORY_BYTES,
        "path": str(guard.INVENTORY),
        "rows": 22,
        "sha256": guard.INVENTORY_SHA256,
    }
    assets = {item["path"]: item for item in entry["static_assets"]}
    for (
        path,
        byte_count,
        line_count,
        digest,
        _,
        case_count,
        inventory_digest,
    ) in guard.LOGICAL_CASE_ASSETS:
        assert assets[str(path)] == {
            "bytes": byte_count,
            "consumer_count": 1,
            "inventory_sha256": inventory_digest,
            "lines": line_count,
            "logical_case_count": case_count,
            "path": str(path),
            "sha256": digest,
        }


def test_missing_source_fails_closed(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    missing = Path("crates/ivm/src/iso20022.rs")
    (root / missing).unlink()
    assert any(str(missing) in finding for finding in guard.check(root))


def test_source_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    source = root / "crates/kotodama_lang/src/parser.rs"
    source.write_text(source.read_text().replace("parse", "changed_parse", 1))
    assert any("closing source SHA-256 drifted" in finding for finding in guard.check(root))


def test_inventory_path_duplication_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    inventory = root / guard.INVENTORY
    lines = inventory.read_text().splitlines()
    fields = lines[-1].split("\t")
    fields[0] = lines[-2].split("\t", 1)[0]
    lines[-1] = "\t".join(fields)
    inventory.write_text("\n".join(lines) + "\n")
    assert any("duplicate current-aware tranche path" in finding for finding in guard.check(root))


def test_asset_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    asset = root / guard.ASSETS[0][0]
    asset.write_bytes(asset.read_bytes() + b"\n")
    findings = guard.check(root)
    assert any("asset byte or line count drifted" in finding for finding in findings)
    assert any("asset SHA-256 drifted" in finding for finding in findings)


def test_asset_consumer_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    owner = root / guard.ASSETS[0][4]
    owner.write_text(owner.read_text().replace(guard.ASSETS[0][5], "missing.json", 1))
    assert any("one literal source consumer" in finding for finding in guard.check(root))


def test_logical_case_asset_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    asset = root / guard.LOGICAL_CASE_ASSETS[0][0]
    asset.write_bytes(asset.read_bytes() + b"\n")
    findings = guard.check(root)
    assert any("logical-case asset byte or line count drifted" in finding for finding in findings)
    assert any("logical-case asset SHA-256 drifted" in finding for finding in findings)


def test_logical_case_asset_consumer_drift_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    _, _, _, _, owner, _, inventory_digest = guard.LOGICAL_CASE_ASSETS[0]
    source = root / owner
    source.write_text(source.read_text().replace(inventory_digest, "0" * 64, 1))
    assert any(
        "one authenticated source consumer" in finding for finding in guard.check(root)
    )


def test_logical_case_asset_duplicate_consumer_is_rejected(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    _, _, _, _, _, _, inventory_digest = guard.LOGICAL_CASE_ASSETS[0]
    other = root / "crates/iroha_core/src/privacy_state.rs"
    other.write_text(other.read_text() + f'\n// "{inventory_digest}"\n')
    assert any(
        "one authenticated source consumer" in finding for finding in guard.check(root)
    )
