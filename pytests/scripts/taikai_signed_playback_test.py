"""Offline HLS checks and the media driver for the four-peer Taikai rehearsal."""

from concurrent.futures import ThreadPoolExecutor, as_completed
from contextlib import ExitStack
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
ENCODER = ROOT / "sdk/examples/taikai_publisher/encode_cmaf.py"
# Independent fixture pins. This opening is synthetic and never sent to a network.
OPENING = "01" * 32
PUBLISHER = "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
LADDER = {"720p": ("1280x720", 4000), "480p": ("854x480", 2000)}
SEGMENTS = 3
NETWORK_SEGMENTS = 6


def _decode(ffmpeg: str, path: Path, segments: int = SEGMENTS) -> dict:
    """Compare decoded pixels by resolution, preserving all presentation timestamps."""
    hashes = subprocess.check_output(
        [
            ffmpeg, "-nostdin", "-v", "error", "-xerror", "-protocol_whitelist", "file",
            "-i", str(path), "-map", "0:v", "-fps_mode", "passthrough", "-f", "framehash", "-",
        ],
        text=True, timeout=90,
    )
    sizes = dict(re.findall(r"^#dimensions (\d+): (\d+x\d+)$", hashes, re.MULTILINE))
    frames = {size: [] for size in sizes.values()}
    assert len(frames) == len(sizes) > 0
    for index in sizes:
        assert f"#tb {index}: 1/30" in hashes.splitlines()
    for line in hashes.splitlines():
        if line.startswith("#"):
            continue
        index, _, pts, duration, _, digest = map(str.strip, line.split(","))
        track = frames[sizes[index]]
        assert int(pts) == len(track) and int(duration) == 1
        track.append(digest)
    assert all(len(track) == segments * 60 for track in frames.values())
    return frames


def _watch(
    iroha: str, root: Path, names: list[str], *, opening: str = OPENING, operators: tuple = (),
) -> list:
    if operators:
        primary, mirror = operators
        publish = ["--publish-da", "--operator-public-key", primary, "--mirror", mirror,
                   "--da-chunk-size", "65536"]
        config, event, stream = root / "client.toml", "demo-event", "demo-stream"
        count, window = NETWORK_SEGMENTS, 2
    else:
        publish = []
        config, event, stream = ROOT / "defaults/client.toml", "smoke", "main"
        count, window = SEGMENTS, SEGMENTS
    # A failed publisher can strand its sibling at a checkpoint. Stop only
    # the children of this fixture and propagate the first failure promptly.
    with ThreadPoolExecutor(max_workers=len(names)) as pool, ExitStack() as cleanup:
        waits = {}
        for name in names:
            size, bitrate = LADDER[name]
            summary = root / f"{name}.ndjson"
            cmd = [
                iroha, "--config", str(config), "app", "taikai", "ingest", "watch",
                "--source-dir", str(root / "source" / name), "--output-root", str(root / name),
                "--summary-out", str(summary), "--da-journal-dir", str(root / "journal"),
                "--event-id", event, "--stream-id", stream, "--rendition-id", name,
                "--track-kind", "video", "--codec", "avc-high", "--resolution", size,
                "--bitrate-kbps", str(bitrate), "--stream-transaction-hash", opening,
                "--checkpoint-segments", str(window), "--checkpoint-renditions", ",".join(LADDER),
                "--max-segments", str(count), *publish,
            ]
            process = cleanup.enter_context(
                subprocess.Popen(cmd, cwd=root, env={"PATH": os.environ["PATH"]})
            )
            cleanup.callback(process.terminate)
            waits[pool.submit(process.wait, timeout=600 if operators else 120)] = cmd
        for task in as_completed(waits):
            if code := task.result():
                raise subprocess.CalledProcessError(code, waits[task])

    rows = []
    for name in names:
        summary = root / f"{name}.ndjson"
        track = [json.loads(line) for line in summary.read_text().splitlines()]
        assert [row["sequence"] for row in track] == list(range(count))
        rows.extend(track)
    for row in rows:
        if operators:
            assert row["status"] == "published" and Path(row["da_receipt"]).is_file()
            replica, = row["da_mirrors"]
            assert replica["operator_public_key"] == mirror.split("=", 1)[0]
            assert Path(replica["da_receipt"]).is_file() and Path(replica["pin_authorization"]).is_file()
        else:
            assert row["status"] == "signed" and row["da_receipt"] is None
        assert row["stream_transaction"] == opening
        assert row["segment_start_pts"] == row["sequence"] * 2_000_000
        assert row["segment_duration"] == 2_000_000
        assert row["chunk_count"] > 1
    return rows


def _segment(row: dict) -> list:
    fields = {key: row[key] for key in ("envelope", "car", "ssm")}
    fields["manifest"] = row["da_manifest"]
    for key in ("backup", "shards"):
        if key in row:
            fields[key] = row[key]
    return ["--segment", ",".join(f"{key}={value}" for key, value in fields.items())]


def _publish_mirrored(root: Path, opening: str, primary: str, mirror: str) -> None:
    """Publish two renditions concurrently under the disposable network's paid opening."""
    iroha = shutil.which("iroha")
    assert iroha and shutil.which("taikai_viewer") and shutil.which("ffmpeg")
    subprocess.run(
        [sys.executable, str(ENCODER), "--test-pattern", "--segments", str(NETWORK_SEGMENTS),
         "--out-dir", str(root / "source")],
        check=True, timeout=120,
    )
    rows = _watch(iroha, root, list(LADDER), opening=opening, operators=(primary, mirror))
    assert sorted(row["da_sequence"] for row in rows) == list(range(12))
    assert sorted(row["da_sequence"] for row in rows if row["trm"]) == [3, 7, 11]
    assert len({row["storage_ticket"] for row in rows}) == 12


def _play_surviving_shards(root: Path, opening: str, publisher: str) -> None:
    """Decode the recovered presentation after all peers have stopped."""
    ffmpeg, viewer = shutil.which("ffmpeg"), shutil.which("taikai_viewer")
    assert ffmpeg and viewer and not (root / "client.toml").exists()
    hls, summary = root / "repaired", root / "repaired.json"
    cmd = [viewer, "--publisher-key", publisher, "--stream-transaction-hash", opening,
           "--hls-out", str(hls), "--summary-out", str(summary)]
    expected = {}
    for name, (size, _) in LADDER.items():
        init = root / "source" / name / "init.mp4"
        cmd.extend(["--init", f"{name}={blake3(init.read_bytes()).hexdigest()}={init}"])
        media = root / f"{name}.mp4"
        fragments = sorted(init.parent.glob("*.m4s"))
        media.write_bytes(init.read_bytes() + b"".join(path.read_bytes() for path in fragments))
        expected[size] = _decode(ffmpeg, media, NETWORK_SEGMENTS)[size]
        for line in (root / f"{name}.ndjson").read_text().splitlines():
            row = json.loads(line)
            shards = root / "inventory" / row["storage_ticket"]
            assert shards.is_dir() and not (shards / "chunk_00001.bin").exists()
            missing = root / f"missing-{row['storage_ticket']}.car"
            assert not missing.exists()
            cmd.extend(_segment(dict(row, car=str(missing), shards=str(shards))))
    subprocess.run(cmd, check=True, timeout=180)
    report = json.loads(summary.read_text())
    assert report["verification"] == "pinned_publisher" and report["timeline_gaps"] == 0
    assert report["repaired_segments"] == len(report["segments"]) == 12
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
    subprocess.run(
        [
            sys.executable, str(ENCODER), "--ffmpeg", ffmpeg, "--test-pattern",
            "--segments", str(SEGMENTS), "--out-dir", str(source),
        ],
        check=True, timeout=120,
    )
    pins = [viewer, "--publisher-key", PUBLISHER, "--stream-transaction-hash", OPENING]
    expected = {}
    rows = []
    for name, (size, _) in LADDER.items():
        init = source / name / "init.mp4"
        pins.extend(["--init", f"{name}={blake3(init.read_bytes()).hexdigest()}={init}"])
        media = root / f"{name}.mp4"
        fragments = sorted(init.parent.glob("*.m4s"))
        media.write_bytes(init.read_bytes() + b"".join(path.read_bytes() for path in fragments))
        expected[size] = _decode(ffmpeg, media)[size]
        rows.extend(_watch(iroha, root, [name]))
    assert [row["da_sequence"] for row in rows] == list(range(len(rows)))
    assert [row["trm"] for row in rows if row["trm"]] == [rows[-1]["trm"]]
    assert Path(rows[-1]["trm"]).stat().st_size > 0
    # The quota uses the entire manifest, including both parity shards.
    for sequence in range(SEGMENTS):
        pair = dict(zip(LADDER, rows[sequence::SEGMENTS]))
        planner = [sys.executable, str(ROOT / "scripts/taikai_capacity.py"), "--duration-secs", "2"]
        for name, row in pair.items():
            planner.extend(["--manifest", f"{name}={row['da_manifest_json']}"])
        plan = json.loads(subprocess.check_output(planner, text=True, timeout=10))
        assert plan["required_peak"]["tickets"] == len(LADDER)
        for name, row in pair.items():
            assert plan["renditions"][name]["chunks"] == row["chunk_count"] + 2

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

    # A missing middle fragment invalidates the archive. A live window can
    # resume only at the next complete common sequence across both tracks.
    gap = rows[:1] + rows[2:]
    reject(gap, "presentation gap")
    live = root / "live"
    subprocess.run(
        pins + ["--hls-out", str(live), "--live-window", "3"] + segments(gap),
        check=True, capture_output=True, timeout=90,
    )
    lists = list(live.glob("track-*.m3u8"))
    assert len(lists) == len(LADDER)
    for playlist in lists:
        text = playlist.read_text()
        assert "#EXT-X-MEDIA-SEQUENCE:2\n#EXT-X-DISCONTINUITY\n" in text
        assert text.count("#EXTINF:") == 1 and "#EXT-X-ENDLIST" not in text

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
    assert report["timeline_gaps"] == 0 and report["repaired_segments"] == 3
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
    action = {"publish": _publish_mirrored, "playback": _play_surviving_shards}[phase]
    action(Path(directory).resolve(), transaction, *keys)
