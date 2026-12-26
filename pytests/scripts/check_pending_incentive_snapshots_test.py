"""Snapshot spool audit: the reason comes from the snapshot metadata, not from key names."""

import json
import subprocess
import time
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / "check_pending_incentive_snapshots.sh"
RELAY = "ab" * 32


def write_snapshot(spool: Path, stamp: int, reason: str, epoch: int = 5) -> None:
    # The runtime always stores all three keys. Only `snapshot_reason` tells the kinds apart.
    payload = (
        b"NRT0\x00measurement_count\x001\x00snapshot\x00true\x00snapshot_reason\x00\""
        + reason.encode()
        + b'"\x00'
    )
    (spool / f"relay-{RELAY}-epoch-{epoch}-{stamp}.to").write_bytes(payload)


def audit(spool: Path) -> tuple[int, dict]:
    result = subprocess.run(
        ["bash", str(SCRIPT), "--dir", str(spool)],
        check=False,
        capture_output=True,
        text=True,
    )
    return result.returncode, json.loads(result.stdout)


def test_complete_epoch_passes(tmp_path: Path) -> None:
    write_snapshot(tmp_path, 1, "uptime")
    write_snapshot(tmp_path, 2, "measurement")
    code, report = audit(tmp_path)
    assert report["relays"][RELAY]["5"] == ["measurement", "uptime"]
    assert report["missing"] == report["unmeasured"] == report["unknown"] == []
    assert code == 0


def test_epoch_without_a_measurement_is_listed_and_passes(tmp_path: Path) -> None:
    write_snapshot(tmp_path, 1, "uptime")
    code, report = audit(tmp_path)
    assert report["unmeasured"] == [{"relay": RELAY, "epoch": 5}]
    assert report["missing"] == []
    assert code == 0


def test_closed_epoch_without_uptime_fails(tmp_path: Path) -> None:
    write_snapshot(tmp_path, 1, "measurement")
    code, report = audit(tmp_path)
    assert report["missing"] == [{"relay": RELAY, "epoch": 5, "expected": "uptime"}]
    assert code == 2


def test_running_epoch_is_not_reported(tmp_path: Path) -> None:
    running = int(time.time()) // 3600
    write_snapshot(tmp_path, 1, "measurement", epoch=running)
    # A verifier may measure the next epoch when its clock runs ahead.
    write_snapshot(tmp_path, 2, "measurement", epoch=running + 1)
    code, report = audit(tmp_path)
    assert sorted(report["relays"][RELAY]) == [str(running), str(running + 1)]
    assert report["missing"] == report["unmeasured"] == []
    assert code == 0


def test_unreadable_reason_is_not_guessed(tmp_path: Path) -> None:
    for epoch in (5, int(time.time()) // 3600):
        (tmp_path / str(epoch)).mkdir()
        write_snapshot(tmp_path / str(epoch), 1, "other", epoch=epoch)
        code, report = audit(tmp_path / str(epoch))
        assert report["relays"][RELAY][str(epoch)] == ["unknown"]
        assert report["unknown"] == [{"relay": RELAY, "epoch": epoch}]
        assert code == 2
