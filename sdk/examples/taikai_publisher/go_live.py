#!/usr/bin/env python3
"""Encode a source and publish every rendition of it to a paid Taikai stream.

Open the stream once with `iroha app taikai open-stream` and pass its transaction hash.
To continue after an interruption, run the same command again. Fragments that were
already encoded are published first, and nothing is paid for twice. A file starts from its
beginning again. To publish only what is left, and to deliver what an operator still
misses, pass --finish instead of the input. Every stream needs its own --out-dir.
"""

from __future__ import annotations

import argparse
import fcntl
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path
from typing import IO

from encode_cmaf import add_source_arguments, encode, finish, renditions, watch_args


def watch_command(
    args: argparse.Namespace, name: str, source: Path, last: bool = True,
) -> list[str]:
    """The complete `iroha` command that publishes one rendition of an encoder run."""
    root = args.out_dir
    command = [
        args.iroha, "--config", str(args.config), "app", "taikai", "ingest", "watch",
        "--event-id", args.event_id, "--stream-id", args.stream_id,
        "--stream-transaction-hash", args.stream_transaction_hash,
        "--publish-da", "--operator-public-key", args.operator_public_key,
        "--da-journal-dir", str(root / "journal"), "--output-root", str(root / name),
        "--summary-out", str(root / f"{name}.ndjson"), "--end-file", str(source / "end"),
        "--checkpoint-segments", str(args.checkpoint_segments),
        "--checkpoint-renditions", ",".join(renditions(not args.no_audio)),
        *watch_args(name, source),
    ]
    for mirror in args.mirror:
        command.extend(["--mirror", mirror])
    if args.min_operators is not None:
        command.extend(["--min-operators", str(args.min_operators)])
    if not last and args.min_operators is not None:
        # The next watcher also delivers what an optional operator still misses. Waiting
        # for that operator here would hold back the live picture.
        command.append("--more-follows")
    if args.keep is not None:
        command.extend(["--keep-media", str(args.keep), "--delete-source"])
    return command + args.watch


class Track:
    """Publishes one rendition of every encoder run, oldest run first.

    `behind` is a published run after which an optional operator may still miss fragments.
    The watcher of any later run delivers them. Without one, `behind` gets a last watcher.
    """

    def __init__(
        self, args: argparse.Namespace, name: str, runs: list[Path], behind: Path | None,
    ) -> None:
        self.args, self.name, self.runs, self.behind = args, name, list(runs), behind
        self.watcher: subprocess.Popen | None = None
        self.last = True
        self.failed = False

    def advance(self) -> bool:
        """Start the next watcher when it is due. Returns whether publication can go on."""
        if self.watcher is not None and (code := self.watcher.poll()) is not None:
            self.watcher = None
            self.failed = code != 0
            if not self.failed:
                run = self.runs.pop(0)
                self.behind = None if self.last else run
        while self.watcher is None and not self.failed:
            if not self.runs and self.behind is not None:
                self.runs, self.behind = [self.behind], None
            if not self.runs:
                break
            run = self.runs[0]
            # The first fragment brings the initialization segment. Both arrive together.
            if (run / self.name / "init.mp4").is_file():
                self.last = len(self.runs) == 1
                # Ctrl-C ends the encoder. The watchers then publish what it finished.
                self.watcher = subprocess.Popen(
                    watch_command(self.args, self.name, run, last=self.last),
                    start_new_session=True,
                )
            elif (run / "end").is_file():
                self.runs.pop(0)
            else:
                break
        return not self.failed


def claim(directory: Path) -> IO[str]:
    """Refuse a second start, which would end the encoder of the first one.

    Python does not pass this file on to child processes. The lock is therefore free again
    when this script ends, even if a watcher outlives it.
    """
    lock = (directory / "go_live.lock").open("w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        lock.close()
        raise ValueError(f"go_live.py already publishes from {directory}") from None
    return lock


def transaction_hash(text: str) -> str:
    """Find a cut or mistyped hash before this directory belongs to it."""
    if not re.fullmatch("[0-9a-fA-F]{64}", text):
        raise argparse.ArgumentTypeError("a transaction hash has 64 hexadecimal digits")
    return text


def bind(directory: Path, stream: str) -> None:
    """Keep one stream per directory. What another stream left there belongs to that one."""
    saved = directory / "stream"
    if not saved.exists():
        partial = directory / "stream.partial"
        partial.write_text(stream + "\n")
        partial.replace(saved)
    known = saved.read_text().strip()
    if known.lower() != stream.lower():
        raise ValueError(f"{directory} belongs to the stream {known}. "
                         "Use a new --out-dir for another stream")


def publish(args: argparse.Namespace) -> int:
    args.out_dir = args.out_dir.resolve()
    args.config = args.config.resolve(strict=True)
    # `iroha` reads and writes only where no other user can change anything.
    os.umask(0o077)
    args.out_dir.mkdir(parents=True, exist_ok=True)
    args.out_dir.chmod(0o700)
    with claim(args.out_dir):
        bind(args.out_dir, args.stream_transaction_hash)
        return publish_claimed(args)


def publish_claimed(args: argparse.Namespace) -> int:
    source = args.out_dir / "source"
    source.mkdir(exist_ok=True)
    audio = not args.no_audio

    # Whatever an earlier run encoded is published first. Skipping a file of one track
    # would shift that track against the others for the rest of the stream.
    runs = sorted((run for run in source.iterdir() if run.name.isdigit()),
                  key=lambda run: int(run.name))
    following = [finish(run, int(run.name), audio) for run in runs]
    # Watchers take file names in increasing order. The clock keeps them readable.
    # A run that was killed before its first fragment used up only its directory name.
    first = max([int(time.time()), *following, *(int(run.name) + 1 for run in runs)])
    current = source / str(first)
    unpublished = [run for run in runs if not (run / "published").exists()]
    published = [run for run in runs
                 if run not in unpublished and any(run.glob("*/init.mp4"))]
    planned = unpublished if args.finish else [*unpublished, current]
    behind = published[-1] if published else None
    tracks = [Track(args, name, planned, behind) for name in renditions(audio)]
    status = 0

    def running() -> bool:
        going = all([track.advance() for track in tracks])
        for run in unpublished:
            if not any(run in track.runs for track in tracks):
                (run / "published").touch()
        return going

    try:
        try:
            if not args.finish:
                encode(args.ffmpeg, args.input, args.segments, current, audio=audio,
                       live=args.live, listen=args.listen, first=first, running=running)
        except KeyboardInterrupt:
            print("Stopping. The remaining fragments are being published.", file=sys.stderr)
        except (OSError, ValueError) as error:
            print(f"{error}\nThe complete fragments are being published.", file=sys.stderr)
            status = 1
        if current.exists():
            # A second Ctrl-C can interrupt the encoder while it ends.
            finish(current, first, audio)
            unpublished.append(current)
        elif not args.finish:
            # The encoder never started.
            for track in tracks:
                track.runs.remove(current)
        # A rendition waits for its siblings at a checkpoint, so one failure ends all.
        while running() and any(track.runs for track in tracks):
            time.sleep(0.1)
    finally:
        # Each watcher can resume from its journal at any point.
        for track in tracks:
            if track.watcher is not None:
                track.watcher.terminate()
                track.watcher.wait()
    if any(track.runs for track in tracks):
        print("Publication stopped. Run the same command again to continue the stream, or with "
              "--finish instead of the input to publish only what is left.", file=sys.stderr)
        return 1
    return status


def interrupt(*_: object) -> None:
    raise KeyboardInterrupt


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--config", type=Path, default=Path("client.toml"),
                        help="iroha client configuration of the account that opened the stream")
    parser.add_argument("--event-id", required=True)
    parser.add_argument("--stream-id", required=True)
    parser.add_argument("--stream-transaction-hash", required=True, metavar="HASH",
                        type=transaction_hash)
    parser.add_argument("--operator-public-key", required=True, metavar="KEY",
                        help="receipt key of the Torii operator in the client configuration")
    parser.add_argument("--mirror", action="append", default=[], metavar="KEY=URL",
                        help="store every fragment at this operator too, repeat for more")
    parser.add_argument("--min-operators", type=int, metavar="COUNT",
                        help="go on while this many operators hold each fragment, default all")
    parser.add_argument("--checkpoint-segments", type=int, default=15, metavar="COUNT")
    parser.add_argument("--out-dir", type=Path, required=True,
                        help="journal and evidence of this one stream")
    parser.add_argument("--iroha", default="iroha", help="iroha executable")
    parser.add_argument("--keep", type=int, metavar="COUNT",
                        help="keep local media of only the newest COUNT fragments per track")
    add_source_arguments(parser).add_argument(
        "--finish", action="store_true",
        help="encode nothing, only publish what earlier runs left in --out-dir")
    parser.add_argument("watch", nargs="*", metavar="-- WATCH_OPTION",
                        help="further options of `iroha app taikai ingest watch`")
    args = parser.parse_args()
    for ending in (signal.SIGTERM, signal.SIGHUP):
        # `nohup` ignores SIGHUP so that the broadcast outlives the terminal.
        if signal.getsignal(ending) != signal.SIG_IGN:
            signal.signal(ending, interrupt)
    try:
        return publish(args)
    except KeyboardInterrupt:
        print("Stopped. Run the same command again to continue.", file=sys.stderr)
        return 130
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    raise SystemExit(main())
