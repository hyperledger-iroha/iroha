#!/usr/bin/env python3
"""Build instrumented Norito payment readers in a fresh directory.

Run python3.12 -B scripts/formal/fastpq_child_trace.py DIR. Link the child
probes against DIR/target/debug/deps. The Rust observations on stderr mark
field checks (@F), sequence checks (@S), element attempts (@E), allocation
attempts (@B) and depth checks (@D). A marker precedes the check and can
therefore include a refused request.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import shutil
import subprocess


ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "crates/norito/src"
SITES = (
    ("fn check_field_length(&self, length: u64)", "F"),
    ("fn check_decode_field_length(length: u64)", "F"),
    ("fn check_decode_sequence_length(length: u64)", "S"),
    ("fn enforce_decode_sequence_length(length: u64)", "E"),
    ("fn reserve_allocation_in(layers: budget_scope::BudgetLayers<'_>, length: u64)", "B"),
)
DEPTH = "if depth <= budget_scope::tightest_limits().depth_ceiling {"
WRAPPER = """#!/bin/bash
set -eu
args=("$@")
for i in "${!args[@]}"; do
  case "${args[i]}" in
    crates/norito/src/lib.rs|*/crates/norito/src/lib.rs)
      args[i]="$NORITO_TRACE_SRC/lib.rs"
      echo "> instrumented norito" >&2
      ;;
  esac
done
exec "${args[@]}"
"""


def instrument(source: str) -> str:
    """Fail on changed or ambiguous hooks before modifying the copied source."""
    for signature, tag in SITES:
        opening = signature + " -> Result<(), Error> {"
        if source.count(signature) != 1 or opening not in source:
            raise ValueError(f"expected one Norito trace site for {signature}")
        source = source.replace(opening, opening + f'\n    eprintln!("@{tag} {{length}}");')
    if source.count(DEPTH) != 1:
        raise ValueError("expected one Norito trace site for the depth ceiling")
    return source.replace(DEPTH, 'eprintln!("@D {depth}");\n    ' + DEPTH)


def build(folder: Path) -> None:
    """Redirect just the Norito library entry point to the instrumented copy."""
    folder = folder.resolve()
    if folder.is_relative_to(SOURCE):
        raise ValueError("trace output must be outside the Norito source tree")
    if folder.exists() and (not folder.is_dir() or any(folder.iterdir())):
        raise ValueError(f"expected a new or empty directory at {folder}")

    core = instrument((SOURCE / "core.rs").read_text(encoding="utf-8"))
    folder.mkdir(parents=True, exist_ok=True)
    src = folder / "instrumented"
    shutil.copytree(SOURCE, src)
    (src / "core.rs").write_text(core, encoding="utf-8")
    wrapper = folder / "observe"
    with wrapper.open("x", encoding="utf-8") as script:
        script.write(WRAPPER)
    wrapper.chmod(0o700)
    env = dict(os.environ, RUSTC_WORKSPACE_WRAPPER=str(wrapper), NORITO_TRACE_SRC=str(src),
               CARGO_PROFILE_DEV_DEBUG="0", CARGO_INCREMENTAL="0")
    subprocess.run(
        ["cargo", "build", "--offline", "--locked", "-p", "iroha_data_model",
         "--no-default-features", "--features", "bls,transparent_api", "--lib", "-j", "8",
         "--target-dir", str(folder / "target")],
        cwd=ROOT, env=env, check=True,
    )


def main(argv: list[str] | None = None) -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, metavar="DIR", help="new or empty directory")
    args = parser.parse_args(argv)
    try:
        build(args.directory)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    except subprocess.CalledProcessError as error:
        parser.exit(error.returncode, f"{error}\n")


if __name__ == "__main__":
    main()
