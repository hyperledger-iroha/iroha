"""Mutation tests for the Iroha CLI SoraCloud asset-migration guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check_cli_soracloud_asset_migration.py"
SPEC = importlib.util.spec_from_file_location("check_cli_soracloud_assets", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def _copy_inputs(destination: Path) -> Path:
    source = ROOT / GUARD.SOURCE
    target_source = destination / GUARD.SOURCE
    target_source.parent.mkdir(parents=True)
    shutil.copyfile(source, target_source)
    for companion in GUARD.TEST_COMPANIONS:
        target = destination / companion
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / companion, target)
    text = source.read_text(encoding="utf-8")
    for _, value in GUARD.INCLUDE_LITERAL_PATTERN.findall(text):
        relative = GUARD.SOURCE.parent / value
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / relative, target)
    return destination


def test_repository_migration_matches_pinned_contract() -> None:
    assert GUARD.check(ROOT) == []
    assert GUARD.OPENING_REVISION == "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
    assert GUARD.OPENING_RUST_LINES == 30_481
    assert GUARD.CLOSING_RUST_LINES == 26_421
    assert GUARD.GROSS_DELETED_RUST_LINES == 7_831
    assert GUARD.REPLACEMENT_RUST_LINES == 3_771
    assert GUARD.NET_RUST_LINE_REDUCTION == 4_060
    assert len(GUARD.ASSETS) == 27
    assert GUARD.PRIMARY_TEST_COUNT == 232
    assert GUARD.TEST_COUNT == 242


def test_test_name_attribute_or_assertion_drift_is_rejected(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    source = root / GUARD.SOURCE
    text = source.read_text(encoding="utf-8")
    source.write_text(
        text.replace("#[cfg(unix)]\n    #[test]", "#[cfg(any(unix))]\n    #[test]", 1),
        encoding="utf-8",
    )

    findings = GUARD.check(root)

    assert "ordered SoraCloud test names/attributes SHA-256 drifted" in findings


def test_duplicate_non_cfg_function_definition_is_rejected(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    source = root / GUARD.SOURCE
    source.write_text(
        source.read_text(encoding="utf-8") + "\nfn site_package_json() {}\n",
        encoding="utf-8",
    )

    findings = GUARD.check(root)

    assert any(
        finding.startswith("duplicate non-cfg top-level function definitions:")
        and "site_package_json" in finding
        for finding in findings
    )


def test_missing_include_target_is_rejected(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    (root / GUARD.ASSETS[0].path).unlink()

    findings = GUARD.check(root)

    assert f"missing or non-regular file: {GUARD.ASSETS[0].path}" in findings


def test_template_bytes_or_consumer_count_drift_is_rejected(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    asset = GUARD.ASSETS[0]
    path = root / asset.path
    path.write_bytes(path.read_bytes() + b"\n")
    source = root / GUARD.SOURCE
    include = asset.path.relative_to(GUARD.SOURCE.parent).as_posix()
    text = source.read_text(encoding="utf-8")
    literal = f'include_str!("{include}")'
    source.write_text(text.replace(literal, f"[{literal}, {literal}][0]", 1), encoding="utf-8")

    findings = GUARD.check(root)

    assert f"migrated template byte length drifted: {asset.path}" in findings
    assert f"migrated template SHA-256 drifted: {asset.path}" in findings
    assert f"migrated template must have exactly one source consumer: {asset.path}" in findings


def test_retained_current_helpers_must_not_gain_donor_assets(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    donor_asset = root / GUARD.ASSET_ROOT / "stale_donor_only.md"
    donor_asset.write_text("stale donor asset\n", encoding="utf-8")

    findings = GUARD.check(root)

    assert any(
        finding.startswith("package-local migrated template inventory drifted:")
        and "stale_donor_only.md" in finding
        for finding in findings
    )


def test_accounting_mutation_is_rejected(monkeypatch) -> None:
    monkeypatch.setattr(GUARD, "REPLACEMENT_RUST_LINES", 3_326)

    findings = GUARD.check(ROOT)

    assert "opening/gross-deletion/replacement/closing accounting drifted" in findings
    assert "gross-deletion/replacement/net accounting drifted" in findings
