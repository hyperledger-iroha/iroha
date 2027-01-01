"""The live publisher example starts, ends and restarts its watchers correctly."""

import json
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[2] / "sdk/examples/taikai_publisher/go_live.py"
# Stands in for `iroha`: takes every fragment in order until the end file exists.
WATCHER = '''#!/usr/bin/env python3
import fcntl, json, os, signal, sys, time
from pathlib import Path
args = sys.argv[1:]
value = lambda flag: args[args.index(flag) + 1]
name, source, end = value("--rendition-id"), Path(value("--source-dir")), Path(value("--end-file"))
# A short newest run can also have ended before a busy computer starts its watcher.
newer = any(int(run.name) > int(end.parent.name) for run in end.parent.parent.iterdir())
if "--slow-old-runs" in args and "--more-follows" not in args and newer:
    sys.exit("an old run would wait for optional operators")
with open(value("--da-journal-dir") + ".calls", "a") as calls:
    calls.write(json.dumps([name, end.parent.name, "--more-follows" in args]) + "\\n")
if name == "480p" and "--fail" in args:
    sys.exit("no operator")
if name == "audio" and "--crash" in args:
    # The publisher dies before this track has signed its first fragment. The other watchers
    # go on.
    while not any(source.glob("*.m4s")):
        time.sleep(0.05)
    os.kill(os.getppid(), signal.SIGKILL)
    sys.exit(1)
# A failed test may leave this process behind.
deadline = time.monotonic() + 300
while not end.exists():
    if time.monotonic() > deadline:
        sys.exit("the end file never came")
    time.sleep(0.05)
with open(value("--summary-out"), "a+") as log:
    # One watcher per rendition, which continues after the last signed name.
    fcntl.flock(log, fcntl.LOCK_EX)
    log.seek(0)
    done = max([json.loads(line)["source"] for line in log], default="")
    for path in sorted(source.glob("*.m4s")):
        if path.name > done:
            log.write(json.dumps({"source": path.name, "args": args}) + "\\n")
'''


@pytest.fixture
def base(tmp_path: Path) -> list:
    """The command without its input."""
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg or " libx264 " not in subprocess.check_output(
        [ffmpeg, "-hide_banner", "-encoders"], text=True
    ):
        pytest.skip("requires FFmpeg with libx264")
    iroha = tmp_path / "iroha"
    iroha.write_text(WATCHER)
    iroha.chmod(0o700)
    (tmp_path / "client.toml").write_text("")
    return [
        sys.executable, "-B", str(SCRIPT), "--config", str(tmp_path / "client.toml"),
        "--event-id", "concert", "--stream-id", "stage", "--stream-transaction-hash", "ab" * 32,
        "--operator-public-key", "key", "--mirror", "other=https://mirror.example",
        "--min-operators", "1", "--out-dir", str(tmp_path / "live"), "--iroha", str(iroha),
    ]


def stop(script: subprocess.Popen) -> None:
    """End the script with its watchers. The second signal ends the publication as well."""
    for _ in range(10):
        if script.poll() is not None:
            return
        script.terminate()
        try:
            script.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass
    script.kill()
    script.wait()


def published(out: Path) -> list:
    return [
        [json.loads(line)["source"] for line in (out / f"{name}.ndjson").read_text().splitlines()]
        for name in ("720p", "480p", "audio")
    ]


def test_every_rendition_is_published_to_its_end_and_a_second_run_continues(
    base: list, tmp_path: Path,
) -> None:
    out = tmp_path / "live"
    command = base + ["--test-pattern", "--segments", "2", "--"]
    for _ in range(2):
        subprocess.run(command + ["--retry-secs", "0"], check=True, timeout=120)
    for name in ("720p", "480p", "audio"):
        rows = [json.loads(line) for line in (out / f"{name}.ndjson").read_text().splitlines()]
        names = [row["source"] for row in rows]
        assert len(names) == 4 and names == sorted(set(names))
        args = rows[0]["args"]
        assert args[args.index("--checkpoint-renditions") + 1] == "720p,480p,audio"
        assert args[args.index("--mirror") + 1] == "other=https://mirror.example"
        assert args[args.index("--da-journal-dir") + 1] == str(out / "journal")
        assert args[-2:] == ["--retry-secs", "0"]
    # The other renditions cannot pass a checkpoint without the failed one.
    stopped = subprocess.run(
        command + ["--fail"], text=True, capture_output=True, timeout=120,
    )
    assert stopped.returncode == 1 and "same command again" in stopped.stderr
    # After a crash every track still publishes the same fragments, the oldest first.
    crashed = subprocess.run(command + ["--crash"], timeout=120)
    assert crashed.returncode == -signal.SIGKILL
    subprocess.run(command + ["--slow-old-runs"], check=True, timeout=120)
    tracks = published(out)
    assert tracks[0] == tracks[1] == tracks[2] == sorted(set(tracks[0]))
    # Two complete runs, at least one fragment of the crashed run, and the last run.
    assert len(tracks[0]) >= 7


def test_a_second_start_is_refused_and_a_hangup_ends_only_a_foreground_run(
    base: list, tmp_path: Path,
) -> None:
    out = tmp_path / "live"
    command = base + ["--test-pattern", "--live"]
    for ignored in (True, False):
        start = (lambda: signal.signal(signal.SIGHUP, signal.SIG_IGN)) if ignored else None
        live = subprocess.Popen(command, preexec_fn=start, stderr=subprocess.PIPE, text=True)
        try:
            seen = len(list(out.glob("source/*/audio/*.m4s")))
            deadline = time.monotonic() + 180
            while len(list(out.glob("source/*/audio/*.m4s"))) == seen:
                assert live.poll() is None and time.monotonic() < deadline
                time.sleep(0.05)
            second = subprocess.run(command, text=True, capture_output=True, timeout=180)
            assert second.returncode == 2 and "already publishes from" in second.stderr
            live.send_signal(signal.SIGHUP)
            if ignored:
                # As under `nohup`: neither the hangup nor the second start ends the encoder.
                seen = len(list(out.glob("source/*/audio/*.m4s")))
                while len(list(out.glob("source/*/audio/*.m4s"))) < seen + 2:
                    assert live.poll() is None and time.monotonic() < deadline
                    time.sleep(0.05)
                live.send_signal(signal.SIGTERM)
            assert live.wait(timeout=180) == 0
        finally:
            stop(live)
            live.stderr.close()
    tracks = published(out)
    assert tracks[0] == tracks[1] == tracks[2] == sorted(set(tracks[0]))


def test_finish_publishes_only_what_is_left(base: list, tmp_path: Path) -> None:
    out = tmp_path / "live"
    command = base + ["--test-pattern", "--segments", "2"]
    stopped = subprocess.run(
        command + ["--", "--fail"], text=True, capture_output=True, timeout=120,
    )
    assert stopped.returncode == 1 and "--finish" in stopped.stderr
    for _ in range(2):
        subprocess.run(base + ["--finish"], check=True, timeout=120)
        tracks = published(out)
        assert tracks[0] == tracks[1] == tracks[2] and len(tracks[0]) >= 1
        assert len(list((out / "source").iterdir())) == 1


def test_media_of_one_stream_never_reaches_another(base: list, tmp_path: Path) -> None:
    out = tmp_path / "live"
    subprocess.run(base + ["--test-pattern", "--segments", "1"], check=True, timeout=120)
    before = published(out)
    other = base.copy()
    given = other.index("--stream-transaction-hash") + 1
    for source in (["--finish"], ["--test-pattern", "--segments", "1"]):
        for text, reason in (("cd" * 32, "belongs to the stream " + "ab" * 32), ("ab", "64 hex")):
            other[given] = text
            refused = subprocess.run(other + source, text=True, capture_output=True, timeout=120)
            assert refused.returncode == 2 and reason in refused.stderr, refused.stderr
    assert published(out) == before and len(list((out / "source").iterdir())) == 1
    subprocess.run(base + ["--finish"], check=True, timeout=120)


def test_an_optional_operator_always_gets_a_last_delivery(base: list, tmp_path: Path) -> None:
    out = tmp_path / "live"

    def calls() -> dict:
        """The runs that each rendition was published from since the last look."""
        log = out / "journal.calls"
        found: dict = {}
        for name, run, more_follows in map(json.loads, log.read_text().splitlines()):
            found.setdefault(name, []).append((run, more_follows))
        log.unlink()
        assert len(found) == 3 and len({str(runs) for runs in found.values()}) == 1
        return found["audio"]

    subprocess.run(base + ["--test-pattern", "--segments", "1"], check=True, timeout=120)
    [(first, more_follows)] = calls()
    assert not more_follows
    # The stream is complete, but an operator may still miss its end.
    subprocess.run(base + ["--finish"], check=True, timeout=120)
    assert calls() == [(first, False)]
    # The next recording never starts, so no later watcher takes over.
    absent = base + ["--input", str(tmp_path / "absent.mp4")]
    stopped = subprocess.run(absent, text=True, capture_output=True, timeout=120)
    assert stopped.returncode == 1 and "absent.mp4" in stopped.stderr
    assert calls() == [(first, False)]
    # The same after a run that had to be published first and was told that more follows.
    (out / "source" / first / "published").unlink()
    refused = base + ["--input", "rtmp://127.0.0.1:1/live/camera"]
    stopped = subprocess.run(refused, text=True, capture_output=True, timeout=120)
    assert stopped.returncode == 1 and "encoder stopped" in stopped.stderr
    assert calls() == [(first, True), (first, False)]
