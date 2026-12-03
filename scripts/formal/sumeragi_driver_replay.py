#!/usr/bin/env python3
"""Replay Rust node timeout persistence, vote quorum formation and certified block application in Lean."""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"


def replay(path: Path | None, generate: bool, *, votes: Path | None = None, application: Path | None = None) -> None:
    cases = [
        (path, "SUMERAGI_LEAN_DRIVER_TRACE", "DriverReplay", "node driver"),
        (votes, "SUMERAGI_LEAN_VOTE_TRACE", "VoteReplay", "received vote"),
        (application, "SUMERAGI_LEAN_APPLY_TRACE", "ApplyReplay", "certified block application"),
    ]
    selected = [case for case in cases if case[0] is not None]
    if not selected:
        raise ValueError("At least one replay capture is required")
    env = dict(os.environ)
    for capture, key, _, _ in selected:
        if generate and capture.exists():
            raise FileExistsError(capture)
        env[key] = str(capture.resolve())
    if generate:
        subprocess.run(
            ["cargo", "test", "--locked", "-p", "iroha_core", "--test", "sumeragi_driver_replay"],
            cwd=ROOT, env=env, check=True,
        )
    for capture, _, _, label in selected:
        if not capture.is_file() or not capture.stat().st_size:
            raise SystemExit(f"Missing Sumeragi {label} trace at {capture}")
    subprocess.run(["lake", "build", *[f"Sumeragi.{module}" for _, _, module, _ in selected]],
                   cwd=LEAN, check=True)
    for _, _, module, label in selected:
        subprocess.run(["lake", "env", "lean", f"tools/Sumeragi{module}.lean"], cwd=LEAN, env=env, check=True)
        print(f"Lean verified the Sumeragi {label} replay.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--capture", type=Path, help="recheck a saved timeout persistence trace")
    parser.add_argument("--vote-capture", type=Path, help="recheck a saved incoming vote and QC trace")
    parser.add_argument("--apply-capture", type=Path, help="recheck a saved CommitQC, body and BlockApplied trace")
    args = parser.parse_args()
    if any((args.capture, args.vote_capture, args.apply_capture)):
        replay(args.capture, False, votes=args.vote_capture, application=args.apply_capture)
    else:
        with tempfile.TemporaryDirectory(prefix="sumeragi-driver-") as directory:
            replay(Path(directory) / "driver.trace", True, votes=Path(directory) / "votes.trace",
                   application=Path(directory) / "apply.trace")


if __name__ == "__main__":
    main()
