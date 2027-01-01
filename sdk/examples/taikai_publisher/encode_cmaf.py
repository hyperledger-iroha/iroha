#!/usr/bin/env python3
"""Encode an aligned CMAF ladder with audio for the Taikai ingest watchers."""

from __future__ import annotations

import argparse
import fcntl
import os
import shutil
import signal
import subprocess
import tempfile
import time
from decimal import Decimal
from pathlib import Path
from typing import Callable, Optional
from urllib.parse import urlsplit


# 48 video frames at 30 fps last exactly as long as 75 AAC frames at 48 kHz, so all
# tracks share every fragment boundary. Two seconds would not be a whole number of
# AAC frames.
FPS = 30
GOP = 48
SAMPLE_RATE = 48_000
AAC_FRAME = 1024
SEGMENT_US = 1_600_000
SECONDS = Decimal(SEGMENT_US) / 1_000_000
# Width, height and kilobits per second.
VIDEO = {"720p": (1280, 720, 4000), "480p": (854, 480, 2000)}
AUDIO = {"audio": 128}
# FFmpeg works in this directory of a run. Whole fragments leave it by renaming.
STAGE = "encoding"
# Playlist entries kept by FFmpeg. Published fragments are renamed away long before.
LISTED = 32
# FFmpeg inherits a lock on this file in STAGE, which holds its process ID.
ENCODER = "ffmpeg"


def renditions(audio: bool = True) -> list[str]:
    return [*VIDEO, *(AUDIO if audio else ())]


def watch_args(name: str, root: Path) -> list[str]:
    """Arguments that describe one rendition to `iroha app taikai ingest watch`."""
    args = ["--rendition-id", name, "--source-dir", str(root / name),
            "--init-segment", str(root / name / "init.mp4"),
            "--segment-duration", str(SEGMENT_US)]
    if name in VIDEO:
        width, height, bitrate = VIDEO[name]
        return args + ["--track-kind", "video", "--codec", "avc-high",
                       "--resolution", f"{width}x{height}", "--bitrate-kbps", str(bitrate)]
    return args + ["--track-kind", "audio", "--codec", "aac-lc", "--audio-layout", "stereo",
                   "--bitrate-kbps", str(AUDIO[name])]


def ffmpeg_command(
    executable: str, source: Optional[str], count: Optional[int], *,
    audio: bool = True, live: bool = False, listen: bool = False, first: int = 0,
) -> list[str]:
    """Create one shared clock and closed outputs that start with a keyframe."""
    if count is not None and count < 1:
        raise ValueError("--segments must be positive")
    if source is None and count is None and not live:
        raise ValueError("an endless test pattern needs --live")
    cmd = [executable, "-nostdin", "-hide_banner", "-loglevel", "error"]
    if source is None:
        pattern = f"testsrc2=size=1280x720:rate={FPS}[out0]"
        if audio:
            pattern += (f";sine=frequency=440:beep_factor=4:sample_rate={SAMPLE_RATE},"
                        "aformat=channel_layouts=stereo[out1]")
        cmd.extend([*(["-re"] if live else []), "-f", "lavfi", "-i", pattern])
    elif "://" in source:
        if urlsplit(source).scheme not in ("srt", "rtmp", "rtmps"):
            raise ValueError("--input must be a file, SRT, RTMP or RTMPS source")
        if listen and not source.startswith("rtmp://"):
            raise ValueError("--listen needs an rtmp:// address of this computer")
        cmd.extend([*(["-listen", "1"] if listen else []),
                    "-rw_timeout", "10000000", "-i", source])
    else:
        path = Path(source).resolve(strict=True)
        if not path.is_file():
            raise ValueError("--input must be a regular file")
        cmd.extend([*(["-re"] if live else []), "-protocol_whitelist", "file", "-i", str(path)])

    # Both chains start at zero and fill timestamp gaps, so a source that loses packets
    # cannot shift one track against the other.
    outputs = "".join(f"[v{i}]" for i in range(len(VIDEO)))
    filters = [f"[0:v:0]fps={FPS}:start_time=0,split={len(VIDEO)}{outputs}"]
    for i, (width, height, _) in enumerate(VIDEO.values()):
        filters.append(
            f"[v{i}]scale={width}:{height}:force_original_aspect_ratio=decrease:"
            f"force_divisible_by=2,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,"
            f"setsar=1[out{i}]"
        )
    if audio:
        # The AAC encoder adds one frame of silence in front. Without the trim the sound
        # would play 21 ms late.
        filters.append(f"[0:a:0]aresample={SAMPLE_RATE}:async=1:first_pts=0,"
                       f"atrim=start_sample={AAC_FRAME},asetpts=PTS-STARTPTS,"
                       "aformat=channel_layouts=stereo[sound]")
    cmd.extend(["-filter_complex", ";".join(filters)])
    limit = [] if count is None else ["-t", str(count * SECONDS)]
    for i, (name, (_, _, bitrate)) in enumerate(VIDEO.items()):
        cmd.extend(["-map", f"[out{i}]", "-r", str(FPS), *limit])
        cmd.extend(["-c:v", "libx264", "-profile:v", "high", "-preset", "veryfast"])
        cmd.extend(["-pix_fmt", "yuv420p", "-bf", "0", "-b:v", f"{bitrate}k"])
        cmd.extend(["-maxrate", f"{bitrate}k", "-bufsize", f"{2 * bitrate}k"])
        cmd.extend(["-g", str(GOP), "-keyint_min", str(GOP), "-sc_threshold", "0"])
        cmd.extend(["-flags", "+cgop", *_hls(name, first)])
    if audio:
        for name, bitrate in AUDIO.items():
            cmd.extend(["-map", "[sound]", *limit, "-c:a", "aac", "-b:a", f"{bitrate}k"])
            cmd.extend(_hls(name, first))
    return cmd


def _hls(name: str, first: int) -> list[str]:
    return ["-f", "hls", "-start_number", str(first),
            "-hls_time", str(SECONDS), "-hls_list_size", str(LISTED),
            "-hls_flags", "independent_segments+temp_file",
            "-hls_segment_type", "fmp4", "-hls_segment_options", "movflags=+cmaf",
            "-hls_fmp4_init_filename", "init.mp4",
            "-hls_segment_filename", f"{name}/%012d.m4s", f"{name}/index.m3u8"]


def completed_count(playlist: Path, strict: bool = True) -> int:
    """Count the whole fragments in the encoder's atomically replaced playlist.

    Only the end of the source may leave a shorter one, which is not counted. Any other
    wrong fragment is an error, or ends the count if this is not `strict`.
    """
    try:
        lines = playlist.read_text(encoding="utf-8").splitlines()
    except FileNotFoundError:
        return 0
    count = 0
    duration = None
    ended = lines[-1:] == ["#EXT-X-ENDLIST"]
    for index, line in enumerate(lines):
        if line.startswith("#EXT-X-MEDIA-SEQUENCE:"):
            count = int(line.split(":", 1)[1])
        elif line.startswith("#EXTINF:"):
            duration = Decimal(line[8:].split(",", 1)[0])
        elif line and not line.startswith("#"):
            if ended and index == len(lines) - 2 and duration and duration < SECONDS:
                break
            if duration != SECONDS or line != f"{count:012d}.m4s":
                if not strict:
                    break
                raise ValueError(
                    f"{playlist.parent.name} fragment {count} lasts {duration} s instead of "
                    f"{SECONDS} s, stopping before publication"
                )
            count += 1
            duration = None
    return count


def redact(text: str, source: Optional[str]) -> str:
    """Remove a connection URL and the stream key in it from FFmpeg's messages."""
    if source and "://" in source:
        url = urlsplit(source)
        for secret in (source, url.query, url.path.rpartition("/")[2]):
            if secret:
                text = text.replace(secret, "<input>")
    return text


def sync(path: Path) -> None:
    """Make a finished file survive a power failure."""
    with path.open("rb+") as file:
        # On macOS fsync alone leaves the data in the cache of the drive.
        if hasattr(fcntl, "F_FULLFSYNC"):
            fcntl.fcntl(file, fcntl.F_FULLFSYNC)
        else:
            os.fsync(file.fileno())


def is_whole(fragment: Path) -> bool:
    """Whether the file ends where its last MP4 box ends. A power failure can cut it short."""
    kinds = []
    try:
        with fragment.open("rb") as file:
            size = os.fstat(file.fileno()).st_size
            position = 0
            while position < size:
                file.seek(position)
                header = file.read(16)
                length = int.from_bytes(header[:4], "big")
                if length == 1:
                    length = int.from_bytes(header[8:], "big")
                if length < 8:
                    return False
                kinds.append(header[4:8])
                position += length
    except FileNotFoundError:
        return False
    return position == size and b"moof" in kinds and kinds[-1] == b"mdat"


def move_fragment(stage: Path, root: Path, names: list[str], number: int) -> None:
    """Hand one whole fragment of every track to the watchers, even if this is interrupted."""
    filename = f"{number:012d}.m4s"
    # The initialization segment leaves together with the first fragment.
    files = [Path(name, file) for name in names for file in ("init.mp4", filename)
             if file == filename or (stage / name / file).exists()]
    for file in files:
        sync(stage / file)
    (stage / "next").write_text(filename)
    sync(stage / "next")
    (stage / "next").rename(stage / "current")
    for file in files:
        (stage / file).rename(root / file)


def end_encoder(stage: Path) -> None:
    """End an FFmpeg that outlived this script. It would go on writing and keep its port."""
    try:
        lock = (stage / ENCODER).open()
    except FileNotFoundError:
        return
    with lock:
        # Nobody else has this lock, so while it is taken the number belongs to that FFmpeg.
        process = lock.read()
        for ending in (signal.SIGTERM, signal.SIGKILL):
            for attempt in range(100):
                try:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    return
                except BlockingIOError:
                    if attempt == 0 and process:
                        try:
                            os.kill(int(process), ending)
                        except ProcessLookupError:
                            pass
                time.sleep(0.1)
    raise ValueError(f"end FFmpeg {process or '(unknown process)'}, which still uses {stage}")


def noted_number(path: Path) -> Optional[int]:
    """The fragment number in a note, or None if the note is missing or incomplete."""
    try:
        return int(path.read_text())
    except (FileNotFoundError, ValueError):
        return None


def finish(root: Path, first: int, audio: bool = True) -> int:
    """End an encoder run, even one that was killed. Returns the next free fragment number.

    Whole fragments that nobody took from FFmpeg are kept. Tracks stay aligned because all
    of them have the same number of fragments. A fragment that only some tracks received is
    therefore completed for the others.
    """
    following = noted_number(root / "end")
    if following is not None:
        return following
    stage = root / STAGE
    current = stage / "current"
    note = root / "end.new"
    names = renditions(audio)
    end_encoder(stage)
    used = [int(path.stem) + 1 for path in root.glob("*/*.m4s")]
    noted = noted_number(note)
    following = max([first, noted or first, *used])
    if current.exists():
        filename = current.read_text()
        for name in names:
            for staged in (stage / name / "init.mp4", stage / name / filename):
                if staged.exists():
                    staged.rename(root / name / staged.name)
        following = int(filename.removesuffix(".m4s")) + 1
    if noted is None:
        try:
            closed = min(
                completed_count(stage / name / "index.m3u8", strict=False) for name in names
            )
        except (ArithmeticError, ValueError):
            closed = following  # A power failure can damage the playlists.
        while following < closed and all(
            is_whole(stage / name / f"{following:012d}.m4s") for name in names
        ):
            move_fragment(stage, root, names, following)
            following += 1
    # The number is saved before the files that it comes from are deleted.
    note.write_text(str(following))
    sync(note)
    shutil.rmtree(stage, ignore_errors=True)
    note.rename(root / "end")
    return following


def encode(
    executable: str, source: Optional[str], count: Optional[int], root: Path, *,
    audio: bool = True, live: bool = False, listen: bool = False, first: int = 0,
    running: Callable[[], bool] = lambda: True,
) -> int:
    """Publish closed fragments in lexical order without reusing a previous session.

    File names count up from `first`. Returns the number of fragments per rendition. A
    shorter fragment at the end of the source is not published.
    """
    program = shutil.which(executable)
    if program is None:
        raise ValueError("ffmpeg unavailable, supply --ffmpeg PATH")
    names = renditions(audio)
    command = ffmpeg_command(
        str(Path(program).resolve()), source, count,
        audio=audio, live=live, listen=listen, first=first,
    )
    # `iroha` reads only files that no other user can change.
    os.umask(0o077)
    root.mkdir(parents=True, exist_ok=False)
    stage = root / STAGE
    for name in names:
        (stage / name).mkdir(parents=True)
        (root / name).mkdir()
    messages = tempfile.TemporaryFile("w+", errors="replace")
    with (stage / ENCODER).open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        process = subprocess.Popen(
            command, cwd=stage, stderr=messages, pass_fds=[lock.fileno()],
        )
        lock.write(str(process.pid))

    def explain(problem: str) -> str:
        messages.seek(max(0, messages.seek(0, os.SEEK_END) - 2000))
        return "\n".join([problem, redact(messages.read().strip(), source)]).strip()

    emitted = 0
    progress = time.monotonic()
    try:
        while running():
            result = process.poll()
            complete = min(completed_count(stage / name / "index.m3u8") for name in names)
            while first + emitted < complete:
                move_fragment(stage, root, names, first + emitted)
                emitted += 1
                progress = time.monotonic()
            if result is not None:
                if result != 0 or emitted == 0 or count not in (None, emitted):
                    raise ValueError(explain(
                        f"encoder stopped with status {result} after {emitted} complete fragments"
                    ))
                break
            # A camera may connect to a listening encoder at any time.
            if time.monotonic() - progress > 60 and not (listen and emitted == 0):
                raise ValueError(explain("the encoder completed no fragment for 60 s"))
            time.sleep(0.05)
        return emitted
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        messages.close()
        finish(root, first, audio)


def add_source_arguments(parser: argparse.ArgumentParser):
    """Add the options of the encoder. Returns the group that selects its input."""
    inputs = parser.add_mutually_exclusive_group(required=True)
    inputs.add_argument("--input", help="local file, srt://, rtmp:// or rtmps:// source")
    inputs.add_argument("--test-pattern", action="store_true", help="generate a picture and a tone")
    parser.add_argument("--no-audio", action="store_true", help="the source has no sound")
    parser.add_argument("--live", action="store_true",
                        help="read a file or the test pattern at its natural speed")
    parser.add_argument("--listen", action="store_true",
                        help="wait for a camera or OBS to connect to the rtmp:// address")
    parser.add_argument("--segments", type=int,
                        help="fragments of 1.6 s per rendition, default until the source ends")
    parser.add_argument("--ffmpeg", default="ffmpeg", help="FFmpeg executable with libx264")
    return inputs


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    add_source_arguments(parser)
    parser.add_argument("--out-dir", type=Path, required=True, help="new session directory")
    args = parser.parse_args()
    root = args.out_dir.resolve()
    for name in renditions(not args.no_audio):
        print(" ".join(watch_args(name, root)), flush=True)
    try:
        encode(args.ffmpeg, args.input, args.segments, root,
               audio=not args.no_audio, live=args.live, listen=args.listen)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
