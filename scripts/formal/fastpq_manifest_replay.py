#!/usr/bin/env python3
"""Compile the ordinary source manifest oracle and compare its frames with Lean.

check_payment.sh supplies LEAN_PATH. Cargo supplies the exact current crate
identities in its build messages, even in a directory with stale libraries.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "formal/lean/tools"
CRATES = ("iroha_crypto", "iroha_data_model", "iroha_model_base", "norito")


def libraries(messages: str) -> dict[str, Path]:
    """Select only library artifacts explicitly produced by this build."""
    result = {}
    for line in messages.splitlines():
        m = json.loads(line)
        if m["reason"] != "compiler-artifact":
            continue
        name = m["target"]["name"]
        if name not in CRATES:
            continue
        for file in m["filenames"]:
            path = Path(file)
            if path.suffix == ".rlib":
                if result.setdefault(name, path) != path:
                    raise ValueError(f"ambiguous library for {name}")
    if missing := sorted(set(CRATES) - result.keys()):
        raise ValueError(f"missing libraries {missing}")
    return result


def build_output(command: list[str]) -> str:
    """Report slow builds or lock contention without interrupting Cargo or rustc."""
    with subprocess.Popen(command, cwd=ROOT, stdout=subprocess.PIPE, text=True) as proc:
        try:
            output, _ = proc.communicate(timeout=1200)
        except subprocess.TimeoutExpired:
            print(f"Still waiting for {command[0]} after 20 minutes", file=sys.stderr)
            output, _ = proc.communicate()
        if proc.returncode:
            raise subprocess.CalledProcessError(proc.returncode, command, output)
        return output


def oracle(directory: Path, target: Path | None) -> bytes:
    """Run the public data-model API for all three nominal frame types."""
    command = ["cargo", "build", "--locked", "--profile", "test", "--lib",
               "-p", "iroha_data_model", "--message-format=json-render-diagnostics"]
    if target is not None:
        command += ["--target-dir", str(target.resolve())]
    libs = libraries(build_output(command))
    deps = libs["iroha_crypto"].parent
    binary = directory / "manifest"
    command = ["rustc", "--edition=2024", str(TOOLS / "FastpqManifestOracle.rs"),
               "-L", f"dependency={deps}", "-o", str(binary)]
    for name, lib in sorted(libs.items()):
        command += ["--extern", f"{name}={lib}"]
    build_output(command)
    return subprocess.check_output([binary], cwd=ROOT, timeout=120)


def compare(rust: bytes, lean: bytes) -> None:
    """Validate order, nonempty coverage and the two possible route lengths."""
    rows = rust.splitlines()
    if len(rows) != 264:
        raise ValueError(f"expected 264 Rust rows, got {len(rows)}")
    for i, line in enumerate(rows):
        n, pos = divmod(i, 4)
        extra = 40 * (n % 2)
        name, index, size = (
            ("complete", n, 164), ("entry", 2*n, 93+extra),
            ("leaf", n, 259+extra), ("entry", 2*n+1, 93+extra),
        )[pos]
        key, ordinal, data = line.decode("ascii").split("\t")
        if (key, ordinal, len(bytes.fromhex(data))) != (name, str(index), size):
            raise ValueError(f"incorrect label or length for {name} {index}")
    if rust != lean:
        index = next((i for i, (x, y) in enumerate(zip(rust, lean)) if x != y),
                     min(len(rust), len(lean)))
        raise ValueError(f"manifest comparison differs at TSV byte {index}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target-dir", type=Path)
    parser.add_argument("--output", type=Path, help="retain the checked Rust TSV")
    parser.add_argument("--compare", action="store_true", required=True,
                        help="use the payment runner's compiled FastpqManifestCodec")
    args = parser.parse_args()
    if not os.environ.get("LEAN_PATH"):
        parser.error("use formal/fastpq_ark/check_payment.sh to set LEAN_PATH")
    with tempfile.TemporaryDirectory(prefix="fastpq-manifest-") as folder:
        rust = oracle(Path(folder), args.target_dir)
    lean = subprocess.check_output(["lean", str(TOOLS / "FastpqManifestReplay.lean")],
                                   timeout=1200)
    compare(rust, lean)
    if args.output:
        args.output.write_bytes(rust)
    print("Matched 264 canonical frames across 66 sparse inventories")


if __name__ == "__main__":
    main()
