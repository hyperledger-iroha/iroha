#!/usr/bin/env python3
"""Verify direct proposer inputs, the retained governance floor and public beacon.

Use only with the pinned H22416 continuation and original H1–21669 archive.
The verifier has no network access. It emits aggregate facts or a refusal.
"""
import argparse
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rustc", type=Path, required=True)
    parser.add_argument("--debug", type=Path, required=True)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True, help="Restricted directory containing the original H22411 rows")
    parser.add_argument("--history", type=Path, required=True, help="Raw H22410 and H22411 directory")
    parser.add_argument("--following", type=Path, required=True, action="append",
                        help="One original proof per height from H22412 to H22416")
    parser.add_argument("--proof", type=Path, required=True,
                        help="Restricted two-row H22416 state proof")
    args = parser.parse_args()
    os.umask(0o077)
    proof = args.proof.absolute()
    evidence = args.evidence.absolute()
    if not evidence.is_dir() or evidence.is_symlink() or evidence.stat().st_mode & 0o077:
        parser.error("expected a restricted evidence directory")
    if len(args.following) != 5:
        parser.error("expected exactly five continuation proofs")
    if not proof.is_file() or proof.is_symlink() or proof.stat().st_mode & 0o077:
        parser.error("expected a restricted regular file")
    replay = runpy.run_path(str(HERE / "replay.py"))
    with tempfile.TemporaryDirectory(prefix="taira-parliament-admission-") as folder:
        work = Path(folder)
        binary = replay["build"](work, args.rustc.absolute(), args.debug.absolute())
        result = subprocess.run(
            [binary, "--check-authority", args.archive.absolute(), proof, evidence,
             args.history.absolute(), *(edge.absolute() for edge in args.following)],
            cwd=work, stdout=subprocess.PIPE, env={"TMPDIR": str(work), "RUST_BACKTRACE": "0"},
            timeout=3600, check=True,
        )
        print(json.dumps(json.loads(result.stdout), sort_keys=True, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"Historical authority verification refused ({type(error).__name__})")

