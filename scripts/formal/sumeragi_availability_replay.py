#!/usr/bin/env python3
"""Replay signed RS16 acquisitions from the Rust worker in the Lean kernel.

Requires Python 3.11+, Cargo and Lake with the repository's pinned toolchains.
The default run captures both the resource-retry execution and all nine
two-stripe erasure patterns. Cargo and Lake reuse their configured build directories.
"""

import argparse
from dataclasses import dataclass
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"

@dataclass(frozen=True)
class Replay:
    """The native recorder, capture variable and Lean consumer for one rehearsal."""

    test: str
    env: str
    module: str
    tool: str


ACQUISITION = Replay(
    "availability::artifact::acquisition::lean_trace::signed_rows_conform_to_lean",
    "SUMERAGI_LEAN_DA_TRACE_OUT", "Sumeragi.AvailabilityTrace", "tools/AvailabilityReplay.lean",
)
ROW_PAIRS = Replay(
    "availability::artifact::acquisition::lean_trace::all_signed_row_pairs_conform_to_lean",
    "SUMERAGI_LEAN_DA_PAIRS_OUT", "Sumeragi.AvailabilityPairTrace", "tools/AvailabilityPairReplay.lean",
)


def replay(path: Path, *, generate: bool, case: Replay = ACQUISITION) -> None:
    """Generate a fresh trace if requested, then kernel-check the observed execution."""
    path = path.resolve()
    env = dict(os.environ, **{case.env: str(path)})
    if generate:
        if path.exists():
            raise FileExistsError(f"Fresh capture path already exists: {path}")
        subprocess.run(
            ["cargo", "test", "--locked", "-p", "iroha_sumeragi", "--lib", case.test, "--", "--exact"],
            cwd=ROOT, env=env, check=True,
        )
    # Cargo can exit successfully after an empty exact test selection.
    if not path.is_file():
        raise SystemExit(f"Missing signed availability capture at {path}")
    subprocess.run(["lake", "build", case.module], cwd=LEAN, check=True)
    subprocess.run(["lake", "env", "lean", case.tool], cwd=LEAN,
                   env=env, check=True)
    print(f"Lean verified {case.module} against the native capture.")


def main() -> None:
    """Parse the CLI and select a saved capture or a new Rust execution."""
    parser = argparse.ArgumentParser(description=__doc__)
    saved = parser.add_mutually_exclusive_group()
    saved.add_argument("--capture", type=Path, metavar="FILE",
                       help="check an existing acquisition and resource-retry capture")
    saved.add_argument("--pair-capture", type=Path, metavar="FILE",
                       help="check an existing capture of all nine erasure patterns")
    args = parser.parse_args()
    if args.capture is not None:
        replay(args.capture, generate=False)
        return
    if args.pair_capture is not None:
        replay(args.pair_capture, generate=False, case=ROW_PAIRS)
        return
    with tempfile.TemporaryDirectory(prefix="sumeragi-da-replay-") as temp:
        replay(Path(temp) / "availability.trace", generate=True)
        replay(Path(temp) / "row-pairs.trace", generate=True, case=ROW_PAIRS)


if __name__ == "__main__":
    main()
