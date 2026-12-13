"""Controls for binding the daemon's admission history to the signed expectation and hold."""

import importlib
import json
from pathlib import Path

import pytest


@pytest.fixture
def replay(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_daemon_replay")


def fixture_transcript(replay):
    common = {"instance": "i", "height": 3, "block": "b", "process_id": 11}
    source = {"availability_digest": "d", "acquisition": 7}
    events = [dict(common, **source, message=replay.ADMIT, index=i, **{"from": "sender"})
              for i in [2, 0, 1, 4]]
    events.extend([
        dict(common, **source, message=replay.CUSTODY, origin="network_rows",
             payload_hash="p", payload_bytes=100, accepted_rows=4),
        dict(common, message=replay.APPLIED, result="r"),
    ])
    audit = []
    offset = 0
    for event in events:
        raw = json.dumps({"fields": event}, separators=(",", ":"))
        audit.append(f"RS16_DA_AUDIT {offset} {raw}")
        offset += len(raw.encode()) + 1
        if len(audit) == 3:
            boundary = offset
    return "\n".join([
        f"---- {replay.LAST_ROW} stdout ----",
        "RS16_LAST_ROW certified committee=4 height=3 block=b k=4 width=6 stripes=1",
        "RS16_LAST_ROW held height=3 block=b pid=11 acquisition=7 k=4 stripes=1 admitted=3 withheld_index=4",
        "RS16_DA_EXPECTED instance=i height=3 block=b result=r digest=d payload=p bytes=100 pid=11 "
        f"run=2 acquisition=7 k=4 width=6 stripes=1 sender=sender held_log_bytes={boundary} release=4",
        *audit,
        "RS16_LAST_ROW recovered height=3 block=b pid=11 acquisition=7 prefix_rows=3 released_index=4",
        "RS16_TRANSPORT_HOLD_CLEAN_EXITS 6",
        f"    {replay.LAST_ROW}",
        "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 99 filtered out;",
    ])


def test_replay_uses_observed_order_and_hold_byte_boundary(replay):
    assert replay.transcript(fixture_transcript(replay)) == [
        dict(k=4, width=6, stripes=1, held=[2, 0, 1], released=4, accepted=4)
    ]


def test_replay_checks_every_original_committee_transcript(replay, tmp_path, monkeypatch):
    paths = []
    original = fixture_transcript(replay)
    for n in range(4, 32, 3):
        text = original
        if n > 4:
            text = text.replace(replay.LAST_ROW, "rs16_last_row::production_committee_recovers_on_the_last_required_signed_row")
            text = text.replace("committee=4", f"committee={n}").replace("EXITS 6", f"EXITS {n+2}")
        path = tmp_path / f"hold-{n}.log"
        path.write_text(text)
        paths.append(str(path))
    observed = []

    def record(command, **kwargs):
        if command[:2] == ["lake", "env"]:
            source = Path(kwargs["env"]["SUMERAGI_LEAN_DAEMON_ROWS"])
            observed.extend(json.loads(source.read_text()))

    monkeypatch.setattr(replay.subprocess, "run", record)
    monkeypatch.setattr("sys.argv", ["replay", "--transcript", *paths])
    replay.main()
    assert observed == replay.transcript(original) * 10
    for changed in (paths[:-1], paths[::-1], paths[:2] + paths[1:-1]):
        monkeypatch.setattr("sys.argv", ["replay", "--transcript", *changed])
        with pytest.raises(ValueError):
            replay.main()
    assert len(observed) == 10


@pytest.mark.parametrize(("original", "changed"), [
    ('"result":"r"', '"result":"s"'),
    ('"from":"sender"', '"from":"otherx"'),
    ('"process_id":11', '"process_id":12'),
    ('"acquisition":7', '"acquisition":8'),
    ('"availability_digest":"d"', '"availability_digest":"e"'),
    ('"origin":"network_rows"', '"origin":"from_storage"'),
    ('"payload_hash":"p"', '"payload_hash":"q"'),
    ('"index":4', '"index":3'),
    ("RS16_DA_AUDIT 0 ", "RS16_DA_AUDIT 10000 "),
    ("held_log_bytes=", "held_log_bytes=10000 ignored="),
    ("pid=11 acquisition=7 prefix_rows", "pid=12 acquisition=7 prefix_rows"),
    ("1 passed; 0 failed", "0 passed; 0 failed"),
    ("committee=4", "committee=5"),
    ("committee=4", "committee=7"),
    ("CLEAN_EXITS 6", "CLEAN_EXITS 5"),
])
def test_rejects_changed_daemon_event_or_harness_receipt(replay, original, changed):
    body = fixture_transcript(replay)
    assert original in body
    with pytest.raises(ValueError):
        replay.transcript(body.replace(original, changed))


def test_all_archived_blocks_share_their_native_identity(replay):
    measurement = json.loads(replay.MEASUREMENT.read_text())
    assert len(replay.archived(measurement)) == 9
    measurement["eight_block_observer_repair"]["blocks"][1]["observer_log_evidence"]["block"] = "other"
    with pytest.raises(ValueError):
        replay.archived(measurement)
