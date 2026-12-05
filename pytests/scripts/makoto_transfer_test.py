"""Exercise the Rust fixture to Makoto test-program adapter without a sibling checkout."""

import importlib.util
import json
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "check_transfer", ROOT / "tests/interop/makoto/check_transfer.py"
)
runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(runner)


def entries():
    path = runner.FIXTURES / "transaction_fixtures.manifest.json"
    return json.loads(path.read_text())["fixtures"]


def test_optional_nonzero_integers():
    assert runner.integer(None, 32, True) == "None"
    assert runner.integer(0, 64) == "0u64"
    assert runner.integer(2**32 - 1, 32, True) == "Some(4294967295u32)"
    for value in (False, -1, 0, 2**32, "1"):
        with pytest.raises(ValueError):
            runner.integer(value, 32, True)


def test_case_rejects_inconsistent_publication():
    entry = next(row for row in entries() if row["name"] == "transfer_asset")
    for key, wrong in (
        ("encoded_file", "../transfer_asset.norito"),
        ("payload_base64", ""),
        ("encoded_len", 1),
        ("signed_len", 1),
        ("signed_base64", "!"),
    ):
        with pytest.raises(ValueError):
            runner.fixture_case({**entry, key: wrong}, 0)


def test_every_published_case_runs_in_both_paths():
    rows = entries()
    source = runner.fixture_program(rows)
    assert "None)" in source and "Some(13u32)" in source
    for i in range(len(rows)):
        assert f"fn fixture_{i}()" in source
        assert f"let result_{i} = case_{i}();" in source
    with pytest.raises(ValueError):
        runner.fixture_program([])


def test_native_checks_each_signature_and_network():
    rows = entries()
    native = runner.fixture_program(rows, authenticate=True)
    assert native.count("transaction::verify_single(&signed, pin)") == 2 * len(rows)
    assert "verify_single" not in runner.fixture_program(rows)
    with pytest.raises(ValueError, match="deployment hash"):
        runner.fixture_case({**rows[0], "network_id": "hash:00#0000"}, 0, authenticate=True)
