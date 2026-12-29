#!/usr/bin/env python3
"""Replay the 19 persistent opening vectors against the local Rust planner.

Requires Python 3.11+ and rustc with edition 2024. The default command prints
one CSV row of len:cap pairs per fixture. Pass --compare to check the Lean
driver with lean on PATH and LEAN_PATH containing FastpqHeapBuild and its
dependencies. The standalone Rust harness builds in a temporary directory.
"""

from __future__ import annotations

import argparse
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
BACKEND = ROOT / "crates/fastpq_prover/src/backend"
DRIVER = Path("formal/lean/tools/FastpqOpeningReplay.lean")
COUNT = 77
ROWS = 1 << 23
ROUNDS = (524288, 32768, 4096, 512, 128)
FIELDS = (
    "initial.indices", "initial.siblings",
    *(f"round_indices[{i}]" for i in range(5)),
    *(f"rounds[{i}].{name}" for i in range(5) for name in ("indices", "siblings")),
    "terminal.indices", "terminal.siblings",
)

SHELL = """//! Replay of persistent opening vector metadata from local Rust source slices.
#[allow(dead_code)] // This harness reads the retained vectors, not the verification work fields.
mod planner {
use std::collections::BTreeSet;
type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
pub(super) enum Error {
    InvalidTraceShape { details: String },
    VerifierLimitExceeded { limit: &'static str, actual: usize, max: usize },
    QueryIndexOutOfRange { index: usize, len: usize },
}
"""

OUTPUT = """
fn describe<T>(v: &Vec<T>) -> String {
    format!("{}:{}", v.len(), v.capacity())
}
fn pair(p: &MultiproofPlan) -> [String; 2] {
    [describe(&p.indices), describe(&p.siblings)]
}
pub fn line(xs: &[usize]) -> String {
    let Ok(plans) = OpeningPlans::new(xs) else { return "reject".to_owned() };
    let mut fields = Vec::from(pair(&plans.initial));
    fields.extend(plans.round_indices.iter().map(describe));
    fields.extend(plans.rounds.iter().flat_map(pair));
    fields.extend(pair(&plans.terminal));
    fields.join(",")
}
}
fn main() {
    for line in std::io::stdin().lines() {
        let xs: Vec<usize> = line.unwrap().split(',').map(|s| s.parse().unwrap()).collect();
        println!("{}", planner::line(&xs));
    }
}
"""


def item(source: str, anchor: str) -> str:
    """Keep each item verbatim, requiring an unambiguous rustfmt boundary."""
    starts = list(re.finditer("^" + re.escape(anchor), source, re.MULTILINE))
    if len(starts) != 1:
        raise ValueError(f"expected one Rust item beginning {anchor!r}, found {len(starts)}")
    start = starts[0].start()
    if " const " in anchor:
        end = source.index(";", source.index(" = ", start))
    else:
        indent = anchor[:len(anchor) - len(anchor.lstrip())]
        end = source.index("\n" + indent + "}\n", start) + 1 + len(indent)
    return source[start:end + 1]


def rust_source() -> str:
    """Read the live constructors, their checks and the exact reserve helper."""
    deep = (BACKEND / "deep_proof.rs").read_text()
    merkle = (BACKEND / "merkle_multiproof.rs").read_text()
    geometry = (BACKEND / "deep_geometry.rs").read_text()
    challenge = (ROOT / "crates/fastpq_isi/src/compact_challenge.rs").read_text()
    shape = item(merkle, "fn shape(")
    if shape != item(deep, "fn shape("):
        raise ValueError("opening and multiproof error constructors differ")
    pieces = [
        SHELL,
        item(challenge, "pub const QUERY_COUNT:"),
        item(geometry, "pub(super) const LDE_ROWS:"),
        item(geometry, "pub(super) const FRI_LENGTHS:"),
        item(deep, "pub(super) const GROUP_LEAVES:"),
        shape,
        item(merkle, "fn reserved<T>("),
        item(merkle, "fn check_limit("),
    ]
    for name in ("MultiproofLimits", "SiblingPosition", "MultiproofWork", "MultiproofPlan"):
        pieces.extend(["#[derive(Debug)]", item(merkle, f"pub(super) struct {name} {{")])
    pieces.extend([
        "impl MultiproofPlan {", item(merkle, "    pub(super) fn new("), "}",
        item(deep, "pub(super) struct OpeningPlans {"),
        item(deep, "fn plan("),
        "impl OpeningPlans {", item(deep, "    pub(super) fn new(queries:"), "}",
        OUTPUT,
    ])
    return "\n".join(pieces)


def compile_planner(directory: Path) -> Path:
    src = directory / "opening_heap.rs"
    exe = directory / "opening_heap"
    src.write_text(rust_source())
    subprocess.run(
        ["rustc", "--edition=2024", "-O", src, "-o", exe],
        cwd=ROOT, check=True, timeout=1200,
    )
    return exe


def fixtures() -> dict[str, list[int]]:
    """Vary adjacent siblings, folded residues, wraparound and frontier widths."""
    cases = {"first": list(range(COUNT)), "last": list(range(ROWS - COUNT, ROWS))}
    for bits in range(1, 17):
        step = 1 << bits
        cases[f"stride-{bits}"] = [i * step for i in range(COUNT)]
    for modulus in ROUNDS:
        # Pack distinct indices into the smallest possible number of groups,
        # then straddle the boundary between the last and first residue.
        buckets = ROWS // modulus
        cases[f"fold-{modulus}"] = sorted(
            (i % buckets) * modulus + modulus // 3 + i // buckets for i in range(COUNT)
        )
        width = max(3, (COUNT + buckets - 1) // buckets)
        cases[f"edge-{modulus}"] = sorted(
            ((i // width) * modulus + i % width - width // 2) % ROWS
            for i in range(COUNT)
        )
    for shift in (0, 1, 15, 16, 31, 32, 63, 64):
        cases[f"pairs-{shift}"] = sorted(
            ((i // 2) * 131072 + (i % 2) + shift) % ROWS for i in range(COUNT)
        )
    for offset in range(8):
        cases[f"spread-{offset}"] = sorted(
            ((i + 113 * offset) * 2654435761) % ROWS for i in range(COUNT)
        )
    for name, xs in cases.items():
        if len(xs) != COUNT or sorted(set(xs)) != xs or not 0 <= xs[0] <= xs[-1] < ROWS:
            raise ValueError(f"invalid fixture {name}")
    return cases


def run(command: list[str | Path], cases: dict[str, list[int]]) -> list[str]:
    lines = "".join(",".join(map(str, xs)) + "\n" for xs in cases.values())
    output = subprocess.check_output(command, input=lines, cwd=ROOT, text=True, timeout=1200)
    return output.splitlines()


def compare(cases: dict[str, list[int]], rust: list[str], lean: list[str]) -> None:
    if len(rust) != len(cases) or len(lean) != len(cases):
        raise ValueError(f"{len(cases)} fixtures, {len(rust)} Rust rows, {len(lean)} Lean rows")
    for name, actual, modeled in zip(cases, rust, lean):
        expected = actual.split(",")
        got = modeled.split(",")
        if len(expected) != len(FIELDS) or len(got) != len(FIELDS):
            raise ValueError(f"{name} expected 19 vectors, got Rust {actual!r} and Lean {modeled!r}")
        for label, left, right in zip(FIELDS, expected, got):
            if not re.fullmatch(r"[0-9]+:[0-9]+", left) or left != right:
                raise ValueError(f"{name} {label} differs, Rust {left!r}, Lean {right!r}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compare", action="store_true", help="compare each Rust row with Lean")
    args = parser.parse_args()
    cases = fixtures()
    with tempfile.TemporaryDirectory(prefix="fastpq-opening-") as folder:
        rust = run([compile_planner(Path(folder))], cases)
    if args.compare:
        lean = run(["lean", "--run", DRIVER], cases)
        compare(cases, rust, lean)
        print(f"{len(cases)} opening plans matched across all {len(FIELDS)} vectors")
    else:
        print("\n".join(rust))


if __name__ == "__main__":
    main()
