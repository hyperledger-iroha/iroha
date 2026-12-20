"""Smoke tests for the optional FFmpeg to Taikai watcher example."""

import importlib.util
import re
import shutil
import subprocess
from pathlib import Path

import pytest
from blake3 import blake3

SCRIPT = Path(__file__).resolve().parents[2] / "sdk/examples/taikai_publisher/encode_cmaf.py"
SPEC = importlib.util.spec_from_file_location("taikai_encode_cmaf", SCRIPT)
assert SPEC and SPEC.loader
ENCODER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ENCODER)


@pytest.mark.parametrize("source", ["srt://example.invalid:9000", "rtmp://example.invalid/show"])
def test_ladder_has_one_input_and_two_closed_aligned_outputs(source: str) -> None:
    command = ENCODER.ffmpeg_command("ffmpeg", source, 4)
    assert command.count("-i") == 1
    assert command[command.index("-i") + 1] == source
    for flag, value in [
        ("-frames:v", "240"),
        ("-g", "60"),
        ("-r", "30"),
        ("-hls_time", "2"),
        ("-hls_segment_options", "movflags=+cmaf"),
        ("-hls_flags", "independent_segments+temp_file"),
    ]:
        assert [command[i + 1] for i, arg in enumerate(command) if arg == flag] == [value] * 2
    with pytest.raises(ValueError):
        ENCODER.ffmpeg_command("ffmpeg", "https://example.invalid", 2)
    with pytest.raises(ValueError):
        ENCODER.ffmpeg_command("ffmpeg", None, 0)


def test_playlist_rejects_partial_or_reordered_fragment(tmp_path: Path) -> None:
    path = tmp_path / "index.m3u8"
    assert ENCODER.completed_count(path) == 0
    fragment = "#EXTINF:2.000000,\n000000000000.m4s\n"
    path.write_text(fragment)
    assert ENCODER.completed_count(path) == 1
    for extra in ["#EXTINF:0.200000,\n000000000001.m4s", fragment]:
        path.write_text(fragment + extra)
        with pytest.raises(ValueError, match="misaligned"):
            ENCODER.completed_count(path)


def test_real_h264_fragments_decode_with_matching_keyframe_pts(tmp_path: Path, capsys) -> None:
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        pytest.skip("requires FFmpeg with libx264")
    encoders = subprocess.check_output([ffmpeg, "-hide_banner", "-encoders"], text=True)
    if " libx264 " not in encoders:
        pytest.skip("requires FFmpeg with libx264")
    root = tmp_path / "watch"
    ENCODER.encode(ffmpeg, None, 2, root)
    pins = capsys.readouterr().out
    for name, width, height, _ in ENCODER.RUNGS:
        track = root / name
        init = (track / "init.mp4").read_bytes()
        assert b"cmfc" in init
        assert f"--init {name}={blake3(init).hexdigest()}=" in pins
        files = sorted(track.glob("*.m4s"))
        assert [file.name for file in files] == ["000000000000.m4s", "000000000001.m4s"]
        media = tmp_path / f"{name}.mp4"
        media.write_bytes(init + b"".join(file.read_bytes() for file in files))
        decoded = subprocess.run(
            [
                ffmpeg, "-nostdin", "-hide_banner", "-xerror", "-i", str(media),
                "-vf", r"select=eq(pict_type\,I),showinfo", "-f", "null", "-",
            ],
            capture_output=True, text=True, check=True,
        )
        assert f"{width}x{height}" in decoded.stderr
        assert [float(t) for t in re.findall(r"pts_time:([0-9.]+)", decoded.stderr)] == [0, 2]
    with pytest.raises(FileExistsError):
        ENCODER.encode(ffmpeg, str(media), 1, root)
