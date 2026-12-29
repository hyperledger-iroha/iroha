"""Mutation tests for the Sumeragi localnet logical-registry guard."""

from __future__ import annotations

import importlib.util
from pathlib import Path
import shutil

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_sumeragi_localnet_logical_registry.py"
SPEC = importlib.util.spec_from_file_location("sumeragi_localnet_registry", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _fixture(tmp_path: Path) -> Path:
    for relative in (*GUARD.SOURCES, GUARD.ASSET, *GUARD.SELECTOR_INPUTS):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def _errors(root: Path) -> list[str]:
    errors = GUARD.check(root)
    assert errors, "mutation unexpectedly passed the Sumeragi localnet registry guard"
    return errors


def test_live_registry_passes() -> None:
    assert GUARD.check(ROOT) == []


@pytest.mark.parametrize("relative", tuple(GUARD.SOURCES))
def test_rejects_each_source_byte_mutation(tmp_path: Path, relative: Path) -> None:
    root = _fixture(tmp_path)
    path = root / relative
    payload = path.read_bytes()
    path.write_bytes(payload[:-1] + b" " + payload[-1:])
    errors = _errors(root)
    assert any(f"{relative}: byte count drifted" in error for error in errors)
    assert any(f"{relative}: SHA-256 mismatch" in error for error in errors)


def test_rejects_main_line_growth(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_bytes(path.read_bytes() + b"\n")
    errors = _errors(root)
    assert any(f"{GUARD.MAIN}: line count drifted" in error for error in errors)


def test_rejects_inventory_stable_id_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    path.write_text(path.read_text().replace("sumeragi_localnet_case_0001", "sumeragi_localnet_case_9999", 1))
    errors = _errors(root)
    assert any("stable internal IDs drifted" in error for error in errors)
    assert any("aggregate hashes drifted" in error for error in errors)


def test_rejects_inventory_attribute_digest_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    lines = path.read_text().splitlines()
    header = next(index for index, line in enumerate(lines) if line.startswith("target_id\t"))
    fields = lines[header + 1].split("\t")
    fields[9] = ("0" if fields[9][0] != "0" else "1") + fields[9][1:]
    lines[header + 1] = "\t".join(fields)
    path.write_text("\n".join(lines) + "\n")
    errors = _errors(root)
    assert any("attribute digest drifted" in error for error in errors)
    assert any("typed internal source invocations" in error for error in errors)


def test_rejects_inventory_body_digest_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.ASSET
    lines = path.read_text().splitlines()
    header = next(index for index, line in enumerate(lines) if line.startswith("target_id\t"))
    fields = lines[header + 1].split("\t")
    fields[15] = ("0" if fields[15][0] != "0" else "1") + fields[15][1:]
    lines[header + 1] = "\t".join(fields)
    path.write_text("\n".join(lines) + "\n")
    errors = _errors(root)
    assert any("semantic body inventory evidence drifted" in error for error in errors)
    assert any("typed internal source invocations" in error for error in errors)


def test_rejects_internal_source_mapping_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(path.read_text().replace("sumeragi_localnet_case_0001", "sumeragi_localnet_case_9999", 1))
    errors = _errors(root)
    assert any("typed internal source invocations" in error for error in errors)


def test_rejects_external_source_metadata_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    name = sorted(GUARD.EXTERNAL_WRAPPERS)[0]
    marker = f'sumeragi_localnet_external_case_body!("{name}"'
    path.write_text(path.read_text().replace(marker, 'sumeragi_localnet_external_case_body!("renamed_external"', 1))
    errors = _errors(root)
    assert any("typed external source bodies" in error for error in errors)


def test_rejects_external_literal_wrapper_rename(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    name = "permissioned_localnet_produces_blocks_within_bound"
    path.write_text(path.read_text().replace(f"async fn {name}()", f"async fn renamed_{name}()", 1))
    errors = _errors(root)
    assert any(f"external wrapper {name!r}" in error for error in errors)


def test_rejects_external_signature_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    name = "permissioned_localnet_produces_blocks_within_bound"
    path.write_text(path.read_text().replace(f"async fn {name}()", f"fn {name}()", 1))
    errors = _errors(root)
    assert any(f"external wrapper {name!r} signature drifted" in error for error in errors)


@pytest.mark.parametrize("copies", (0, 2))
def test_rejects_inventory_consumer_cardinality(tmp_path: Path, copies: int) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    marker = GUARD.INVENTORY_INCLUDE
    replacement = "removed_inventory_consumer" if copies == 0 else f"({marker}, {marker}).0"
    path.write_text(path.read_text().replace(marker, replacement, 1))
    errors = _errors(root)
    assert any("exactly one source consumer" in error for error in errors)


def test_rejects_removed_recursive_edge(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    edge = '#[path = "sumeragi_localnet_smoke/idle_chain.rs"]'
    path.write_text(path.read_text().replace(edge, "/* removed idle-chain edge */", 1))
    errors = _errors(root)
    assert any("recursive closure edges drifted" in error for error in errors)


def test_rejects_added_recursive_edge(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(path.read_text() + '\ninclude!("sumeragi_localnet_smoke/unexpected.rs");\n')
    errors = _errors(root)
    assert any("recursive closure edges drifted" in error for error in errors)


def test_rejects_four_peer_semantics_mutation(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    path = root / GUARD.MAIN
    path.write_text(path.read_text().replace(".with_peers(4)", ".with_peers(3)", 1))
    errors = _errors(root)
    assert any("critical DA/RBC/network marker 'with_peers(4)'" in error for error in errors)


def test_rejects_internal_name_becoming_operational_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    _, rows = GUARD._asset((root / GUARD.ASSET).read_text())
    name = next(row["opening_name"] for row in rows if row["disposition"] == "registry")
    selector = root / "scripts/new_sumeragi_localnet_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(f"cargo test -p integration_tests {name}\n")
    errors = _errors(root)
    assert any("operational/source selectors drifted" in error for error in errors)


def test_rejects_extra_external_selector_file(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    name = sorted(GUARD.EXTERNAL_WRAPPERS)[0]
    selector = root / "scripts/duplicate_sumeragi_localnet_selector.sh"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(f"cargo test -p integration_tests {name}\n")
    errors = _errors(root)
    assert any("operational/source selectors drifted" in error for error in errors)


def test_rejects_missing_external_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    name = "permissioned_localnet_soak_thousands"
    path = root / "specs/sumeragi.md"
    path.write_text(path.read_text().replace(name, "removed_soak_selector"))
    errors = _errors(root)
    assert any("operational/source selectors drifted" in error for error in errors)


def test_rejects_missing_postimage_handoff_selector(tmp_path: Path) -> None:
    root = _fixture(tmp_path)
    name = "sumeragi_status_json_endpoint_decodes_to_wire_end_to_end"
    path = root / "scripts/authenticated_nexus_handoff.py"
    path.write_text(path.read_text().replace(name, "removed_handoff_selector"))
    errors = _errors(root)
    assert any("operational/source selectors drifted" in error for error in errors)
