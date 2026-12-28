"""Exercise the canonical pending-record replay and source-extraction checks."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def record():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_sealed_record")


def test_owner_and_key(record):
    code = record.source(record.TX.read_text())
    assert "RECORD_AND_PATH" not in code
    assert "fn pending_sealed_record" not in code
    assert "commit_height: u64," in code
    assert "commit_index: u64," in code
    assert 'SEALED_TRANSACTION_STATE_PREFIX: &str = "sealed_tx_commitment_"' in code
    assert "hex::encode(commitment.as_ref())" in code


@pytest.mark.parametrize("needle", [
    "struct PendingSealedTransactionCommitment {",
    "fn sealed_commitment_state_key(",
    "iroha_core::tx::PendingSealedTransactionCommitment",
])
def test_source_drift(record, needle):
    text = record.TX.read_text()
    with pytest.raises(ValueError):
        record.source(text.replace(needle, "unexpected"))
    with pytest.raises(ValueError):
        record.source(text + text)


def test_missing_libraries(record, tmp_path):
    with pytest.raises(ValueError, match="expected one"):
        record.generate(tmp_path, tmp_path)


@pytest.fixture(scope="module")
def rows(record, tmp_path_factory):
    if not (path := os.environ.get("FASTPQ_REVEAL_DEPS")):
        pytest.skip("set FASTPQ_REVEAL_DEPS to the isolated build's debug/deps")
    return record.generate(Path(path), tmp_path_factory.mktemp("pending"))


def test_compiled_owner(record, rows):
    record.validate(rows)
    items = rows.splitlines()
    assert [len(x.split()[0]) for x in items] == [85] * 3
    assert [len(bytes.fromhex(x.split()[1])) for x in items] == [205, 214, 214]
    with pytest.raises(ValueError, match="incomplete"):
        record.validate(rows + rows)
    with pytest.raises(ValueError, match="incomplete"):
        record.validate("\n".join(items[:2]))


@pytest.mark.parametrize("i", [0, 23, 39, 134, 135])
def test_frame_and_key_drift(record, rows, i):
    lines = rows.splitlines()
    path, text = lines[0].split()
    frame = bytearray.fromhex(text)
    frame[i] ^= 1
    lines[0] = f"{path} {frame.hex()}"
    with pytest.raises(ValueError):
        record.validate("\n".join(lines))


def test_wrong_lookup(record, rows):
    with pytest.raises(ValueError, match="key"):
        record.validate(rows.replace("sealed_tx_commitment_", "sealed_tx_wrong_"))
