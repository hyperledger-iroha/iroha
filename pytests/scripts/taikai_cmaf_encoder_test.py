"""Checks of the FFmpeg example that feeds the Taikai ingest watchers."""

import array
import importlib.util
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from decimal import Decimal
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[2] / "sdk/examples/taikai_publisher/encode_cmaf.py"
SPEC = importlib.util.spec_from_file_location("taikai_encode_cmaf", SCRIPT)
assert SPEC and SPEC.loader
ENCODER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ENCODER)


def test_every_track_ends_each_fragment_on_the_same_instant() -> None:
    assert Decimal(ENCODER.GOP) / ENCODER.FPS == ENCODER.SECONDS
    # AAC cannot split a frame of 1,024 samples.
    assert ENCODER.SECONDS * ENCODER.SAMPLE_RATE % ENCODER.AAC_FRAME == 0


@pytest.mark.parametrize("source", ["srt://example.invalid:9000", "rtmp://example.invalid/show"])
def test_the_ladder_has_one_input_and_aligned_outputs(source: str) -> None:
    command = ENCODER.ffmpeg_command("ffmpeg", source, 4)
    assert command.count("-i") == 1 and command[command.index("-i") + 1] == source

    def values(flag: str) -> list:
        return [command[i + 1] for i, arg in enumerate(command) if arg == flag]

    assert values("-t") == ["6.4"] * 3 and values("-hls_time") == ["1.6"] * 3
    assert values("-hls_segment_options") == ["movflags=+cmaf"] * 3
    assert values("-hls_flags") == ["independent_segments+temp_file"] * 3
    assert values("-g") == ["48"] * 2 and values("-c:a") == ["aac"]
    silent = ENCODER.ffmpeg_command("ffmpeg", source, None, audio=False)
    assert "-c:a" not in silent and "-t" not in silent and "[0:a:0]" not in " ".join(silent)
    for wrong in [("https://example.invalid", 2), (None, 0), (None, None)]:
        with pytest.raises(ValueError):
            ENCODER.ffmpeg_command("ffmpeg", *wrong)


def test_a_playlist_with_a_partial_or_reordered_fragment_is_rejected(tmp_path: Path) -> None:
    path = tmp_path / "index.m3u8"
    assert ENCODER.completed_count(path) == 0
    fragment = "#EXTINF:1.600000,\n000000000007.m4s\n"
    path.write_text("#EXT-X-MEDIA-SEQUENCE:7\n" + fragment)
    assert ENCODER.completed_count(path) == 8
    for extra in ["#EXTINF:0.200000,\n000000000008.m4s", fragment]:
        path.write_text("#EXT-X-MEDIA-SEQUENCE:7\n" + fragment + extra)
        with pytest.raises(ValueError, match="fragment 8 lasts"):
            ENCODER.completed_count(path)
    # The source may end inside a fragment.
    tail = "#EXTINF:0.200000,\n000000000008.m4s\n#EXT-X-ENDLIST\n"
    path.write_text("#EXT-X-MEDIA-SEQUENCE:7\n" + fragment + tail)
    assert ENCODER.completed_count(path) == 8


def _ffmpeg() -> str:
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg or " libx264 " not in subprocess.check_output(
        [ffmpeg, "-hide_banner", "-encoders"], text=True
    ):
        pytest.skip("requires FFmpeg with libx264")
    return ffmpeg


def test_fragments_decode_with_the_same_timeline_in_every_track(tmp_path: Path) -> None:
    ffmpeg = _ffmpeg()
    root = tmp_path / "watch"
    assert ENCODER.encode(ffmpeg, None, 2, root) == 2
    for name in ENCODER.renditions():
        track = root / name
        args = ENCODER.watch_args(name, root)
        init = Path(args[args.index("--init-segment") + 1]).read_bytes()
        assert b"cmfc" in init
        files = sorted(track.glob("*.m4s"))
        assert [file.name for file in files] == ["000000000000.m4s", "000000000001.m4s"]
        media = tmp_path / f"{name}.mp4"
        media.write_bytes(init + b"".join(file.read_bytes() for file in files))
        select = ("ashowinfo" if name in ENCODER.AUDIO
                  else r"select=eq(pict_type\,I),showinfo")
        decoded = subprocess.run(
            [ffmpeg, "-nostdin", "-hide_banner", "-xerror", "-i", str(media),
             "-af" if name in ENCODER.AUDIO else "-vf", select, "-f", "null", "-"],
            capture_output=True, text=True, check=True,
        ).stderr
        times = [float(time) for time in re.findall(r"pts_time:([0-9.]+)", decoded)]
        if name in ENCODER.AUDIO:
            assert times[0] == 0 and times[-1] == pytest.approx(3.2 - 1024 / 48_000, abs=1e-4)
        else:
            assert times == [0, 1.6]
            assert "{}x{}".format(*ENCODER.VIDEO[name]) in decoded
    with pytest.raises(FileExistsError):
        ENCODER.encode(ffmpeg, str(media), 1, root)


def test_sound_keeps_its_exact_position(tmp_path: Path) -> None:
    ffmpeg = _ffmpeg()
    noise = "anoisesrc=r=48000:seed=7:d=2:a=0.3,lowpass=3000"
    source = tmp_path / "source.mkv"
    subprocess.run(
        [ffmpeg, "-nostdin", "-v", "error", "-f", "lavfi", "-i", "color=size=320x180:rate=30:d=2",
         "-f", "lavfi", "-i", noise, "-c:v", "libx264", "-c:a", "pcm_s16le", str(source)],
        check=True,
    )
    root = tmp_path / "watch"
    ENCODER.encode(ffmpeg, str(source), 1, root)
    media = tmp_path / "audio.mp4"
    media.write_bytes(b"".join(
        (root / "audio" / name).read_bytes() for name in ("init.mp4", "000000000000.m4s")
    ))

    def samples(path: Path) -> array.array:
        pcm = array.array("h")
        pcm.frombytes(subprocess.check_output(
            [ffmpeg, "-nostdin", "-v", "error", "-i", str(path), "-map", "0:a", "-ac", "1",
             "-f", "s16le", "-"],
        ))
        return pcm

    before, after = samples(source), samples(media)
    lag = max(
        range(-1500, 1500),
        key=lambda lag: sum(before[i] * after[i + lag] for i in range(24_000, 26_000, 3)),
    )
    assert abs(lag) <= 1


def test_a_file_ends_after_its_last_whole_fragment(tmp_path: Path) -> None:
    ffmpeg = _ffmpeg()
    source = tmp_path / "source.mp4"
    subprocess.run(
        [ffmpeg, "-nostdin", "-v", "error", "-f", "lavfi", "-i",
         "testsrc2=size=320x180:rate=25:duration=5.5", "-f", "lavfi", "-i",
         "sine=duration=5.5", "-c:v", "libx264", "-c:a", "aac", str(source)],
        check=True,
    )
    root = tmp_path / "watch"
    assert ENCODER.encode(ffmpeg, str(source), None, root, first=70) == 3
    for name in ENCODER.renditions():
        names = sorted(path.name for path in (root / name).glob("*.m4s"))
        assert names == [f"{number:012d}.m4s" for number in (70, 71, 72)]
    assert (root / "end").read_text() == "73" and not (root / ENCODER.STAGE).exists()


def test_a_killed_run_ends_with_the_same_fragments_in_every_track(tmp_path: Path) -> None:
    names = ENCODER.renditions()
    stage = tmp_path / ENCODER.STAGE
    # The encoder died while it published fragment 9. FFmpeg had already closed 10 for one track.
    for name in names:
        (stage / name).mkdir(parents=True)
        (tmp_path / name).mkdir()
        (tmp_path / name / "init.mp4").touch()
        (stage / name / "000000000009.m4s").touch()
    (stage / names[0] / "000000000009.m4s").rename(tmp_path / names[0] / "000000000009.m4s")
    (stage / names[1] / "000000000010.m4s").touch()
    (stage / "current").write_text("000000000009.m4s")
    # Its watcher has already signed and deleted the first copy.
    (tmp_path / names[0] / "000000000009.m4s").unlink()
    for _ in range(2):
        ENCODER.finish(tmp_path, 5)
        assert (tmp_path / "end").read_text() == "10" and not stage.exists()
        for name in names:
            left = [path.name for path in (tmp_path / name).glob("*.m4s")]
            assert left == ([] if name == names[0] else ["000000000009.m4s"])
    # The power failed after the number was saved. Its sources are gone.
    (tmp_path / "end").rename(tmp_path / "end.new")
    assert ENCODER.finish(tmp_path, 5) == 10
    # An incomplete note counts as missing. Later files must not reuse a name.
    (tmp_path / "end").write_text("")
    assert ENCODER.finish(tmp_path, 5) == 10
    # A run that never completed a fragment uses no number.
    empty = tmp_path / "empty"
    (empty / ENCODER.STAGE).mkdir(parents=True)
    ENCODER.finish(empty, 5)
    assert (empty / "end").read_text() == "5"


def _stage(root: Path, first: int, count: int) -> Path:
    """What an FFmpeg leaves whose parent never took a fragment."""
    stage = root / ENCODER.STAGE
    for name in ENCODER.renditions():
        (stage / name).mkdir(parents=True)
        (root / name).mkdir()
    subprocess.run(
        ENCODER.ffmpeg_command(_ffmpeg(), None, count, first=first), cwd=stage, check=True)
    return stage


def _kept(root: Path) -> list:
    return [sorted(int(path.stem) for path in (root / name).glob("*.m4s"))
            for name in ENCODER.renditions()]


def test_fragments_that_nobody_took_from_ffmpeg_are_kept_up_to_a_damaged_one(
    tmp_path: Path,
) -> None:
    whole, damaged, empty = (tmp_path / name for name in ("whole", "damaged", "empty"))
    stage = _stage(whole, 5, 4)
    shutil.copytree(whole, damaged)
    shutil.copytree(whole, empty)
    # The first fragment was already published when the run ended.
    for name in ENCODER.renditions():
        for file in ("init.mp4", "000000000005.m4s"):
            (stage / name / file).rename(whole / name / file)
    (stage / "current").write_text("000000000005.m4s")
    assert ENCODER.finish(whole, 5) == 9 and not stage.exists()
    assert _kept(whole) == [[5, 6, 7, 8]] * 3
    assert all((whole / name / "init.mp4").stat().st_size for name in ENCODER.renditions())
    # The power failed before the last blocks of one track were on the disk.
    cut = damaged / ENCODER.STAGE / "480p/000000000007.m4s"
    cut.write_bytes(cut.read_bytes()[:-1])
    assert ENCODER.finish(damaged, 5) == 7
    assert _kept(damaged) == [[5, 6]] * 3
    (empty / ENCODER.STAGE / "audio/index.m3u8").write_text("#EXTINF:")
    assert ENCODER.finish(empty, 5) == 5
    assert _kept(empty) == [[]] * 3


def _start(root: Path, *args: str) -> subprocess.Popen:
    return subprocess.Popen(
        [sys.executable, "-B", str(SCRIPT), "--out-dir", str(root), *args],
        stdout=subprocess.DEVNULL)


def _wait(condition, seconds: float = 60) -> None:
    deadline = time.monotonic() + seconds
    while not condition():
        assert time.monotonic() < deadline
        time.sleep(0.05)


def test_an_ffmpeg_that_outlived_the_script_is_ended_and_its_fragments_are_kept(
    tmp_path: Path,
) -> None:
    _ffmpeg()
    root = tmp_path / "run"
    script = _start(root, "--test-pattern", "--live")

    def closed() -> int:
        return min(ENCODER.completed_count(root / ENCODER.STAGE / name / "index.m3u8")
                   for name in ENCODER.renditions())

    try:
        try:
            _wait(lambda: (root / ENCODER.STAGE / "current").exists())
        finally:
            script.kill()
            script.wait()
        before = closed()
        _wait(lambda: closed() >= before + 2)
        ENCODER.finish(root, 0)
    finally:
        # A failure above must not leave an endless encoder behind.
        ENCODER.end_encoder(root / ENCODER.STAGE)
    tracks = _kept(root)
    assert tracks[0] == tracks[1] == tracks[2] == list(range(len(tracks[0])))
    assert len(tracks[0]) >= before + 2
    assert (root / "end").read_text() == str(len(tracks[0]))


def test_an_ffmpeg_that_waits_for_a_camera_gives_its_port_back(tmp_path: Path) -> None:
    _ffmpeg()
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]

    def taken() -> bool:
        with socket.socket() as probe:
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            try:
                probe.bind(("127.0.0.1", port))
            except OSError:
                return True
        return False

    root = tmp_path / "run"
    script = _start(root, "--input", f"rtmp://127.0.0.1:{port}/live/camera", "--listen")
    try:
        try:
            _wait(taken)
        finally:
            script.kill()
            script.wait()
        time.sleep(0.5)
        assert taken()
        assert ENCODER.finish(root, 3) == 3
        assert not taken()
    finally:
        ENCODER.end_encoder(root / ENCODER.STAGE)


def test_an_encoder_failure_is_explained_without_the_stream_key(tmp_path: Path) -> None:
    source = "rtmp://127.0.0.1:1/live/secret-key?token=hidden"
    with pytest.raises(ValueError, match="encoder stopped with status") as error:
        ENCODER.encode(_ffmpeg(), source, None, tmp_path / "run")
    text = str(error.value)
    assert "refused" in text and "secret-key" not in text and "hidden" not in text
    assert (tmp_path / "run/end").read_text() == "0"


def test_a_camera_can_connect_over_rtmp(tmp_path: Path) -> None:
    ffmpeg = _ffmpeg()
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        address = f"rtmp://127.0.0.1:{probe.getsockname()[1]}/live/camera"
    with pytest.raises(ValueError, match="--listen"):
        ENCODER.ffmpeg_command(ffmpeg, "rtmps://example.org/live", None, listen=True)
    done: list[int] = []
    root = tmp_path / "run"
    listener = threading.Thread(
        target=lambda: done.append(ENCODER.encode(ffmpeg, address, None, root, listen=True)),
    )
    listener.start()
    # The camera tries until the listener is ready.
    camera = [ffmpeg, "-nostdin", "-v", "error", "-re", "-f", "lavfi", "-i",
              "testsrc2=size=320x180:rate=30:duration=4", "-f", "lavfi", "-i", "sine=duration=4",
              "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac", "-f", "flv", address]
    while listener.is_alive() and subprocess.run(camera, stderr=subprocess.DEVNULL).returncode:
        pass
    listener.join(timeout=60)
    assert done == [2]
    for name in ENCODER.renditions():
        assert len(list((root / name).glob("*.m4s"))) == 2
