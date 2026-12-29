"""Check fixture selection, frame integrity and the real commitment vectors."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def oracle():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_ledger_reveal")


def test_wire(oracle):
    fixture = oracle.FIXTURE.read_text()
    assert len(oracle.wire(fixture)) == 607
    for bad in ("", fixture + "\n" + fixture, "versioned.base64=AQ==", "versioned.base64=###"):
        with pytest.raises(ValueError):
            oracle.wire(bad)


def test_libraries(oracle, tmp_path):
    with pytest.raises(ValueError, match="expected one"):
        oracle.libraries(tmp_path)
    for name in oracle.CRATES:
        (tmp_path / f"lib{name}-one.rlib").touch()
    assert oracle.libraries(tmp_path).count("--extern") == 4
    (tmp_path / "libiroha_data_model-two.rlib").touch()
    with pytest.raises(ValueError, match="iroha_data_model"):
        oracle.libraries(tmp_path)


def test_vectors(oracle, tmp_path):
    if not (folder := os.getenv("FASTPQ_REVEAL_DEPS")):
        pytest.skip("set FASTPQ_REVEAL_DEPS to the data model build's debug/deps")
    oracle.generate(Path(folder), tmp_path)
    lines = (tmp_path / "expected").read_text().splitlines()
    raw = (tmp_path / "tx.bin").read_bytes()
    assert len(lines) == 15
    for row, offset in [(0, 39), (1, 39), (1, 40), (3, 31), (14, 31)]:
        changed = lines.copy()
        b = bytearray.fromhex(lines[row])
        b[offset] ^= 1
        changed[row] = b.hex()
        with pytest.raises(ValueError):
            oracle.validate("\n".join(changed), raw)
    with pytest.raises(ValueError):
        oracle.validate("\n".join(lines[:-1]), raw)
