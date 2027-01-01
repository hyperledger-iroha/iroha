"""Live and crash qualification of a paid Taikai stream on the four-peer test network.

`integration_tests/tests/taikai_da.rs` owns the peers, the payment and the credentials and
starts this file as a program:

- `live` publishes a real-time encoder and follows the stream while links and operators
  fail. At the end it damages the files of one operator and reads the stream again.
- `crash` kills the watchers and then the whole publisher script again and again.
- `operator` publishes in real time while the Rust test kills one operator again and again.
- `bounded` publishes for many retention periods and measures the operators' storage.
- `disk` fills the disk of the operators and then the disk of the publisher.

Set IROHA_TAIKAI_LIVE_SEGMENTS for a longer live run and IROHA_TAIKAI_REPORT_DIR to keep the
measurements. The tests in this file check the calculations and need no network.
"""

import argparse
import asyncio
import errno
import json
import os
import random
import re
import shutil
import signal
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Callable, Dict, List, Optional

import pytest

import taikai_signed_playback_test as playback

sys.path.insert(0, str(playback.EXAMPLE))
import go_live  # noqa: E402  (the example directory is not a package)


TRACKS = playback.TRACKS
SLOT = playback.ENCODER.SEGMENT_US / 1_000_000
# What happens when the viewer has shown this many slots.
CUT_LINK, STOP_OPERATOR, SLOW_LINK, START_OPERATOR = 6, 12, 18, 24
SECONDS_CUT, SECONDS_SLOW, DELAY = 4.0, 8.0, 0.15
MIN_SEGMENTS = START_OPERATOR + 12
WINDOW = 8
BUFFERED = 3
# A player with three buffered slots shows a fragment that is this late without a pause.
MAX_DELAY = BUFFERED * SLOT
# Signatures, manifests, receipts and summaries of one fragment, which a publisher keeps.
MAX_EVIDENCE_BYTES = 128 << 10


def percentiles(values: List[float]) -> Dict[str, float]:
    """Median, 95th percentile and maximum, by the nearest rank."""
    ordered = sorted(values)
    rank = lambda share: ordered[max(0, -(-len(ordered) * share // 100) - 1)]
    return {"p50": rank(50), "p95": rank(95), "max": ordered[-1]}


def growth(values: List[float]) -> float:
    """How much the median of the last quarter exceeds the median of the first quarter."""
    quarter = max(1, len(values) // 4)
    return statistics.median(values[-quarter:]) - statistics.median(values[:quarter])


def peak_backlog(started: List[float], finished: List[float]) -> int:
    """The most fragments that were waiting at the same moment."""
    waiting = peak = 0
    for _, change in sorted([(t, 1) for t in started] + [(t, -1) for t in finished]):
        waiting += change
        peak = max(peak, waiting)
    return peak


def stalls(available: List[float], slot: float = SLOT, buffered: int = BUFFERED) -> List[float]:
    """Interruptions for a player that starts once `buffered` slots are listed."""
    clock = available[buffered - 1]
    pauses = []
    for moment in available:
        if moment > clock:
            pauses.append(moment - clock)
            clock = moment
        clock += slot
    return pauses


def cpu_seconds(text: str) -> float:
    """Read the TIME column of ps, which is [[days-]hours:]minutes:seconds."""
    days, _, clock = text.rpartition("-")
    total = 0.0
    for part in clock.split(":"):
        total = total * 60 + float(part)
    return total + int(days or 0) * 86_400


def processes(listing: str, root: int) -> Dict[int, tuple]:
    """All descendants of `root` as pid -> (program, resident MiB, CPU seconds)."""
    rows = {}
    for line in listing.splitlines():
        pid, parent, resident, cpu, program = line.split(None, 4)
        rows[int(pid)] = (int(parent), os.path.basename(program.strip()), int(resident) / 1024,
                          cpu_seconds(cpu))
    found = {}
    for pid, (parent, *usage) in rows.items():
        seen = set()
        while parent != root and parent in rows and parent not in seen:
            seen.add(parent)
            parent = rows[parent][0]
        if parent == root:
            found[pid] = tuple(usage)
    return found


def tree_bytes(root: Path) -> int:
    """Allocated size of a directory that other processes may change meanwhile."""
    total = 0
    for directory, _, files in os.walk(root):
        for name in files:
            try:
                total += os.lstat(os.path.join(directory, name)).st_blocks * 512
            except FileNotFoundError:
                pass
    return total


def swap_mib(text: str) -> float:
    """Swap in use, from `sysctl vm.swapusage` or /proc/meminfo."""
    if (match := re.search(r"used = ([\d.]+)M", text)):
        return float(match[1])
    kibibytes = dict(re.findall(r"^(Swap\w+): +(\d+) kB", text, re.MULTILINE))
    return (int(kibibytes["SwapTotal"]) - int(kibibytes["SwapFree"])) / 1024


def _swap() -> float:
    if sys.platform == "darwin":
        return swap_mib(subprocess.check_output(["sysctl", "-n", "vm.swapusage"], text=True))
    return swap_mib(Path("/proc/meminfo").read_text())


class Monitor(threading.Thread):
    """Samples the programs of the rehearsal once a second and its directories less often.

    Measurements say little about the stream if the computer was busy with something else, so
    every report also has the load and the swap."""

    def __init__(self, directories: Optional[Dict[str, Path]] = None,
                 disk_every: int = 10) -> None:
        super().__init__(daemon=True)
        self.directories, self.disk_every = directories or {}, disk_every
        self.samples: List[dict] = []
        self.cpu: Dict[int, tuple] = {}
        self.ended = threading.Event()

    def sample(self, disk: bool) -> None:
        listing = subprocess.check_output(
            ["ps", "-axo", "pid=,ppid=,rss=,time=,comm="], text=True, errors="replace",
        )
        resident: Dict[str, float] = {}
        for pid, (program, mebibytes, cpu) in processes(listing, os.getppid()).items():
            resident[program] = resident.get(program, 0) + mebibytes
            self.cpu[pid] = (program, cpu)
        busy: Dict[str, float] = {}
        for program, cpu in self.cpu.values():
            busy[program] = busy.get(program, 0) + cpu
        entry = {"time": time.time(), "load": os.getloadavg()[0], "resident_mib": resident,
                 "cpu_s": busy}
        if disk:
            entry["swap_mib"] = _swap()
            entry["disk_bytes"] = {
                name: tree_bytes(path) for name, path in self.directories.items()
            }
        self.samples.append(entry)

    def run(self) -> None:
        count = 0
        while not self.ended.wait(1.0):
            self.sample(disk=count % self.disk_every == 0)
            count += 1

    def stop(self) -> None:
        self.ended.set()
        self.join()
        self.sample(disk=True)

    def report(self) -> dict:
        first, last = self.samples[0], self.samples[-1]
        elapsed = max(1e-9, last["time"] - first["time"])
        resident = {}
        for program in last["cpu_s"]:
            values = [s["resident_mib"].get(program, 0) for s in self.samples]
            running = [value for value in values if value] or [0]
            resident[program] = {
                "peak": max(values), "growth": growth(running),
                "cores": (last["cpu_s"][program] - first["cpu_s"].get(program, 0)) / elapsed,
            }
        disk = {
            name: {"peak": max(s["disk_bytes"][name] for s in self.samples if "disk_bytes" in s),
                   "end": last["disk_bytes"][name]}
            for name in self.directories
        }
        load = [s["load"] for s in self.samples]
        swap = [s["swap_mib"] for s in self.samples if "swap_mib" in s]
        return {"programs": resident, "disk_bytes": disk, "load_1m": percentiles(load),
                "swap_mib": {"start": swap[0], "peak": max(swap), "end": swap[-1]},
                "cpus": os.cpu_count(), "seconds": elapsed}


class Link:
    """A TCP link to one operator that can be slowed down or cut."""

    def __init__(self, url: str) -> None:
        self.host, port = url.split("://", 1)[1].rstrip("/").rsplit(":", 1)
        self.port = int(port)
        self.delay, self.is_cut = 0.0, False
        self.open: set = set()
        self.loop = asyncio.new_event_loop()
        ready = threading.Event()

        def serve() -> None:
            asyncio.set_event_loop(self.loop)
            self.server = self.loop.run_until_complete(
                asyncio.start_server(self._accept, "127.0.0.1", 0)
            )
            ready.set()
            self.loop.run_forever()

        threading.Thread(target=serve, daemon=True).start()
        ready.wait()
        self.url = f"http://127.0.0.1:{self.server.sockets[0].getsockname()[1]}"

    async def _accept(self, reader, writer) -> None:
        writers = [writer]
        self.open.add(writer)
        try:
            if self.is_cut:
                return
            upstream, answer = await asyncio.open_connection(self.host, self.port)
            writers.append(answer)
            self.open.add(answer)
            await asyncio.gather(self._pump(reader, answer, False),
                                 self._pump(upstream, writer, True))
        except OSError:
            pass
        finally:
            for side in writers:
                self.open.discard(side)
                side.close()

    async def _pump(self, reader, writer, slow: bool) -> None:
        while data := await reader.read(65_536):
            if slow and self.delay:
                await asyncio.sleep(self.delay)
            writer.write(data)
            await writer.drain()
        # The other direction may still have something to send.
        if writer.can_write_eof():
            writer.write_eof()

    def cut(self, seconds: float) -> None:
        """Drop every connection and refuse new ones for a while."""
        self.is_cut = True
        self.loop.call_soon_threadsafe(
            lambda: [writer.transport.abort() for writer in list(self.open)]
        )
        threading.Timer(seconds, lambda: setattr(self, "is_cut", False)).start()

    def slow(self, delay: float, seconds: float) -> None:
        """Hold back every part of an answer for `delay` seconds."""
        self.delay = delay
        threading.Timer(seconds, lambda: setattr(self, "delay", 0.0)).start()


def _end(*processes: Optional[subprocess.Popen]) -> None:
    """End programs that stop their own children on SIGTERM but cannot on SIGKILL."""
    # The first signal ends the encoder of go_live.py, a later one also its publication.
    for _ in range(6):
        running = [process for process in processes if process and process.poll() is None]
        for process in running:
            process.terminate()
        deadline = time.monotonic() + 5
        while running and time.monotonic() < deadline:
            time.sleep(0.05)
            running = [process for process in running if process.poll() is None]
        if not running:
            return
    for process in running:
        process.kill()
        process.wait()


def _run(command: list, timeout: float) -> None:
    process = subprocess.Popen(command)
    try:
        assert process.wait(timeout=timeout) == 0, command
    finally:
        _end(process)


def _end_with(publisher: subprocess.Popen, viewer: subprocess.Popen) -> None:
    """A viewer waits long for a publisher that failed, so end it as well."""
    def watch() -> None:
        if publisher.wait() != 0:
            viewer.terminate()

    threading.Thread(target=watch, daemon=True).start()


def hit_running_publication(counts: List[int], total: int) -> bool:
    """Whether kills hit at least three different moments between the start and the end."""
    return len({count for count in counts if 0 < count < total}) >= 3


def _summaries(root: Path, name: str) -> list:
    path = root / f"{name}.ndjson"
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def _check_evidence(root: Path, count: int, opening: str) -> list:
    """Every fragment was published exactly once, in one gapless DA order."""
    rows = playback._rows(root, TRACKS, count, opening)
    for index, row in enumerate(rows):
        row["rendition_id"] = TRACKS[index // count]
        assert row["status"] == "published"
    assert sorted(row["da_sequence"] for row in rows) == list(range(len(rows)))
    assert len({row["storage_ticket"] for row in rows}) == len(rows)
    return rows


def _pins(opening: str, publisher: str, *operators: str) -> list:
    viewer = shutil.which("taikai_viewer")
    assert viewer
    pins = [viewer, "--publisher-key", publisher, "--stream-transaction-hash", opening]
    return pins + [part for url in operators for part in ("--operator", url)]


def _go_live(root: Path, opening: str, primary: str, mirror: str, checkpoint: int = 5) -> list:
    """The publisher command of all phases. The input or `--finish` follows."""
    return [
        sys.executable, "-B", str(playback.EXAMPLE / "go_live.py"),
        "--config", str(root / "client.toml"), "--event-id", "demo-event",
        "--stream-id", "demo-stream", "--stream-transaction-hash", opening,
        "--operator-public-key", primary, "--mirror", mirror,
        "--checkpoint-segments", str(checkpoint), "--out-dir", str(root / "live"),
    ]


def _damage(store: Path) -> int:
    """Delete one data shard of every other fragment on an operator's disk, and change one
    byte in the first data shard of the rest."""
    sources = sorted((store / "artifacts").glob("*/*/source"))
    for index, source in enumerate(sources):
        shard = source / "chunk_00000.bin"
        if index % 2:
            shard.unlink()
        else:
            with shard.open("r+b") as file:
                first = file.read(1)
                file.seek(0)
                file.write(bytes([first[0] ^ 1]))
    return len(sources)


def _record(root: Path, pins: list, name: str, count: int, expected: Optional[dict]) -> dict:
    """Read the whole stream back from one operator and compare every decoded frame."""
    hls, summary = root / f"from-{name}", root / f"from-{name}.json"
    started = time.monotonic()
    subprocess.run(pins + ["--recording", "--hls-out", str(hls), "--summary-out", str(summary)],
                   check=True, timeout=600)
    report = json.loads(summary.read_text())
    report["seconds"] = time.monotonic() - started
    assert (report["slots"], report["gaps"]) == (count, 0), report
    assert (report["first_sequence"], report["last_sequence"]) == (0, count - 1)
    assert report["fragments"] == count * len(TRACKS) and report["max_track_skew_us"] == 0
    if expected is not None:
        ffmpeg = shutil.which("ffmpeg")
        assert playback._decode(ffmpeg, hls / "master.m3u8", count) == expected
    return report


class Player:
    """FFmpeg as an ordinary live HLS client that decodes at natural speed."""

    def __init__(self, root: Path, playlist: Path) -> None:
        self.frames = root / "player.framehash"
        self.progress: List[tuple] = []
        self.log = (root / "player.log").open("w+")
        self.process = subprocess.Popen(
            [
                shutil.which("ffmpeg"), "-nostdin", "-v", "warning", "-protocol_whitelist", "file",
                "-re", "-live_start_index", str(-BUFFERED), "-i", str(playlist), "-map", "0",
                "-fps_mode", "passthrough", "-progress", "pipe:1", "-stats_period", "0.1",
                "-f", "framehash", str(self.frames),
            ],
            text=True, stdout=subprocess.PIPE, stderr=self.log,
        )
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()

    def _read(self) -> None:
        for line in self.process.stdout:
            if (match := re.match(r"out_time_us=(\d+)", line)):
                self.progress.append((time.time(), int(match[1]) / 1_000_000))

    def wait(self) -> None:
        code = self.process.wait(timeout=120)
        self.reader.join()
        self.log.seek(0)
        assert code == 0, self.log.read()

    def compare(self, expected: dict, until: float) -> dict:
        """Compare the frames with the encoder's. Playback may start at any fragment."""
        report = lag(self.progress, until)
        tracks = player_tracks(self.frames.read_text())
        assert len(tracks) == len(TRACKS)
        for name, frames in tracks.items():
            report[f"{name}_frames"] = len(frames)
            assert follows(frames, expected[name], 75 if name == "sound" else 48), name
        return report


def lag(progress: List[tuple], until: float) -> dict:
    """How far playback fell behind the clock, and its longest standstill.

    Counts up to `until`, when the last fragment was listed. After it a player only waits for
    the end of the playlist, which the viewer writes when nothing new has come for a while.
    """
    progress = [entry for entry in progress if entry[0] <= until]
    start, position = progress[0]
    behind = [(moment - start) - (at - position) for moment, at in progress]
    standstill, since, previous = 0.0, start, position
    for moment, at in progress[1:]:
        if at > previous:
            since, previous = moment, at
        standstill = max(standstill, moment - since)
    return {"played_s": progress[-1][1] - position, "max_lag_s": max(behind),
            "longest_standstill_s": standstill}


def player_tracks(text: str) -> dict:
    """Decoded frame hashes by track, checking that no presentation time is missing."""
    names, last, tracks = {}, {}, {}
    for line in text.splitlines():
        if (match := re.match(r"#(dimensions|sample_rate) (\d+): (.+)$", line)):
            names[match[2]] = match[3] if match[1] == "dimensions" else "sound"
        elif line and not line.startswith("#"):
            index, _, pts, duration, _, digest = map(str.strip, line.split(","))
            assert last.get(index, int(pts)) == int(pts), f"track {names[index]} skips to {pts}"
            last[index] = int(pts) + int(duration)
            tracks.setdefault(names[index], []).append(digest)
    return tracks


def follows(played: list, expected: list, step: int) -> bool:
    """Whether `played` is the end of `expected` from some fragment on.

    The first sound frame after a jump into the stream has no predecessor to overlap with.
    """
    start = len(expected) - len(played)
    return start >= 0 and start % step == 0 and played[1:] == expected[start + 1:]


def analyse(rows: list, slots: list) -> dict:
    """Delays of every fragment from the encoder to the playlist, in seconds."""
    shown = {slot["sequence"]: slot["at"] for slot in slots}
    closed, signed, published = {}, {}, {}
    for row in rows:
        key = (row["rendition_id"], row["sequence"])
        signed[key] = row["wallclock_unix_ms"] / 1_000
        closed[key] = signed[key] - row["ingest_latency_ms"] / 1_000
        published[key] = row["published_unix_ms"] / 1_000
    # A fragment closes when its last frame is encoded, so the earliest one dates the clock.
    origin = min(at - (sequence + 1) * SLOT for (_, sequence), at in closed.items())
    order = sorted(closed, key=lambda key: (key[1], key[0]))
    delay = lambda late, early: [late[key] - early[key] for key in order]
    listed = [shown[sequence] for sequence in sorted(shown)]
    encoder = [max(closed[key] for key in order if key[1] == sequence)
               - (origin + (sequence + 1) * SLOT) for sequence in sorted(shown)]
    playlist = [shown[key[1]] - closed[key] for key in order]
    pauses = stalls(listed)
    return {
        "encoder_lag_s": {**percentiles(encoder), "growth": growth(encoder)},
        "closed_to_signed_s": percentiles(delay(signed, closed)),
        "signed_to_published_s": percentiles(delay(published, signed)),
        "closed_to_playlist_s": {**percentiles(playlist), "growth": growth(playlist)},
        "first_picture_to_playlist_s": percentiles(
            [shown[sequence] - (origin + sequence * SLOT) for sequence in sorted(shown)]
        ),
        "peak_backlog_fragments": peak_backlog(
            [closed[key] for key in order], [published[key] for key in order]
        ),
        "simulated_player": {"buffered_slots": BUFFERED, "stalls": len(pauses),
                             "stalled_s": sum(pauses)},
    }


def _live(root: Path, opening: str, publisher: str, primary: str, primary_url: str,
          mirror: str, mirror_url: str, *stores: str) -> None:
    """Publish in real time and keep watching while links and operators fail."""
    segments = int(os.environ.get("IROHA_TAIKAI_LIVE_SEGMENTS", "48"))
    assert segments >= MIN_SEGMENTS, f"the faults need {MIN_SEGMENTS} segments"
    ffmpeg = shutil.which("ffmpeg")
    # Long runs also prove that local media is deleted.
    keep = segments > 200
    link = Link(mirror_url)
    out, hls = root / "live", root / "viewer"
    monitor = Monitor({"publisher": out, "viewer": hls,
                       **{f"operator_{i}": Path(store) for i, store in enumerate(stores)}})
    monitor.start()
    publisher_process = subprocess.Popen([
        *_go_live(root, opening, primary, f"{mirror}={link.url}"), "--min-operators", "1",
        "--test-pattern", "--live", "--segments", str(segments),
        *(["--keep", str(WINDOW)] if keep else []),
    ])
    viewer = subprocess.Popen(
        _pins(opening, publisher, primary_url, link.url) + [
            "--hls-out", str(hls), "--summary-out", str(root / "viewer.json"),
            "--live-window", str(WINDOW), "--exit-after-idle", "25",
        ],
        text=True, stdout=subprocess.PIPE,
    )
    _end_with(publisher_process, viewer)
    slots, player, events = [], None, []
    actions: Dict[int, Callable[[], None]] = {
        CUT_LINK: lambda: link.cut(SECONDS_CUT),
        SLOW_LINK: lambda: link.slow(DELAY, SECONDS_SLOW),
    }
    names = {CUT_LINK: "mirror link cut", STOP_OPERATOR: "first operator stopped",
             SLOW_LINK: "mirror link slow", START_OPERATOR: "first operator started again"}
    try:
        for line in viewer.stdout:
            slot = json.loads(line)
            slots.append({**slot, "at": time.time()})
            count = len(slots)
            if count == BUFFERED:
                player = Player(root, hls / "master.m3u8")
            if count in names:
                events.append({"slot": slot["sequence"], "event": names[count],
                               "publishing": publisher_process.poll() is None})
            if count in actions:
                actions[count]()
            # The Rust test stops and starts the first operator when it reads these counts.
            note = root / "progress.new"
            note.write_text(str(count))
            note.rename(root / "progress")
        assert publisher_process.poll() in (None, 0), "the publisher failed"
        assert viewer.wait(timeout=60) == 0
        assert publisher_process.wait(timeout=600) == 0
        assert player, "the viewer showed almost nothing"
        player.wait()
    finally:
        monitor.stop()
        _end(viewer, publisher_process, player and player.process)

    rows = _check_evidence(out, segments, opening)
    assert [slot["sequence"] for slot in slots] == list(range(segments))
    summary = json.loads((root / "viewer.json").read_text())
    expected = None
    if not keep:
        expected = playback._reference(ffmpeg, root, playback._source(out), segments)
    # Each operator holds the complete stream on its own, also the one that was down.
    readback = {"first": _record(root, _pins(opening, publisher, primary_url), "first", segments,
                                 expected)}
    if keep:
        # The encoder's files are gone. A recording of all signed fragments takes their place.
        expected = playback._decode(ffmpeg, root / "from-first" / "master.m3u8", segments)
        assert len(expected) == len(TRACKS)
    readback["mirror"] = _record(root, _pins(opening, publisher, mirror_url), "mirror", segments,
                                 expected)
    report = {
        "segments": segments, "renditions": len(TRACKS), "seconds": segments * SLOT,
        "events": events, **analyse(rows, slots), "viewer": summary,
        "player": player.compare(expected, slots[-1]["at"]),
        "resources": monitor.report(),
        "media_bytes": sum(row["car_size_bytes"] for row in rows),
        "readback": readback,
    }
    # Every fragment on the mirror lost a data shard. Its other shards still hold the stream.
    assert _damage(Path(stores[1])) == len(rows)
    damaged = _record(root, _pins(opening, publisher, mirror_url), "damaged", segments, expected)
    assert damaged["recovered_fragments"] == len(rows), damaged
    report["readback"]["damaged_mirror"] = damaged
    _save(root, "live", report, {"slots": slots, "samples": monitor.samples, "rows": rows})
    assert summary["gaps"] == summary["skipped_slots"] == summary["max_track_skew_us"] == 0
    assert (summary["slots"], summary["fragments"]) == (segments, segments * len(TRACKS)), summary
    check_live(report)
    if keep:
        for name in TRACKS:
            assert len(list((out / name).rglob("*.car"))) == WINDOW
        assert not list(out.glob("source/*/*/*.m4s"))


def check_live(report: dict) -> None:
    """No fault may interrupt the picture. An overloaded encoder is not a fault of the stream."""
    assert len(report["events"]) == 4 and all(event["publishing"] for event in report["events"])
    delay = report["closed_to_playlist_s"]
    # These are real-time limits. Without the load nobody can tell what broke them.
    machine = {name: report["resources"][name] for name in ("load_1m", "swap_mib", "cpus")}
    assert delay["max"] < MAX_DELAY and delay["growth"] < SLOT, (delay, machine)
    assert report["simulated_player"]["stalls"] == 0, (report["simulated_player"], machine)
    # The real player had as many fragments buffered. It may not stand still or fall behind by
    # as much as one of them.
    player = {name: report["player"][name] for name in ("longest_standstill_s", "max_lag_s")}
    assert max(player.values()) < SLOT, (player, machine)
    assert report["resources"]["disk_bytes"]["viewer"]["end"] < report["media_bytes"]


def _save(root: Path, name: str, report: dict, details: dict) -> None:
    print(json.dumps(report, indent=2), flush=True)
    target = Path(os.environ.get("IROHA_TAIKAI_REPORT_DIR", root))
    target.mkdir(parents=True, exist_ok=True)
    stem = f"{name}-{time.strftime('%Y%m%d-%H%M%S')}"
    (target / f"{stem}.json").write_text(json.dumps(report, indent=2))
    (target / f"{stem}-details.json").write_text(json.dumps(details))


def _crash(root: Path, opening: str, publisher: str, primary: str, primary_url: str,
           mirror: str, mirror_url: str, *_stores: str) -> None:
    """Kill all watchers at random moments until the stream is complete, then the script."""
    segments, kills = 12, 25
    seed = int(os.environ.get("IROHA_TAIKAI_CRASH_SEED", "7"))
    print(f"crash seed {seed}", flush=True)
    chance = random.Random(seed)
    source, out = root / "live" / "source" / "0", root / "live"
    ffmpeg = shutil.which("ffmpeg")
    os.umask(0o077)
    playback.ENCODER.encode(ffmpeg, None, segments, source)
    link = Link(mirror_url)
    options = _watch_options(root, out, opening, primary, f"{mirror}={link.url}")
    start = lambda: [
        subprocess.Popen(go_live.watch_command(options, name, source)) for name in TRACKS
    ]
    interrupted, longest, watchers = [], 0.9, []
    monitor = Monitor()
    monitor.start()
    try:
        while len(interrupted) < kills or interrupted[-1] == 0 and len(interrupted) < 3 * kills:
            watchers = start()
            if len(interrupted) % 5 == 4:
                link.cut(0.5)
            time.sleep(chance.uniform(0.02, longest))
            for watcher in watchers:
                # One that already published everything has ended by itself.
                assert watcher.poll() in (None, 0)
                watcher.kill()
            for watcher in watchers:
                watcher.wait()
            interrupted.append(sum(len(_complete_lines(out, name)) for name in TRACKS))
            if interrupted[-1] == (interrupted[-2:-1] or [0])[0]:
                # A busy computer needs longer than this before it publishes anything.
                longest = min(longest * 1.2, 10.0)
        watchers = start()
        assert [watcher.wait(timeout=300) for watcher in watchers] == [0] * len(TRACKS)
    finally:
        _end(*watchers)
        monitor.stop()
    rows = _check_evidence(out, segments, opening)
    assert all(len(row["operators"]) == 2 for row in rows)
    expected = playback._reference(ffmpeg, root, source, segments)
    readback = {
        name: _record(root, _pins(opening, publisher, url), name, segments, expected)
        for name, url in (("first", primary_url), ("mirror", mirror_url))
    }
    report = {"seed": seed, "kills": len(interrupted), "published_after_each_kill": interrupted,
              "fragments": len(rows), "resources": monitor.report(), "readback": readback}
    report["script"] = _crash_script(root, chance, link, options, segments)
    report["script"]["readback"] = {
        name: _record(root, _pins(opening, publisher, url), f"{name}-all",
                      report["script"]["segments"], None)
        for name, url in (("first", primary_url), ("mirror", mirror_url))
    }
    _save(root, "crash", report, {"rows": rows})
    assert hit_running_publication(interrupted, len(rows)), interrupted


def _watch_options(root: Path, out: Path, opening: str, primary: str,
                   mirror: str) -> argparse.Namespace:
    """Options of go_live.watch_command for watchers that a phase starts by itself."""
    return argparse.Namespace(
        out_dir=out, iroha=shutil.which("iroha"), config=root / "client.toml",
        event_id="demo-event", stream_id="demo-stream", stream_transaction_hash=opening,
        operator_public_key=primary, checkpoint_segments=4, no_audio=False,
        mirror=[mirror], min_operators=None, keep=None, watch=[],
    )


def _crash_script(root: Path, chance: random.Random, link: Link, options: argparse.Namespace,
                  before: int) -> dict:
    """Continue the stream with go_live.py, which is killed while it starts new runs.

    Local media is deleted on the way, and one operator is enough to go on.
    """
    out, keep = options.out_dir, 4
    base = [
        *_go_live(root, options.stream_transaction_hash, options.operator_public_key,
                  options.mirror[0], options.checkpoint_segments),
        "--min-operators", "1", "--keep", str(keep),
    ]
    published, killed, script = [], 0, None
    try:
        for round_ in range(6):
            script = subprocess.Popen(base + ["--test-pattern", "--live"])
            if round_ % 2:
                link.cut(1.0)
            time.sleep(chance.uniform(2.5, 6.0))
            assert script.poll() is None
            script.kill()
            script.wait()
            # Every second time the watchers outlive the script and the next ones take over.
            if round_ % 2:
                killed += _kill_watchers(out)
            published.append(sum(len(_complete_lines(out, name)) for name in TRACKS))
        _run(base + ["--finish"], timeout=600)
    finally:
        _end(script)
    assert killed >= len(TRACKS), f"only {killed} watchers were running when they were killed"
    counts = {len(_complete_lines(out, name)) for name in TRACKS}
    assert len(counts) == 1, "the tracks have different lengths"
    segments = counts.pop()
    assert segments > before
    rows = _check_evidence(out, segments, options.stream_transaction_hash)
    # Both operators received everything, although one was enough to go on.
    assert all(len(row["operators"]) >= 1 for row in rows)
    for name in TRACKS:
        assert len(list((out / name).rglob("*.car"))) == keep
    assert not [path for path in out.glob("source/*/*/*.m4s") if path.parts[-3] != "0"]
    return {"segments": segments, "watchers_killed": killed,
            "published_after_each_kill": published}


def _operator(root: Path, opening: str, publisher: str, primary: str, primary_url: str,
              mirror: str, mirror_url: str, *stores: str) -> None:
    """Publish to both operators while the Rust test kills the second one again and again."""
    segments = 40
    monitor = Monitor({f"operator_{i}": Path(store) for i, store in enumerate(stores)})
    monitor.start()
    try:
        _run([
            *_go_live(root, opening, primary, f"{mirror}={mirror_url}"),
            "--test-pattern", "--live", "--segments", str(segments),
        ], timeout=1500)
    finally:
        monitor.stop()
    (root / "published").touch()
    kills = root / "kills"
    deadline = time.monotonic() + 300
    while not kills.exists():
        assert time.monotonic() < deadline, "the second operator did not come back"
        time.sleep(0.1)
    rows = _check_evidence(root / "live", segments, opening)
    assert all(len(row["operators"]) == 2 for row in rows)
    expected = playback._reference(shutil.which("ffmpeg"), root, playback._source(root / "live"),
                                   segments)
    delays = [(row["published_unix_ms"] - row["wallclock_unix_ms"]) / 1_000 for row in rows]
    # The fragments that the second operator had stored at each kill.
    stored = [int(count) for count in kills.read_text().split(",")]
    report = {
        "segments": segments, "stored_at_each_kill": stored, "fragments": len(rows),
        "signed_to_published_s": percentiles(delays), "resources": monitor.report(),
        "readback": {
            name: _record(root, _pins(opening, publisher, url), name, segments, expected)
            for name, url in (("first", primary_url), ("mirror", mirror_url))
        },
    }
    _save(root, "operator", report, {"rows": rows, "samples": monitor.samples})
    assert hit_running_publication(stored, len(rows)), stored


def levels_off(sizes: List[float]) -> bool:
    """Whether the second half of a run needed hardly more space than the first half."""
    half = len(sizes) // 2
    return half >= 5 and max(sizes[half:]) <= 1.25 * max(sizes[:half])


def _bounded(root: Path, opening: str, publisher: str, primary: str, primary_url: str,
             mirror: str, mirror_url: str, *stores: str) -> None:
    """Follow a stream that is much longer than the retention of its operators."""
    segments = int(os.environ.get("IROHA_TAIKAI_LIVE_SEGMENTS", "75"))
    hls = root / "viewer"
    names = [f"operator_{i}" for i in range(len(stores))]
    monitor = Monitor({"publisher": root / "live", "viewer": hls,
                       **{name: Path(store) for name, store in zip(names, stores)}}, disk_every=2)
    monitor.start()
    publisher_process = subprocess.Popen([
        *_go_live(root, opening, primary, f"{mirror}={mirror_url}"), "--keep", str(WINDOW),
        "--test-pattern", "--live", "--segments", str(segments), "--",
        "--da-hot-retention-secs", "20", "--da-cold-retention-secs", "20",
    ])
    viewer = subprocess.Popen(
        _pins(opening, publisher, primary_url, mirror_url) + [
            "--hls-out", str(hls), "--summary-out", str(root / "viewer.json"),
            "--live-window", str(WINDOW), "--exit-after-idle", "20",
        ],
        text=True, stdout=subprocess.PIPE,
    )
    _end_with(publisher_process, viewer)
    try:
        shown = viewer.communicate(timeout=segments * SLOT + 600)[0].splitlines()
        assert publisher_process.poll() in (None, 0), "the publisher failed"
        assert viewer.returncode == 0
        assert publisher_process.wait(timeout=600) == 0
    finally:
        monitor.stop()
        _end(viewer, publisher_process)
    rows = _check_evidence(root / "live", segments, opening)
    summary = json.loads((root / "viewer.json").read_text())
    sizes = {name: [s["disk_bytes"][name] for s in monitor.samples if "disk_bytes" in s]
             for name in ["publisher", *names]}
    end = max(row["published_unix_ms"] for row in rows) / 1_000
    live = {name: [s["disk_bytes"][name] for s in monitor.samples
                   if "disk_bytes" in s and s["time"] <= end] for name in names}
    # The publisher keeps its newest media, and the evidence of every fragment.
    media = [path for name in TRACKS for path in (root / "live" / name).rglob("*.car")]
    # The signed request of a fragment holds its media once more, and is deleted with it.
    requests = list((root / "live").rglob("*.request.norito"))
    evidence = tree_bytes(root / "live") - sum(
        path.stat().st_blocks * 512 for path in [*media, *requests])
    report = {
        "segments": segments, "seconds": segments * SLOT, "retention_s": 20, "viewer": summary,
        "media_bytes": sum(row["car_size_bytes"] for row in rows),
        "operator_peak_bytes": {name: max(values) for name, values in live.items()},
        "publisher_media_files": len(media),
        "publisher_evidence_bytes_per_fragment": evidence / len(rows),
        "resources": monitor.report(),
    }
    _save(root, "bounded", report, {"disk_bytes": sizes, "rows": rows, "samples": monitor.samples})
    assert summary["slots"] == len(shown) == segments and summary["gaps"] == 0, summary
    assert summary["fragments"] == segments * len(TRACKS), summary
    assert all(levels_off(values) for values in live.values()), live
    assert len(media) == len(requests) == WINDOW * len(TRACKS), (media, requests)
    assert evidence < MAX_EVIDENCE_BYTES * len(rows), report


FULL_DISK = """The full-disk rehearsal needs two small file systems. On macOS:

  hdiutil create -size 6g -type SPARSE -fs APFS -volname taikai-peers /tmp/taikai-peers
  hdiutil create -size 600m -type SPARSE -fs APFS -volname taikai-publisher /tmp/taikai-publisher
  hdiutil attach /tmp/taikai-peers.sparseimage
  hdiutil attach /tmp/taikai-publisher.sparseimage

Set TEST_NETWORK_TMP_DIR to a directory on the first one and IROHA_TAIKAI_PUBLISHER_DIR to a
directory on the second one. On Linux, two tmpfs mounts of these sizes do the same."""


def _fill(directory: Path, keep_free: int) -> Path:
    """Leave `keep_free` bytes to other files of a small file system. A second call also
    takes what became free since the first one."""
    assert shutil.disk_usage(directory).total <= 8 << 30, FULL_DISK
    ballast, block = directory / "ballast", 4 << 20
    with ballast.open("ab", buffering=0) as file:
        while block >= 4096 and (free := shutil.disk_usage(directory).free) > keep_free:
            try:
                file.write(bytes(min(block, free - keep_free)))
            except OSError as error:
                assert error.errno == errno.ENOSPC
                # Smaller files may still find room.
                block //= 2
    return ballast


def _disk(root: Path, opening: str, publisher: str, primary: str, primary_url: str,
          mirror: str, mirror_url: str, *stores: str) -> None:
    """Operators without space refuse media until there is room. A publisher without space
    stops and continues later. Neither loses or repeats a fragment."""
    assert os.environ.get("IROHA_TAIKAI_PUBLISHER_DIR"), FULL_DISK
    segments, ffmpeg = 24, shutil.which("ffmpeg")
    os.umask(0o077)
    out = Path(os.environ["IROHA_TAIKAI_PUBLISHER_DIR"]).resolve() / f"live-{os.getpid()}"
    out.mkdir(mode=0o700)
    source = root / "source"
    playback.ENCODER.encode(ffmpeg, None, segments, source)
    options = _watch_options(root, out, opening, primary, f"{mirror}={mirror_url}")
    logs = {name: root / f"{name}.log" for name in TRACKS}

    def start() -> list:
        watchers = []
        for name, log in logs.items():
            with log.open("a") as file:
                watchers.append(subprocess.Popen(
                    go_live.watch_command(options, name, source), stdout=file,
                    stderr=subprocess.STDOUT))
        return watchers

    def until(condition: Callable[[], bool], what: str) -> None:
        deadline = time.monotonic() + 300
        while not condition():
            assert time.monotonic() < deadline, f"timed out waiting until {what}"
            time.sleep(0.05)

    said = lambda text: any(text in log.read_text() for log in logs.values())
    published = lambda: sum(len(_complete_lines(out, name)) for name in TRACKS)

    monitor, watchers, ballasts = Monitor(), [], []
    monitor.start()
    try:
        # Paid media leaves 2 GiB to the blocks and the state of a node. The stores of all test
        # peers share one file system.
        ballasts.append(Path(stores[0]) / "ballast")
        _fill(Path(stores[0]), 1 << 30)
        watchers = start()
        until(lambda: said("paid media leaves"), "an operator reports its full disk")
        time.sleep(3)
        assert published() == 0 and all(watcher.poll() is None for watcher in watchers)
        ballasts[0].unlink()
        refilled = time.monotonic()
        until(lambda: published() >= 6, "publication continues by itself")
        resumed = time.monotonic() - refilled

        # The watchers also delete files, so the disk is filled again until one of them stops.
        ballasts.append(out / "ballast")
        until(lambda: _fill(out, 0) and any(watcher.poll() is not None for watcher in watchers),
              "the full disk stops the publisher")
        _end(*watchers)
        codes, interrupted = [watcher.returncode for watcher in watchers], published()
        ballasts[1].unlink()
        assert any(code > 0 for code in codes), codes
        assert interrupted < segments * len(TRACKS), interrupted
        assert said("No space left on device"), "the publisher does not name the cause"

        watchers = start()
        assert [watcher.wait(timeout=300) for watcher in watchers] == [0] * len(TRACKS)
        monitor.stop()
        rows = _check_evidence(out, segments, opening)
        assert all(len(row["operators"]) == 2 for row in rows)
        expected = playback._reference(ffmpeg, root, source, segments)
        report = {
            "fragments": len(rows), "resumed_after_s": resumed,
            "published_before_publisher_was_full": interrupted, "resources": monitor.report(),
            "readback": {
                name: _record(root, _pins(opening, publisher, url), name, segments, expected)
                for name, url in (("first", primary_url), ("mirror", mirror_url))
            },
        }
        _save(root, "disk", report,
              {"rows": rows, "logs": {name: path.read_text() for name, path in logs.items()}})
    except BaseException:
        for name, path in logs.items():
            print(f"{name}: {path.read_text()[-4000:] if path.exists() else ''}", flush=True)
        raise
    finally:
        _end(*watchers)
        for ballast in ballasts:
            if ballast.exists():
                ballast.unlink()
        shutil.rmtree(out)


def _kill_watchers(out: Path) -> int:
    """Kill the watchers of this rehearsal, whose script is already dead, and count them."""
    listing = subprocess.check_output(["ps", "-axo", "pid=,command="], text=True,
                                      errors="replace")
    killed = 0
    for line in listing.splitlines():
        pid, command = line.split(None, 1)
        if " taikai ingest watch " in command and str(out) in command:
            try:
                os.kill(int(pid), signal.SIGKILL)
                killed += 1
            except ProcessLookupError:
                pass
    return killed


def _complete_lines(root: Path, name: str) -> list:
    """Summary lines of a watcher that may have died while it wrote the last one."""
    path = root / f"{name}.ndjson"
    return path.read_text().split("\n")[:-1] if path.exists() else []


def test_delays_and_backlog_follow_the_fragment_times() -> None:
    assert percentiles([3, 1, 2]) == {"p50": 2, "p95": 3, "max": 3}
    assert percentiles(list(range(1, 101))) == {"p50": 50, "p95": 95, "max": 100}
    assert growth([1, 1, 5, 5, 5, 5, 4, 4]) == 3
    assert peak_backlog([0, 1, 2, 3], [1.5, 2.5, 2.6, 4]) == 2
    rows = [
        {"rendition_id": track, "sequence": k, "wallclock_unix_ms": int((100 + (k + 1) * SLOT) * 1000) + 50,
         "ingest_latency_ms": 50, "published_unix_ms": int((100 + (k + 1) * SLOT) * 1000) + 250}
        for track in TRACKS for k in range(8)
    ]
    slots = [{"sequence": k, "at": 100 + (k + 1) * SLOT + 0.5} for k in range(8)]
    report = analyse(rows, slots)
    assert report["closed_to_signed_s"]["max"] == pytest.approx(0.05)
    assert report["signed_to_published_s"]["max"] == pytest.approx(0.2)
    assert report["closed_to_playlist_s"]["p50"] == pytest.approx(0.5)
    assert report["closed_to_playlist_s"]["growth"] == pytest.approx(0)
    assert report["first_picture_to_playlist_s"]["max"] == pytest.approx(SLOT + 0.5)
    assert report["encoder_lag_s"]["max"] == pytest.approx(0)
    assert report["peak_backlog_fragments"] == len(TRACKS)
    assert report["simulated_player"] == {"buffered_slots": 3, "stalls": 0, "stalled_s": 0}


def test_a_pause_or_a_fault_after_the_end_fails_the_live_run() -> None:
    def report(late: float = 0.0, publishing: bool = True, standstill: float = 0.4) -> dict:
        rows = [
            {"rendition_id": track, "sequence": k, "wallclock_unix_ms": int((100 + (k + 1) * SLOT) * 1000),
             "ingest_latency_ms": 0, "published_unix_ms": int((100 + (k + 1) * SLOT) * 1000) + 200}
            for track in TRACKS for k in range(48)
        ]
        slots = [{"sequence": k, "at": 100 + (k + 1) * SLOT + 0.5} for k in range(48)]
        # Everything after slot 14 is late until the viewer has caught up.
        for slot in slots[14:]:
            slot["at"] = max(slot["at"], slots[13]["at"] + late)
        return {**analyse(rows, slots), "events": [{"publishing": publishing}] * 4,
                "player": {"longest_standstill_s": standstill, "max_lag_s": 0.2},
                "media_bytes": 2, "resources": {
                    "disk_bytes": {"viewer": {"end": 1}}, "load_1m": {"max": 77.5},
                    "swap_mib": {"peak": 0}, "cpus": 8}}

    check_live(report())
    with pytest.raises(AssertionError):
        check_live(report(publishing=False))
    with pytest.raises(AssertionError, match="77.5"):
        check_live(report(late=25))
    # A fragment can be on time for the limit above and still empty the buffer.
    with pytest.raises(AssertionError, match="stalls"):
        check_live(report(late=5.5))
    with pytest.raises(AssertionError, match="longest_standstill_s"):
        check_live(report(standstill=SLOT))


def test_storage_that_keeps_growing_is_not_bounded() -> None:
    assert levels_off([1, 5, 9, 10, 10, 10, 11, 10, 12, 10])
    assert not levels_off([10] * 8)
    assert not levels_off(list(range(1, 21)))


def test_damage_hits_one_data_shard_of_every_fragment(tmp_path: Path) -> None:
    for ticket in ("aa/aa01", "ab/ab02", "ac/ac03"):
        source = tmp_path / "artifacts" / ticket / "source"
        source.mkdir(parents=True)
        for index in range(2):
            (source / f"chunk_0000{index}.bin").write_bytes(b"shard")
    assert _damage(tmp_path) == 3
    shards = [path.read_bytes() for path in sorted(tmp_path.rglob("chunk_00000.bin"))]
    assert shards == [b"rhard", b"rhard"]
    assert all(path.read_bytes() == b"shard" for path in tmp_path.rglob("chunk_00001.bin"))


def test_a_large_disk_is_never_filled(tmp_path: Path) -> None:
    if shutil.disk_usage(tmp_path).total <= 8 << 30:
        pytest.skip("this file system is small")
    with pytest.raises(AssertionError, match="hdiutil"):
        _fill(tmp_path, 0)
    assert not list(tmp_path.iterdir())


def test_a_small_disk_is_filled_up_to_the_last_block(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    size = [(9 << 20) + 5_000]
    taken = lambda: sum(path.stat().st_size for path in tmp_path.iterdir())
    usage = lambda _: argparse.Namespace(total=1 << 30, free=size[0] - taken())
    monkeypatch.setattr(shutil, "disk_usage", usage)
    assert _fill(tmp_path, 1 << 20) == tmp_path / "ballast" and usage(None).free == 1 << 20
    # Another program deleted something.
    size[0] += 12_345
    _fill(tmp_path, 0)
    assert usage(None).free == 0


def test_a_program_gets_time_to_stop_its_children(tmp_path: Path) -> None:
    ready, ended = tmp_path / "ready", tmp_path / "ended"
    code = ("import pathlib, signal, sys, time\n"
            "def stop(*_): pathlib.Path(sys.argv[2]).touch(); sys.exit(1)\n"
            "signal.signal(signal.SIGTERM, stop)\n"
            "pathlib.Path(sys.argv[1]).touch()\n"
            "time.sleep(120)\n")
    process = subprocess.Popen([sys.executable, "-c", code, str(ready), str(ended)])
    while not ready.exists():
        assert process.poll() is None
        time.sleep(0.02)
    _end(process, None)
    assert ended.exists() and process.returncode == 1
    with pytest.raises(AssertionError):
        _run([sys.executable, "-c", "raise SystemExit(3)"], timeout=60)


def test_kills_count_only_while_something_is_published() -> None:
    assert hit_running_publication([0, 0, 4, 9, 9, 17, 36], 36)
    assert not hit_running_publication([0, 0, 4, 9, 9, 36], 36)


def test_swap_is_read_on_both_systems() -> None:
    assert swap_mib("total = 4096.00M  used = 3123.25M  free = 972.75M  (encrypted)") == 3123.25
    linux = "MemFree:   7 kB\nSwapCached:   1 kB\nSwapTotal:   4096 kB\nSwapFree:   1024 kB\n"
    assert swap_mib(linux) == 3.0
    assert _swap() >= 0


def test_a_late_fragment_stalls_a_player_once_its_buffer_is_empty() -> None:
    assert stalls([0, 1, 2, 3, 4, 5], slot=1) == []
    # Three slots are buffered at 2, so slot 3 is due at 5.
    assert stalls([0, 1, 2, 5, 5.5, 6], slot=1) == []
    assert stalls([0, 1, 2, 7, 7, 7, 7], slot=1) == [2]
    assert stalls([0, 1, 2, 7, 9.5, 9.5], slot=1) == [2, 1.5]


def test_player_output_must_continue_the_encoded_frames() -> None:
    text = "#dimensions 0: 854x480\n#sample_rate 1: 48000\n" + "".join(
        f"0, {k}, {k}, 1, 9, v{k}\n1, {k * 1024}, {k * 1024}, 1024, 9, s{k}\n" for k in range(4)
    )
    assert player_tracks(text) == {"854x480": ["v0", "v1", "v2", "v3"], "sound": ["s0", "s1", "s2", "s3"]}
    with pytest.raises(AssertionError, match="854x480 skips to 9"):
        player_tracks(text + "0, 9, 9, 1, 9, v9\n")
    encoded = [f"f{k}" for k in range(8)]
    assert follows(encoded[4:], encoded, 4) and follows(["other", *encoded[5:]], encoded, 4)
    assert not follows(encoded[3:], encoded, 4)
    assert not follows([*encoded[4:7], "other"], encoded, 4)
    assert not follows(encoded + encoded, encoded, 4)
    progress = [(0, 0.0), (1, 1.0), (4, 1.0), (5, 2.5)]
    # The wait for the end of the playlist is no standstill.
    report = lag([*progress, (6, 3.0), (30, 3.0)], until=5)
    assert report == {"played_s": 2.5, "max_lag_s": 3.0, "longest_standstill_s": 3}


def test_processes_are_grouped_below_the_test() -> None:
    assert cpu_seconds("01:02.50") == 62.5
    assert cpu_seconds("2-01:00:01") == 2 * 86_400 + 3_601
    listing = "\n".join([
        " 10 1 2048 0:01.00 /bin/cargo", " 11 10 1024 0:02.00 /x/iroha3d",
        " 12 11 2048 0:03.00 /x/my tool", " 13 1 1 0:00.00 /x/iroha3d",
    ])
    assert processes(listing, 10) == {11: ("iroha3d", 1, 2.0), 12: ("my tool", 2, 3.0)}


def test_a_cut_link_drops_and_a_slow_link_delays_answers() -> None:
    import socket
    from urllib.request import urlopen
    from http.server import BaseHTTPRequestHandler, HTTPServer

    class Answer(BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            self.send_response(200)
            self.send_header("Content-Length", "2")
            self.end_headers()
            self.wfile.write(b"ok")

        def log_message(self, *_: object) -> None:
            pass

    server = HTTPServer(("127.0.0.1", 0), Answer)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    link = Link(f"http://127.0.0.1:{server.server_port}/")
    fetch = lambda: urlopen(link.url, timeout=5).read()
    assert fetch() == b"ok"
    link.slow(0.3, 30)
    started = time.monotonic()
    assert fetch() == b"ok" and time.monotonic() - started >= 0.3
    link.delay = 0.0
    idle = socket.create_connection(("127.0.0.1", int(link.url.rsplit(":", 1)[1])))
    idle.settimeout(5)
    time.sleep(0.2)
    link.cut(0.5)
    with pytest.raises(OSError):
        if idle.recv(1) == b"":
            raise ConnectionResetError
    with pytest.raises(OSError):
        fetch()
    time.sleep(0.6)
    assert fetch() == b"ok"
    server.shutdown()


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    phase, directory, *rest = sys.argv[1:]
    try:
        {"live": _live, "crash": _crash, "operator": _operator, "bounded": _bounded,
         "disk": _disk}[phase](Path(directory).resolve(), *rest)
    finally:
        # Only a script that had to be killed leaves watchers behind.
        _kill_watchers(Path(directory).resolve())
