#!/usr/bin/env python3
"""Check the pinned archival NPoS continuation on the original native libraries."""
import argparse
from pathlib import Path
import runpy
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test", action="store_true", help="Check swapped and damaged proofs after verification")
    parser.add_argument("--following", action="append", default=[], type=Path,
                        help="Authenticate consecutive proofs, one option per height from 22414 to 22417")
    for name in ("rustc", "debug", "history", "parent", "head"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    compile_archive = runpy.run_path(str(HERE / "replay.py"))["build"]
    with tempfile.TemporaryDirectory(prefix="taira-successor-") as directory:
        work = Path(directory)
        binary = compile_archive(work, args.rustc.absolute(), args.debug.absolute(),
                                 source=HERE / "successor.rs")
        history, parent, head = (path.absolute() for path in (args.history, args.parent, args.head))
        if len(args.following) > 4:
            parser.error("The pinned archive ends at 22417")
        suffix = [file.absolute() for file in args.following]
        subprocess.run([binary, history, parent, head, *suffix], cwd=work, timeout=90, check=True)
        if args.test:
            def reject(*edges):
                result = subprocess.run([binary, history, *edges], cwd=work, timeout=90,
                                        capture_output=True, env={"RUST_BACKTRACE": "0"})
                if result.returncode != 101 or result.stdout or b"assertion" not in result.stderr:
                    raise ValueError("Incorrect rejection of a substituted proof")

            reject(head, parent)
            reject(parent, parent)
            if head.stat().st_size != 26032:
                raise ValueError("Original proof changed")
            raw = bytearray(head.read_bytes())
            copy = work / "changed.norito"
            copy.write_bytes(raw[:-1])
            reject(parent, copy)
            raw[len(raw) // 2] ^= 1
            copy.write_bytes(raw)
            reject(parent, copy)
            if suffix:
                reject(parent, head, head)
                reject(parent, suffix[0], head)
                if suffix[0].stat().st_size != 20890:
                    raise ValueError("Original successor changed")
                raw = bytearray(suffix[0].read_bytes())
                raw[-1] ^= 1
                copy.write_bytes(raw)
                reject(parent, head, copy)
            for i in range(1, len(suffix)):
                reject(parent, head, *suffix[:i-1], suffix[i], suffix[i-1])
                reject(parent, head, *suffix[:i], suffix[i-1])
            print("Rejected substituted, repeated, truncated and altered NPoS proofs.")


if __name__ == "__main__":
    main()
