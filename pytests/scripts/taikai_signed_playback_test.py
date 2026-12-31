"""Offline HLS checks and the media driver for the four-peer Taikai rehearsal."""

import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

import pytest
from blake3 import blake3


ROOT = Path(__file__).resolve().parents[2]
EXAMPLE = ROOT / "sdk/examples/taikai_publisher"
SPEC = importlib.util.spec_from_file_location("taikai_encode_cmaf", EXAMPLE / "encode_cmaf.py")
assert SPEC and SPEC.loader
ENCODER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ENCODER)
# Independent fixture pins. This opening is synthetic and never sent to a network.
OPENING = "01" * 32
PUBLISHER = "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
TRACKS = ENCODER.renditions()
SEGMENTS = 3
NETWORK_SEGMENTS = 6


def _decode(ffmpeg: str, path: Path, segments: int = SEGMENTS) -> dict:
    """Hash every decoded picture and sound frame, checking all presentation timestamps."""
    hashes = subprocess.check_output(
        [
            ffmpeg, "-nostdin", "-v", "error", "-xerror", "-protocol_whitelist", "file",
            "-i", str(path), "-map", "0", "-fps_mode", "passthrough", "-f", "framehash", "-",
        ],
        text=True, timeout=max(180, 3 * segments),
    ).splitlines()
    # A track is named by its picture size. The only other one is sound.
    names = {}
    for line in hashes:
        if match := re.match(r"#(dimensions|sample_rate) (\d+): (.+)$", line):
            names[match[2]] = match[3] if match[1] == "dimensions" else "sound"
    frames = {name: [] for name in names.values()}
    assert len(frames) == len(names) > 0
    for index, name in names.items():
        assert f"#tb {index}: {'1/48000' if name == 'sound' else '1/30'}" in hashes
    for line in hashes:
        if line.startswith("#"):
            continue
        index, _, pts, duration, _, digest = map(str.strip, line.split(","))
        track = frames[names[index]]
        step = 1024 if names[index] == "sound" else 1
        assert int(pts) == len(track) * step and int(duration) == step
        track.append(digest)
    for name, track in frames.items():
        assert len(track) == segments * (75 if name == "sound" else 48)
    return frames


def _reference(ffmpeg: str, root: Path, source: Path, segments: int) -> dict:
    """Decode the encoder's own output for comparison."""
    expected = {}
    for name in TRACKS:
        media = root / f"{name}.mp4"
        files = [source / name / "init.mp4", *sorted((source / name).glob("*.m4s"))]
        media.write_bytes(b"".join(path.read_bytes() for path in files))
        expected.update(_decode(ffmpeg, media, segments))
    assert len(expected) == len(TRACKS)
    return expected


def _rows(root: Path, names: list, count: int, opening: str) -> list:
    """Read and check the watcher summaries."""
    rows = []
    for name in names:
        track = [json.loads(line) for line in (root / f"{name}.ndjson").read_text().splitlines()]
        assert [row["sequence"] for row in track] == list(range(count))
        rows.extend(track)
    for row in rows:
        assert row["stream_transaction"] == opening
        assert row["segment_start_pts"] == row["sequence"] * ENCODER.SEGMENT_US
        assert row["segment_duration"] == ENCODER.SEGMENT_US
    return rows


def _sign_offline(iroha: str, root: Path, source: Path, name: str) -> list:
    """Sign one rendition without any network."""
    subprocess.run(
        [
            iroha, "--config", str(ROOT / "defaults/client.toml"), "app", "taikai", "ingest",
            "watch", *ENCODER.watch_args(name, source), "--output-root", str(root / name),
            "--summary-out", str(root / f"{name}.ndjson"),
            "--da-journal-dir", str(root / "journal"), "--event-id", "smoke",
            "--stream-id", "main", "--stream-transaction-hash", OPENING,
            "--checkpoint-segments", str(SEGMENTS), "--checkpoint-renditions", ",".join(TRACKS),
            "--max-segments", str(SEGMENTS),
        ],
        cwd=root, env={"PATH": os.environ["PATH"]}, check=True, timeout=120,
    )
    rows = _rows(root, [name], SEGMENTS, OPENING)
    assert all(row["status"] == "signed" and row["operators"] == [] for row in rows)
    return rows


def _segment(row: dict) -> list:
    fields = {key: row[key] for key in ("envelope", "car", "ssm")}
    fields["manifest"] = row["da_manifest"]
    for key in ("backup", "shards"):
        if key in row:
            fields[key] = row[key]
    return ["--segment", ",".join(f"{key}={value}" for key, value in fields.items())]


def _publish_mirrored(root: Path, opening: str, primary: str, mirror: str) -> None:
    """Publish all renditions under the disposable network's paid opening."""
    assert shutil.which("iroha") and shutil.which("taikai_viewer") and shutil.which("ffmpeg")
    subprocess.run(
        [
            sys.executable, str(EXAMPLE / "go_live.py"), "--config", str(root / "client.toml"),
            "--event-id", "demo-event", "--stream-id", "demo-stream",
            "--stream-transaction-hash", opening, "--operator-public-key", primary,
            "--mirror", mirror, "--checkpoint-segments", "2", "--out-dir", str(root),
            "--test-pattern", "--segments", str(NETWORK_SEGMENTS), "--", "--da-chunk-size", "65536",
        ],
        cwd=root, check=True, timeout=600,
    )
    rows = _rows(root, TRACKS, NETWORK_SEGMENTS, opening)
    for row in rows:
        assert row["status"] == "published" and row["operators_expected"] == 2
        keys = [entry["operator_public_key"] for entry in row["operators"]]
        assert keys == [primary, mirror.split("=", 1)[0]]
        assert [entry["primary"] for entry in row["operators"]] == [True, False]
        for entry in row["operators"]:
            assert Path(entry["da_receipt"]).is_file()
            assert Path(entry["pin_authorization"]).is_file()
    assert sorted(row["da_sequence"] for row in rows) == list(range(18))
    assert sorted(row["da_sequence"] for row in rows if row["trm"]) == [5, 11, 17]
    assert len({row["storage_ticket"] for row in rows}) == 18


def _source(root: Path) -> Path:
    (source,) = (root / "source").iterdir()
    return source


def _play_from_operators(root: Path, opening: str, publisher: str, *operators: str) -> None:
    """Record and follow the stream over HTTP. Only the two pins and the URLs are given."""
    ffmpeg, viewer = shutil.which("ffmpeg"), shutil.which("taikai_viewer")
    assert ffmpeg and viewer
    expected = _reference(ffmpeg, root, _source(root), NETWORK_SEGMENTS)
    pins = [viewer, "--publisher-key", publisher, "--stream-transaction-hash", opening]
    for operator in operators:
        pins.extend(["--operator", operator])
    for mode, extra in {
        "recorded": ["--recording"],
        "followed": ["--live-window", str(NETWORK_SEGMENTS), "--exit-after-idle", "5"],
    }.items():
        hls, summary = root / mode, root / f"{mode}.json"
        subprocess.run(
            pins + extra + ["--hls-out", str(hls), "--summary-out", str(summary)],
            check=True, timeout=180,
        )
        report = json.loads(summary.read_text())
        assert report["verification"] == "pinned_publisher" and report["gaps"] == 0
        assert report["slots"] == NETWORK_SEGMENTS and report["fragments"] == 18
        # One operator is down, so all shards came from the other one.
        assert len(report["operators"]) == 1
        master = (hls / "master.m3u8").read_text()
        assert master.count('CODECS="avc1.') == 2 and "mp4a.40.2" in master
        assert _decode(ffmpeg, hls / "master.m3u8", NETWORK_SEGMENTS) == expected


def _play_surviving_shards(root: Path, opening: str, publisher: str) -> None:
    """Decode the recovered presentation after all peers have stopped."""
    ffmpeg, viewer = shutil.which("ffmpeg"), shutil.which("taikai_viewer")
    assert ffmpeg and viewer and not (root / "client.toml").exists()
    hls, summary = root / "repaired", root / "repaired.json"
    expected = _reference(ffmpeg, root, _source(root), NETWORK_SEGMENTS)
    cmd = [viewer, "--publisher-key", publisher, "--stream-transaction-hash", opening,
           "--hls-out", str(hls), "--summary-out", str(summary)]
    for name in TRACKS:
        for line in (root / f"{name}.ndjson").read_text().splitlines():
            row = json.loads(line)
            shards = root / "inventory" / row["storage_ticket"]
            chunks = json.loads(Path(row["da_manifest_json"]).read_text())["chunks"]
            # One data shard was withheld. Recovery then reads one parity shard and no more.
            names = {path.name for path in shards.glob("chunk_*.bin")}
            parity = {f"chunk_{chunk['index']:05}.bin" for chunk in chunks if chunk["parity"]}
            assert len(names & parity) == 1 and len(names - parity) == len(chunks) - len(parity) - 1
            missing = root / f"missing-{row['storage_ticket']}.car"
            assert not missing.exists()
            cmd.extend(_segment(dict(row, car=str(missing), shards=str(shards))))
    subprocess.run(cmd, check=True, timeout=180)
    report = json.loads(summary.read_text())
    assert report["verification"] == "pinned_publisher"
    assert report["repaired_segments"] == len(report["segments"]) == 18
    assert all(row["car_path"] is None and row["parity_shards_read"] > 0 for row in report["segments"])
    assert _decode(ffmpeg, hls / "master.m3u8", NETWORK_SEGMENTS) == expected


def test_signed_playback_rejects_tampering_and_recovers_lost_media(tmp_path: Path) -> None:
    ffmpeg, iroha, viewer = map(shutil.which, ("ffmpeg", "iroha", "taikai_viewer"))
    if not (ffmpeg and iroha and viewer):
        pytest.skip("requires ffmpeg, iroha and taikai_viewer on PATH")
    if " libx264 " not in subprocess.check_output([ffmpeg, "-hide_banner", "-encoders"], text=True):
        pytest.skip("requires FFmpeg with libx264")

    root = tmp_path.resolve()
    source = root / "source"
    ENCODER.encode(ffmpeg, None, SEGMENTS, source)
    pins = [viewer, "--publisher-key", PUBLISHER, "--stream-transaction-hash", OPENING]
    expected = _reference(ffmpeg, root, source, SEGMENTS)
    rows = [row for name in TRACKS for row in _sign_offline(iroha, root, source, name)]
    assert [row["da_sequence"] for row in rows] == list(range(len(rows)))
    assert [row["trm"] for row in rows if row["trm"]] == [rows[-1]["trm"]]
    assert Path(rows[-1]["trm"]).stat().st_size > 0
    planner = [sys.executable, str(ROOT / "scripts/taikai_capacity.py")]
    for name, row in zip(TRACKS, rows[::SEGMENTS]):
        planner.extend(["--manifest", f"{name}={row['da_manifest_json']}"])
    plan = json.loads(subprocess.check_output(planner, text=True, timeout=10))
    assert plan["fits"] and plan["renditions"].keys() == set(TRACKS)

    hls = root / "archive"
    summary = root / "verified.json"
    archive = pins + ["--hls-out", str(hls), "--summary-out", str(summary)]

    def segments(entries: list) -> list:
        return [arg for entry in entries for arg in _segment(entry)]

    def reject(entries: list, reason: str) -> None:
        result = subprocess.run(archive + segments(entries), text=True, capture_output=True, timeout=90)
        assert result.returncode == 1 and reason in result.stderr, result.stderr
        assert not summary.exists() and not list(hls.glob("*"))

    # A late authentication failure must discard previously staged fragments.
    manifest = Path(rows[-1]["da_manifest"])
    original = manifest.read_bytes()
    manifest.write_bytes(original[:-1] + bytes([original[-1] ^ 1]))
    reject(rows, "does not match the publisher signature")
    manifest.write_bytes(original)
    # A valid publisher signature over another fragment cannot be replayed.
    swapped = dict(rows[-1], ssm=rows[-2]["ssm"])
    reject(rows[:-1] + [swapped], "does not match the publisher signature")

    # A missing middle fragment invalidates the recording. The signed initializer
    # is part of each envelope, and an operator may still pin it separately.
    reject(rows[:1] + rows[2:], "presentation gap")
    init = source / "720p/init.mp4"
    other = source / "480p/init.mp4"
    archive.extend(["--init", f"720p={blake3(other.read_bytes()).hexdigest()}={other}"])
    reject(rows, "differs from its --init pin")
    archive[-1] = f"720p={blake3(init.read_bytes()).hexdigest()}={init}"

    # Losing the last CAR cannot be repaired with a valid, different CAR.
    lost = Path(rows[-1]["car"])
    backup = lost.rename(root / "last.car")
    rows[-1]["backup"] = rows[-2]["car"]
    reject(rows, "CAR digest mismatch")
    rows[-1]["backup"] = str(backup)
    damaged = Path(rows[0]["car"])
    rows[0]["backup"] = str(damaged.rename(root / "first.car"))
    damaged.write_bytes(b"truncated")

    # A source-only copy can supply a third segment even if neither CAR is
    # available. Use the real encoder boundaries and the signed DA layout.
    row = rows[1]
    shards = root / "shards"
    shards.mkdir(mode=0o700)
    row["shards"] = str(shards)
    missing = Path(row["car"])
    missing.unlink()
    marker = shards / "manifest.blake3"
    marker.write_bytes(bytes(32))
    marker.chmod(0o600)
    reject(rows, "shard directory does not match")
    marker.write_bytes(blake3(Path(row["da_manifest"]).read_bytes()).digest())
    payload = Path(row["payload"]).read_bytes()
    inventory = json.loads(Path(row["da_manifest_json"]).read_text())
    for chunk in inventory["chunks"]:
        if chunk["parity"]:
            continue
        path = shards / f"chunk_{chunk['index']:05}.bin"
        start = chunk["offset"]
        path.write_bytes(payload[start:start + chunk["length"]])
        path.chmod(0o600)
    subprocess.run(archive + segments(rows), check=True, capture_output=True, timeout=90)
    report = json.loads(summary.read_text())
    assert report["verification"] == "pinned_publisher"
    assert report["repaired_segments"] == 3
    assert len(report["segments"]) == len(rows)
    assert [s["car_path"] for s in report["segments"] if s["repaired"]] == [
        rows[0]["backup"], None, rows[-1]["backup"],
    ]
    recovered = report["segments"][1]
    assert recovered["shards_path"] == str(shards)
    assert recovered["parity_shards_read"] == 0
    assert not missing.exists() and damaged.read_bytes() == b"truncated"
    assert _decode(ffmpeg, hls / "master.m3u8") == expected


if __name__ == "__main__":
    # The Rust integration test owns the peers, payment, credentials and teardown.
    phase, directory, transaction, *keys = sys.argv[1:]
    action = {
        "publish": _publish_mirrored,
        "remote": _play_from_operators,
        "playback": _play_surviving_shards,
    }[phase]
    action(Path(directory).resolve(), transaction, *keys)
