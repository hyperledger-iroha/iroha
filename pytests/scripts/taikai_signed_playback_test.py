"""Offline Taikai publication, repair and HLS decoding with the real CLI tools."""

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


def _decode(ffmpeg: str, path: Path) -> dict:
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
    assert all(len(track) == SEGMENTS * 60 for track in frames.values())
    return frames


def _watch(iroha: str, root: Path, name: str) -> list:
    size, bitrate = LADDER[name]
    summary = root / f"{name}.ndjson"
    subprocess.run(
        [
            iroha, "--config", str(ROOT / "defaults/client.toml"), "app", "taikai", "ingest", "watch",
            "--source-dir", str(root / "source" / name), "--output-root", str(root / name),
            "--summary-out", str(summary), "--da-journal-dir", str(root / "journal"),
            "--event-id", "smoke", "--stream-id", "main", "--rendition-id", name,
            "--track-kind", "video", "--codec", "avc-high", "--resolution", size,
            "--bitrate-kbps", str(bitrate), "--stream-transaction-hash", OPENING,
            "--checkpoint-segments", str(SEGMENTS), "--checkpoint-renditions", ",".join(LADDER),
            "--max-segments", str(SEGMENTS),
        ],
        # Isolate fixture signing from account or Torii environment overrides.
        cwd=root, env={"PATH": os.environ["PATH"]}, check=True, timeout=120,
    )
    rows = [json.loads(line) for line in summary.read_text().splitlines()]
    assert [row["sequence"] for row in rows] == list(range(SEGMENTS))
    for row in rows:
        assert row["status"] == "signed" and row["da_receipt"] is None
        assert row["stream_transaction"] == OPENING
        assert row["segment_start_pts"] == row["sequence"] * 2_000_000
        assert row["segment_duration"] == 2_000_000
        assert row["chunk_count"] > 1
    return rows


def _segment(row: dict) -> list:
    fields = {key: row[key] for key in ("envelope", "car", "ssm")}
    fields["manifest"] = row["da_manifest"]
    if "backup" in row:
        fields["backup"] = row["backup"]
    return ["--segment", ",".join(f"{key}={value}" for key, value in fields.items())]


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
        rows.extend(_watch(iroha, root, name))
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
    subprocess.run(archive + segments(rows), check=True, capture_output=True, timeout=90)
    report = json.loads(summary.read_text())
    assert report["verification"] == "pinned_publisher"
    assert report["timeline_gaps"] == 0 and report["repaired_segments"] == 2
    assert len(report["segments"]) == len(rows)
    assert [s["car_path"] for s in report["segments"] if s["repaired"]] == [
        rows[0]["backup"], rows[-1]["backup"],
    ]
    assert _decode(ffmpeg, hls / "master.m3u8") == expected
