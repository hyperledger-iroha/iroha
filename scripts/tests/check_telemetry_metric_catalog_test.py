"""Regression tests for the telemetry metric catalog guard."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "check_telemetry_metric_catalog",
    ROOT / "scripts/check_telemetry_metric_catalog.py",
)
assert SPEC and SPEC.loader
GUARD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(GUARD)


def copy_inputs(tmp_path: Path) -> Path:
    """Copy only the two files consumed by the guard."""
    for relative in (GUARD.CATALOG, GUARD.SOURCE):
        target = tmp_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    return tmp_path


def test_repository_catalog_passes() -> None:
    assert GUARD.check(ROOT) == []


@pytest.mark.parametrize(
    ("mutation", "finding"),
    [
        (lambda value: value.replace(b"\tregistered\n", b"\tunregistered\n", 1), "sha256"),
        (lambda value: value + b"unexpected\n", "bytes"),
        (lambda value: value.replace(b"txs\ttxs", b"txz\ttxs", 1), "sha256"),
    ],
)
def test_catalog_byte_drift_fails(tmp_path: Path, mutation, finding: str) -> None:
    root = copy_inputs(tmp_path)
    path = root / GUARD.CATALOG
    path.write_bytes(mutation(path.read_bytes()))
    assert any(finding in item for item in GUARD.check(root))


def test_factory_order_drift_fails(tmp_path: Path) -> None:
    root = copy_inputs(tmp_path)
    path = root / GUARD.SOURCE
    source = path.read_text()
    source = source.replace(
        'metrics.int_counter_vec("txs", &["type"])',
        'metrics.int_counter_vec("not_txs", &["type"])',
        1,
    )
    path.write_text(source)
    assert "typed factory key order differs" in "\n".join(GUARD.check(root))


def test_second_consumer_fails(tmp_path: Path) -> None:
    root = copy_inputs(tmp_path)
    path = root / GUARD.SOURCE
    path.write_text(path.read_text() + '\nconst EXTRA: &str = include_str!("metrics/catalog_v2.tsv");\n')
    assert "consumer count" in "\n".join(GUARD.check(root))
