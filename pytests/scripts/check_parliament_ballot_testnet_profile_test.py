"""The Taira testnet ballot profile record is reproducible and is the one the release pins."""

from __future__ import annotations

import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check_parliament_ballot_testnet_profile.py"
RECORD = ROOT / "docs" / "validation" / "parliament_ballot_b6" / "taira_testnet_profile.json"
PURPOSE = ROOT / "crates" / "iroha_data_model" / "src" / "governance" / "anonymous_ballot" / "purpose.rs"


def run(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args], capture_output=True, text=True, check=False, cwd=ROOT
    )


def pinned_digest() -> bytes:
    text = PURPOSE.read_text()
    match = re.search(r"pub const TAIRA_TESTNET_BALLOT_PROFILE_V1: \[u8; 32\] = \[(.*?)\];", text, re.S)
    assert match, "TAIRA_TESTNET_BALLOT_PROFILE_V1 is not declared"
    return bytes(int(byte, 16) for byte in re.findall(r"0x([0-9a-f]{2})", match.group(1)))


def test_the_committed_record_is_reproduced_exactly() -> None:
    result = run("--check", str(RECORD))
    assert result.returncode == 0, result.stderr


def test_the_release_pins_the_record_digest() -> None:
    assert hashlib.sha256(RECORD.read_bytes()).digest() == pinned_digest()


def test_the_record_is_testnet_only_and_keeps_every_obligation_open(tmp_path: Path) -> None:
    record = json.loads(RECORD.read_text())
    assert record["profile"] == "taira-testnet-v1"
    assert "fc56984b-2be7-431d-840e-21514d1883f0" in record["scope"], "the profile names Taira's chain"
    assert record["production_qualification"] is False
    assert record["checks_pass"] is True
    assert record["checks"]["strict_ledger_still_unqualified"] is True
    assert record["obligations_match_strict_ledger"] is True
    assert len(record["obligations"]) == 17
    altered = tmp_path / "profile.json"
    altered.write_text(json.dumps({**record, "production_qualification": True}, indent=2) + "\n")
    assert run("--check", str(altered)).returncode != 0, "an altered record must be refused"
