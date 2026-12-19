#!/usr/bin/env python3
"""Replay two four-validator Sumeragi Core executions in the Lean kernel.

Requires Python 3.11+, Cargo, Lake, and the repository's pinned Rust and Lean
toolchains on PATH. The default run writes both captures to a fresh temporary
directory. --captures checks existing files. No environment setup is required.
"""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"
TEST = "machine::tests::lean_trace::core_trace_conforms_to_sumeragi_model"


def replay(restart: Path, silent: Path, *, generate: bool) -> None:
    env = dict(
        os.environ,
        SUMERAGI_LEAN_TRACE_OUT=str(restart.resolve()),
        SUMERAGI_LEAN_SILENT_OUT=str(silent.resolve()),
    )
    if generate:
        subprocess.run(
            ["cargo", "test", "--locked", "-p", "iroha_sumeragi", "--features", "sim",
             "--lib", TEST, "--", "--exact"],
            cwd=ROOT, env=env, check=True,
        )
    for path in (restart, silent):
        if not path.is_file():
            raise SystemExit(f"Missing Sumeragi trace at {path}")
    subprocess.run(["lake", "build", "Sumeragi.TraceAgreement"], cwd=LEAN, check=True)
    subprocess.run(["lake", "env", "lean", "tools/SumeragiReplay.lean"], cwd=LEAN, env=env, check=True)
    print("Lean verified certified progress on the restart and silent-leader traces.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--captures", nargs=2, type=Path, metavar=("RESTART", "SILENT"),
                        help="recheck an existing pair of Core exports")
    args = parser.parse_args()
    if args.captures:
        replay(*args.captures, generate=False)
    else:
        with tempfile.TemporaryDirectory(prefix="sumeragi-replay-") as temp:
            directory = Path(temp)
            replay(directory / "restart.trace", directory / "silent.trace", generate=True)


if __name__ == "__main__":
    main()
