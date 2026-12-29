"""Mutation tests for the exact assertion-row reduction guard."""

from __future__ import annotations

import importlib.util
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts/check_exact_assertion_rows.py"
SPEC = importlib.util.spec_from_file_location("exact_assertion_rows_guard", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
guard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guard)


def _fixture(tmp_path: Path, monkeypatch) -> Path:
    inventory = tmp_path / guard.INVENTORY
    inventory.parent.mkdir(parents=True, exist_ok=True)
    inventory_lines = (REPO_ROOT / guard.INVENTORY).read_text().splitlines()
    inventory.write_text("\n".join(inventory_lines[:5]) + "\n")
    openings: dict[str, bytes] = {}
    rows = guard._load_inventory(REPO_ROOT, [])[:3]
    for row in rows:
        relative = Path(row["path"])
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes((REPO_ROOT / relative).read_bytes())
        openings[row["path"]] = guard._git_show(REPO_ROOT, row["path"])
    monkeypatch.setattr(guard, "_git_show", lambda root, relative: openings[relative])
    monkeypatch.setattr(guard, "EXPECTED_FILE_COUNT", len(rows))
    monkeypatch.setattr(
        guard,
        "EXPECTED_NET_REDUCTION",
        sum(int(row["net_reduction"]) for row in rows),
    )
    monkeypatch.setattr(guard, "MINIMUM_NET_REDUCTION", 1)
    monkeypatch.setattr(guard, "EXPECTED_SEMANTIC_UPDATE_COUNT", 0)
    monkeypatch.setattr(guard, "EXPECTED_SEMANTIC_UPDATE_REVISIONS", {})
    monkeypatch.setattr(guard, "SEMANTIC_ASSERTION_RELOCATIONS", {})
    return tmp_path


def _semantic_fixture(tmp_path: Path, monkeypatch) -> Path:
    target_path = "crates/iroha_config/tests/fixtures.rs"
    inventory = tmp_path / guard.INVENTORY
    inventory.parent.mkdir(parents=True, exist_ok=True)
    inventory_lines = (REPO_ROOT / guard.INVENTORY).read_text().splitlines()
    target_row = next(line for line in inventory_lines[2:] if line.startswith(f"{target_path}\t"))
    inventory.write_text("\n".join([*inventory_lines[:2], target_row]) + "\n")

    semantic_inventory = tmp_path / guard.SEMANTIC_UPDATES
    semantic_inventory.parent.mkdir(parents=True, exist_ok=True)
    semantic_inventory.write_bytes((REPO_ROOT / guard.SEMANTIC_UPDATES).read_bytes())

    target = tmp_path / target_path
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes((REPO_ROOT / target_path).read_bytes())
    opening = guard._git_show(REPO_ROOT, target_path)
    source_updates = guard._load_semantic_updates(REPO_ROOT, [])[target_path]
    semantic_sources = {
        (row["commit"], target_path): guard._git_show_at(
            REPO_ROOT, row["commit"], target_path
        )
        for row in source_updates
    }
    monkeypatch.setattr(guard, "_git_show", lambda root, relative: opening)
    monkeypatch.setattr(
        guard,
        "_git_show_at",
        lambda root, revision, relative: semantic_sources[(revision, relative)],
    )
    row = next(
        row
        for row in guard._load_inventory(REPO_ROOT, [])
        if row["path"] == target_path
    )
    monkeypatch.setattr(guard, "EXPECTED_FILE_COUNT", 1)
    monkeypatch.setattr(guard, "EXPECTED_NET_REDUCTION", int(row["net_reduction"]))
    monkeypatch.setattr(guard, "MINIMUM_NET_REDUCTION", 1)
    monkeypatch.setattr(guard, "SEMANTIC_ASSERTION_RELOCATIONS", {})
    return tmp_path


def _relocated_semantic_fixture(tmp_path: Path, monkeypatch) -> tuple[Path, str]:
    target_path = "crates/iroha_core/src/smartcontracts/isi/staking.rs"
    successor_path = "crates/iroha_core/src/smartcontracts/isi/staking_core_tests.rs"
    inventory_lines = (REPO_ROOT / guard.INVENTORY).read_text().splitlines()
    target_rows = [
        next(line for line in inventory_lines[2:] if line.startswith(f"{path}\t"))
        for path in (target_path, successor_path)
    ]
    inventory = tmp_path / guard.INVENTORY
    inventory.parent.mkdir(parents=True, exist_ok=True)
    inventory.write_text("\n".join([*inventory_lines[:2], *target_rows]) + "\n")

    semantic_lines = (REPO_ROOT / guard.SEMANTIC_UPDATES).read_text().splitlines()
    semantic_row = next(
        line for line in semantic_lines[2:] if line.startswith(f"{target_path}\t")
    )
    semantic_inventory = tmp_path / guard.SEMANTIC_UPDATES
    semantic_inventory.write_text("\n".join([*semantic_lines[:2], semantic_row]) + "\n")

    for relative in (target_path, successor_path):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes((REPO_ROOT / relative).read_bytes())
    openings = {
        relative: guard._git_show(REPO_ROOT, relative)
        for relative in (target_path, successor_path)
    }
    semantic_update = guard._load_semantic_updates(REPO_ROOT, [])[target_path][0]
    revision = semantic_update["commit"]
    semantic_source = guard._git_show_at(REPO_ROOT, revision, target_path)
    monkeypatch.setattr(guard, "_git_show", lambda root, relative: openings[relative])
    monkeypatch.setattr(
        guard,
        "_git_show_at",
        lambda root, source_revision, relative: semantic_source,
    )
    rows = guard._load_inventory(tmp_path, [])
    monkeypatch.setattr(guard, "EXPECTED_FILE_COUNT", len(rows))
    monkeypatch.setattr(
        guard,
        "EXPECTED_NET_REDUCTION",
        sum(int(row["net_reduction"]) for row in rows),
    )
    monkeypatch.setattr(guard, "MINIMUM_NET_REDUCTION", 1)
    monkeypatch.setattr(guard, "EXPECTED_SEMANTIC_UPDATE_COUNT", 1)
    monkeypatch.setattr(
        guard,
        "EXPECTED_SEMANTIC_UPDATE_REVISIONS",
        {target_path: (revision,)},
    )
    monkeypatch.setattr(
        guard,
        "SEMANTIC_ASSERTION_RELOCATIONS",
        {target_path: successor_path},
    )
    monkeypatch.setattr(guard, "SPLIT_SUCCESSORS", {})
    return tmp_path, successor_path


def _reseal_closing_identity(root: Path, relative: str) -> None:
    inventory = root / guard.INVENTORY
    lines = inventory.read_text().splitlines()
    columns = lines[1].split("\t")
    row_index = next(
        index for index, line in enumerate(lines[2:], 2) if line.startswith(f"{relative}\t")
    )
    row = lines[row_index].split("\t")
    payload = (root / relative).read_bytes()
    opening_lines = int(row[columns.index("opening_lines")])
    closing_lines = len(payload.splitlines())
    gross_deletion = int(row[columns.index("gross_deletion")])
    net_reduction = opening_lines - closing_lines
    row[columns.index("closing_lines")] = str(closing_lines)
    row[columns.index("closing_sha256")] = guard._sha256(payload)
    row[columns.index("replacement_lines")] = str(gross_deletion - net_reduction)
    row[columns.index("net_reduction")] = str(net_reduction)
    lines[row_index] = "\t".join(row)
    inventory.write_text("\n".join(lines) + "\n")


def _split_fixture(tmp_path: Path, monkeypatch) -> tuple[Path, str]:
    target_path = "crates/iroha_data_model/src/transaction/signed.rs"
    revision, successor_paths = guard.SPLIT_SUCCESSORS[target_path]
    inventory_lines = (REPO_ROOT / guard.INVENTORY).read_text().splitlines()
    target_row = next(line for line in inventory_lines[2:] if line.startswith(f"{target_path}\t"))
    inventory = tmp_path / guard.INVENTORY
    inventory.parent.mkdir(parents=True, exist_ok=True)
    inventory.write_text("\n".join([*inventory_lines[:2], target_row]) + "\n")

    semantic_lines = (REPO_ROOT / guard.SEMANTIC_UPDATES).read_text().splitlines()
    semantic_row = next(
        line for line in semantic_lines[2:] if line.startswith(f"{target_path}\t")
    )
    semantic_inventory = tmp_path / guard.SEMANTIC_UPDATES
    semantic_inventory.write_text("\n".join([*semantic_lines[:2], semantic_row]) + "\n")

    for relative in (target_path, *successor_paths):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes((REPO_ROOT / relative).read_bytes())
    opening = guard._git_show(REPO_ROOT, target_path)
    revision_sources = {
        (revision, relative): guard._git_show_at(REPO_ROOT, revision, relative)
        for relative in (target_path, *successor_paths)
    }
    monkeypatch.setattr(guard, "_git_show", lambda root, relative: opening)
    monkeypatch.setattr(
        guard,
        "_git_show_at",
        lambda root, source_revision, relative: revision_sources[
            (source_revision, relative)
        ],
    )
    row = next(
        row
        for row in guard._load_inventory(REPO_ROOT, [])
        if row["path"] == target_path
    )
    monkeypatch.setattr(guard, "EXPECTED_FILE_COUNT", 1)
    monkeypatch.setattr(guard, "EXPECTED_NET_REDUCTION", int(row["net_reduction"]))
    monkeypatch.setattr(guard, "MINIMUM_NET_REDUCTION", 1)
    monkeypatch.setattr(guard, "EXPECTED_SEMANTIC_UPDATE_COUNT", 1)
    monkeypatch.setattr(
        guard, "EXPECTED_SEMANTIC_UPDATE_REVISIONS", {target_path: (revision,)}
    )
    monkeypatch.setattr(
        guard, "SPLIT_SUCCESSORS", {target_path: (revision, successor_paths)}
    )
    monkeypatch.setattr(guard, "SEMANTIC_ASSERTION_RELOCATIONS", {})
    return tmp_path, successor_paths[0]


def _first_row(root: Path) -> dict[str, str]:
    rows = guard._load_inventory(root, [])
    assert rows
    return rows[0]


def test_live_guard_passes() -> None:
    assert guard.check(REPO_ROOT) == []


def test_missing_source_fails_closed(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    (root / _first_row(root)["path"]).unlink()
    assert any("missing or non-regular source" in finding for finding in guard.check(root))


def test_opening_preimage_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    row = _first_row(root)
    original = guard._git_show(REPO_ROOT, row["path"])
    monkeypatch.setattr(
        guard,
        "_git_show",
        lambda candidate_root, relative: (
            b"// drift\n" + original
            if relative == row["path"]
            else (root / relative).read_bytes()
        ),
    )
    findings = guard.check(root)
    assert any("opening identity drifted" in finding for finding in findings)


def test_candidate_assertion_argument_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    row = _first_row(root)
    source = root / row["path"]
    marker = f"{row['macro']}!("
    text = source.read_text()
    assert marker in text
    source.write_text(text.replace(marker, f"{row['macro']}!(bool => false, ", 1))
    findings = guard.check(root)
    assert any("closing identity drifted" in finding for finding in findings)
    assert any("assertion stream drifted" in finding for finding in findings)


def test_reviewed_taira_semantic_replacement_is_required(tmp_path: Path, monkeypatch) -> None:
    root = _semantic_fixture(tmp_path, monkeypatch)
    source = root / "crates/iroha_config/tests/fixtures.rs"
    text = source.read_text()
    marker = "Some(16*1024*1024)"
    assert marker in text
    source.write_text(text.replace(marker, "Some(21*1024*1024)", 1))
    findings = guard.check(root)
    assert any("closing identity drifted" in finding for finding in findings)
    assert any("semantic-source assertion stream drifted" in finding for finding in findings)


def test_reviewed_split_successor_is_accepted(tmp_path: Path, monkeypatch) -> None:
    root, _successor = _split_fixture(tmp_path, monkeypatch)
    assert guard.check(root) == []


def test_reviewed_staking_assertions_may_relocate_to_compact_child(
    tmp_path: Path, monkeypatch
) -> None:
    root, _successor = _relocated_semantic_fixture(tmp_path, monkeypatch)
    assert guard.check(root) == []


def test_resealed_staking_assertion_rename_breaks_semantic_relocation(
    tmp_path: Path, monkeypatch
) -> None:
    root, successor = _relocated_semantic_fixture(tmp_path, monkeypatch)
    source = root / successor
    text = source.read_text()
    assert "let err = RegisterPublicLaneValidator {" in text
    assert "matches!(err,Error::InvalidParameter" in text
    source.write_text(
        text.replace(
            "let err = RegisterPublicLaneValidator {",
            "let error = RegisterPublicLaneValidator {",
            1,
        ).replace(
            "matches!(err,Error::InvalidParameter",
            "matches!(error,Error::InvalidParameter",
            1,
        )
    )
    _reseal_closing_identity(root, successor)
    findings = guard.check(root)
    assert not any("closing identity drifted" in finding for finding in findings)
    assert any(
        "semantic-source relocated assertion stream drifted" in finding
        for finding in findings
    )


def test_split_successor_source_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root, successor = _split_fixture(tmp_path, monkeypatch)
    source = root / successor
    source.write_bytes(source.read_bytes() + b"// drift\n")
    assert any(
        "split-successor source identity drifted" in finding
        for finding in guard.check(root)
    )


def test_semantic_fixture_arbitrary_non_assertion_drift_is_rejected(
    tmp_path: Path, monkeypatch
) -> None:
    root = _semantic_fixture(tmp_path, monkeypatch)
    source = root / "crates/iroha_config/tests/fixtures.rs"
    text = source.read_text()
    marker = "Taira config should exist"
    assert marker in text
    source.write_text(text.replace(marker, "Taira config must exist", 1))
    findings = guard.check(root)
    assert any("closing identity drifted" in finding for finding in findings)
    assert not any("semantic-source assertion stream drifted" in finding for finding in findings)


def test_semantic_source_blob_identity_drift_is_rejected(
    tmp_path: Path, monkeypatch
) -> None:
    root = _semantic_fixture(tmp_path, monkeypatch)
    inventory = root / guard.SEMANTIC_UPDATES
    text = inventory.read_text()
    marker = "a199014fe293d7ce797c14571a1e7a6d25e8d1dd"
    assert marker in text
    inventory.write_text(text.replace(marker, "0199014fe293d7ce797c14571a1e7a6d25e8d1dd", 1))
    findings = guard.check(root)
    assert any("semantic update source identity drifted" in finding for finding in findings)


def test_macro_definition_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    row = _first_row(root)
    source = root / row["path"]
    text = source.read_text()
    marker = f"macro_rules! {row['macro']}"
    assert marker in text
    source.write_text(text.replace(marker, marker + "_removed", 1))
    findings = guard.check(root)
    assert any("macro definition inventory drifted" in finding for finding in findings)


def test_inventory_accounting_drift_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    inventory = root / guard.INVENTORY
    lines = inventory.read_text().splitlines()
    columns = lines[2].split("\t")
    columns[8] = str(int(columns[8]) - 1)
    lines[2] = "\t".join(columns)
    inventory.write_text("\n".join(lines) + "\n")
    findings = guard.check(root)
    assert any("line accounting" in finding or "line delta" in finding for finding in findings)
    assert any("aggregate line accounting drifted" in finding for finding in findings)


def test_duplicate_inventory_path_is_rejected(tmp_path: Path, monkeypatch) -> None:
    root = _fixture(tmp_path, monkeypatch)
    inventory = root / guard.INVENTORY
    lines = inventory.read_text().splitlines()
    lines.append(lines[2])
    inventory.write_text("\n".join(lines) + "\n")
    findings = guard.check(root)
    assert any("file count drifted" in finding for finding in findings)
    assert any("duplicate inventory path" in finding for finding in findings)
