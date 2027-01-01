#!/usr/bin/env python3
"""Write or check the generated files of the Solana destination.

* `contracts/solana/sccp/src/constants.rs`: every numeric constant of the program;
* `fixtures/sccp/solana_v1.json`: the vectors its tests replay.

Usage (from the repository root, Python 3.10+, no other prerequisites):

    python3 scripts/sccp_reference/solana.py --check
    python3 scripts/sccp_reference/solana.py --write
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from sccp_reference import solana_hash, vectors_solana  # type: ignore
else:
    from . import solana_hash, vectors_solana

ROOT = Path(__file__).resolve().parents[2]


def rendered() -> dict[Path, str]:
    """The content of each generated file."""
    vectors = json.dumps(vectors_solana.build(), indent=1, ensure_ascii=False) + "\n"
    return {
        ROOT / "contracts/solana/sccp/src/constants.rs": solana_hash.constants_rs(),
        ROOT / "fixtures/sccp/solana_v1.json": vectors,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="fail if a file differs (default)")
    mode.add_argument("--write", action="store_true", help="rewrite the files")
    args = parser.parse_args()
    stale = 0
    for path, content in rendered().items():
        if args.write:
            path.write_text(content, encoding="utf-8")
        elif not path.is_file() or path.read_text(encoding="utf-8") != content:
            stale += 1
            print(f"{path.relative_to(ROOT)} differs from the reference; run with --write", file=sys.stderr)
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main())
