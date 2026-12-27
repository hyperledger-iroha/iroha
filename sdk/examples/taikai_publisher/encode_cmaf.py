#!/usr/bin/env python3
"""Feed a bounded, aligned H.264 ladder to two Taikai ingest watchers."""

from __future__ import annotations

import argparse
import shutil
import subprocess
import tempfile
import time
from decimal import Decimal
from pathlib import Path
from typing import Optional
from urllib.parse import urlsplit

from blake3 import blake3


# Each watcher assigns 2,000,000 microseconds per closed fragment, starting at PTS zero.
SECONDS = 2
FPS = 30
GOP = SECONDS * FPS
RUNGS = (("720p", 1280, 720, 4000), ("480p", 854, 480, 2000))


def ffmpeg_command(executable: str, source: Optional[str], count: int) -> list[str]:
    """Create one shared clock and closed, keyframe-aligned, video-only outputs."""
    if not 1 <= count <= 300:
        raise ValueError("--segments must be between 1 and 300")
    cmd = [executable, "-nostdin", "-hide_banner", "-loglevel", "error"]
    if source is None:
        cmd.extend(["-f", "lavfi", "-i", f"testsrc2=size=1280x720:rate={FPS}"])
    elif "://" in source:
        if urlsplit(source).scheme not in ("srt", "rtmp", "rtmps"):
            raise ValueError("--input must be a file, SRT, RTMP or RTMPS source")
        cmd.extend(["-rw_timeout", "10000000", "-i", source])
    else:
        path = Path(source).resolve(strict=True)
        if not path.is_file():
            raise ValueError("--input must be a regular file")
        cmd.extend(["-protocol_whitelist", "file", "-i", str(path)])

    filters = [f"[0:v:0]fps={FPS},setpts=PTS-STARTPTS,split=2[v0][v1]"]
    for i, (_, width, height, _) in enumerate(RUNGS):
        filters.append(
            f"[v{i}]scale={width}:{height}:force_original_aspect_ratio=decrease:"
            f"force_divisible_by=2,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,"
            f"setsar=1[out{i}]"
        )
    cmd.extend(["-filter_complex", ";".join(filters)])
    for i, (name, _, _, bitrate) in enumerate(RUNGS):
        cmd.extend(["-map", f"[out{i}]", "-r", str(FPS), "-frames:v", str(count * GOP)])
        cmd.extend(["-c:v", "libx264", "-profile:v", "high", "-preset", "veryfast"])
        cmd.extend(["-pix_fmt", "yuv420p", "-b:v", f"{bitrate}k", "-bf", "0"])
        cmd.extend(["-g", str(GOP), "-keyint_min", str(GOP), "-sc_threshold", "0"])
        cmd.extend(["-flags", "+cgop", "-f", "hls", "-hls_time", str(SECONDS)])
        cmd.extend(["-hls_flags", "independent_segments+temp_file", "-hls_list_size", "0"])
        cmd.extend(["-hls_segment_type", "fmp4", "-hls_segment_options", "movflags=+cmaf"])
        cmd.extend(["-hls_fmp4_init_filename", "init.mp4"])
        cmd.extend(["-hls_segment_filename", f"{name}/%012d.m4s", f"{name}/index.m3u8"])
    return cmd


def completed_count(playlist: Path) -> int:
    """Trust only complete entries from the encoder's atomically replaced playlist."""
    try:
        lines = playlist.read_text(encoding="utf-8").splitlines()
    except FileNotFoundError:
        return 0
    count = 0
    duration = None
    for line in lines:
        if line.startswith("#EXTINF:"):
            duration = Decimal(line[8:].split(",", 1)[0])
        elif line and not line.startswith("#"):
            if duration != SECONDS or line != f"{count:012d}.m4s":
                raise ValueError("incomplete or misaligned fragment, stopping before publication")
            count += 1
            duration = None
    return count


def encode(executable: str, source: Optional[str], count: int, root: Path) -> None:
    """Publish closed fragments in lexical order without reusing a previous session."""
    program = shutil.which(executable)
    if program is None:
        raise ValueError("ffmpeg unavailable, supply --ffmpeg PATH")
    command = ffmpeg_command(str(Path(program).resolve()), source, count)
    root.mkdir(parents=True, mode=0o700, exist_ok=False)
    with tempfile.TemporaryDirectory(dir=root) as temp:
        stage = Path(temp)
        for name, _, _, _ in RUNGS:
            (stage / name).mkdir()
            (root / name).mkdir()
        # Keep connection URLs out of logs. FFmpeg receives the source as one argument.
        stderr = subprocess.DEVNULL if source and "://" in source else None
        process = subprocess.Popen(command, cwd=stage, stderr=stderr)
        emitted = 0
        deadline = time.monotonic() + 60 + 3 * count * SECONDS
        try:
            while True:
                result = process.poll()
                complete = min(completed_count(stage / name / "index.m3u8") for name, *_ in RUNGS)
                while emitted < complete:
                    filename = f"{emitted:012d}.m4s"
                    for name, _, _, _ in RUNGS:
                        if emitted == 0:
                            init = (stage / name / "init.mp4").rename(root / name / "init.mp4")
                            digest = blake3(init.read_bytes()).hexdigest()
                            print(f"--init {name}={digest}={init}", flush=True)
                        (stage / name / filename).rename(root / name / filename)
                    emitted += 1
                if result is not None:
                    if result != 0 or emitted != count:
                        raise ValueError(f"encoder stopped after {emitted} of {count} complete pairs")
                    return
                if time.monotonic() > deadline:
                    raise ValueError("encoder timed out waiting for complete segments")
                time.sleep(0.1)
        finally:
            if process.poll() is None:
                process.terminate()
                process.wait()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    inputs = parser.add_mutually_exclusive_group(required=True)
    inputs.add_argument("--input", help="local file, srt://, rtmp:// or rtmps:// source")
    inputs.add_argument("--test-pattern", action="store_true", help="generate a test pattern")
    parser.add_argument("--out-dir", type=Path, required=True, help="new session directory")
    parser.add_argument("--segments", type=int, default=3, help="pairs of two-second segments")
    parser.add_argument("--ffmpeg", default="ffmpeg", help="FFmpeg executable with libx264")
    args = parser.parse_args()
    try:
        encode(args.ffmpeg, args.input, args.segments, args.out_dir)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
