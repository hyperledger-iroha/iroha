"""Keep the vendored Makoto relay records equal to the observer's copies in iroha-makoto."""

from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
VENDORED = ROOT / "crates/iroha_core/tests/fixtures/makoto_peer_relay"
SIBLING = ROOT.parent / "iroha-makoto/bins/iroha3_peer/tests/fixtures"
RECORDS = ("relay_row_request.bin", "relay_request.bin", "relay_response.bin")


def test_vendored_relay_records_match_iroha_makoto():
    if not SIBLING.is_dir():
        pytest.skip(f"no sibling iroha-makoto checkout at {SIBLING}; vendored relay records not cross-checked")
    for name in RECORDS:
        assert (VENDORED / name).read_bytes() == (SIBLING / name).read_bytes(), f"{name} differs from {SIBLING}"


def test_absent_sibling_skips_instead_of_failing(monkeypatch, tmp_path):
    monkeypatch.setitem(globals(), "SIBLING", tmp_path / "iroha-makoto/bins/iroha3_peer/tests/fixtures")
    with pytest.raises(pytest.skip.Exception, match="no sibling iroha-makoto checkout"):
        test_vendored_relay_records_match_iroha_makoto()


def test_a_changed_sibling_record_is_reported(monkeypatch, tmp_path):
    for name in RECORDS:
        (tmp_path / name).write_bytes((VENDORED / name).read_bytes())
    changed = bytearray((tmp_path / RECORDS[1]).read_bytes())
    changed[-1] ^= 1
    (tmp_path / RECORDS[1]).write_bytes(changed)
    monkeypatch.setitem(globals(), "SIBLING", tmp_path)
    with pytest.raises(AssertionError, match=RECORDS[1]):
        test_vendored_relay_records_match_iroha_makoto()
