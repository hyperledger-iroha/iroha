"""Controls for binding the daemon's admission history to the signed expectation and hold."""

import importlib
import json
from pathlib import Path

import pytest


@pytest.fixture
def replay(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_daemon_replay")


def fixture_block(replay, height):
    block = f"b{height}"
    acquisition = height + 4
    target = f"height={height} block={block}"
    common = {"instance": "i", "height": height, "block": block, "process_id": 11}
    source = {"availability_digest": "d", "acquisition": acquisition}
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
    return f"{target} k=4 width=6 stripes=1", [
        f"RS16_LAST_ROW held {target} pid=11 acquisition={acquisition} k=4 stripes=1 admitted=3 withheld_index=4",
        f"RS16_DA_EXPECTED instance=i {target} result=r digest=d payload=p bytes=100 pid=11 "
        f"run=2 acquisition={acquisition} k=4 width=6 stripes=1 sender=sender held_log_bytes={boundary} release=4",
        *audit,
        f"RS16_LAST_ROW recovered {target} pid=11 acquisition={acquisition} prefix_rows=3 released_index=4",
    ]


def fixture_transcript(replay, *, workload=False):
    name = replay.WORKLOAD if workload else replay.LAST_ROW
    blocks = [fixture_block(replay, height) for height in (range(3, 11) if workload else [3])]
    prefix = "RS16_REPAIR_ORIGINAL payload_bytes=100" if workload else "RS16_LAST_ROW certified committee=4"
    return "\n".join([
        "running 1 test",
        f"test {name} ... ok",
        "successes:",
        f"---- {name} stdout ----",
        *(f"{prefix} {original}" for original, _ in blocks),
        *(line for _, observations in blocks for line in observations),
        "RS16_TRANSPORT_HOLD_CLEAN_EXITS 6",
        "successes:",
        f"    {name}",
        "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 99 filtered out; finished in 2.50s",
    ])


def test_replay_uses_observed_order_and_hold_byte_boundary(replay):
    text = fixture_transcript(replay)
    assert replay.transcript(text) == [
        dict(k=4, width=6, stripes=1, held=[2, 0, 1], released=4, accepted=4)
    ]
    split = text.replace("... ok", "... native logger\nok")
    assert replay.transcript(split) == replay.transcript(text)


@pytest.mark.parametrize("terminal", [
    "", "test another ... ok", "test {name} ... ignored", "test {name} ... FAILED",
    "test {name} ... ok\nok", "test {name} ... ok\ntest another ... FAILED",
])
def test_fresh_replay_requires_exactly_one_matching_success(replay, terminal):
    text = fixture_transcript(replay).replace(
        f"test {replay.LAST_ROW} ... ok", terminal.format(name=replay.LAST_ROW)
    )
    with pytest.raises(ValueError):
        replay.transcript(text)


@pytest.mark.parametrize(("marker", "before"), [
    ("RS16_LAST_ROW certified", "---- "),
    ("RS16_LAST_ROW certified", "RS16_DA_EXPECTED"),
    ("RS16_TRANSPORT_HOLD_CLEAN_EXITS", "RS16_LAST_ROW recovered"),
])
def test_fresh_replay_rejects_misplaced_records(replay, marker, before):
    lines = fixture_transcript(replay).splitlines()
    event = next(line for line in lines if line.startswith(marker))
    lines.remove(event)
    lines.insert(next(i for i, line in enumerate(lines) if line.startswith(before)), event)
    with pytest.raises(ValueError):
        replay.transcript("\n".join(lines))


def test_workload_requires_eight_acquisitions_and_both_observer_exits(replay):
    text = fixture_transcript(replay, workload=True)
    assert replay.transcript(text) == replay.transcript(fixture_transcript(replay)) * 8
    with pytest.raises(ValueError):
        replay.transcript(text.replace("EXITS 6", "EXITS 5"))
    with pytest.raises(ValueError):
        replay.transcript(text, committee=4)


@pytest.mark.parametrize("workload", [False, True])
def test_observer_replay_rejects_voter_loss_observations(replay, workload):
    text = fixture_transcript(replay, workload=workload)
    loss = "RS16_VOTER_LOSS_PHASE committee=4 phase=submitted elapsed_ms=1"
    with pytest.raises(ValueError):
        replay.transcript(text.replace("RS16_LAST_ROW held", f"{loss}\nRS16_LAST_ROW held", 1))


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
    ("0 measured", "1 measured"),
    ("running 1 test", "running 2 tests"),
    ("successes:", "failures:"),
    ("successes:\n    rs16", "successes:\n    another\n    rs16"),
    ("RS16_LAST_ROW held", "---- another stdout ----\nRS16_LAST_ROW held"),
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
