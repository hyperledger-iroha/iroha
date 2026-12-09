#!/usr/bin/env python3
"""Compare the compiled AMX restore and pruning rules with Lean and a height-by-height oracle."""

from __future__ import annotations

from itertools import combinations
from pathlib import Path
import subprocess
import tempfile

from isi_catalog import ROOT, rust_item

SOURCE = "crates/iroha_data_model/src/sumeragi_amx/participant.rs"
MAX_HEIGHT = 2**64 - 1
NO, OPEN, SETTLED = range(3)

# Only the fields observed by the source predicates are needed. Keep height
# arithmetic in u64 so the checked and saturating operations execute in Rust.
TYPES = """
use std::io::{self, BufRead};
struct Range { first_height: u64, last_height: u64 }
struct ValidatorEpochContextV1 { authorization: Range }
struct Global { current: ValidatorEpochContextV1 }
enum AmxVoteV1 { No, Yes(()) }
struct AmxPreparedEntryV1 {
    begun_at: u64, deadline: u64, vote: AmxVoteV1, settled: Option<()>,
}
struct Participant {
    global: Global, prepared: Vec<AmxPreparedEntryV1>,
    decision_contexts: Vec<ValidatorEpochContextV1>,
}
fn context(first_height: u64, last_height: u64) -> ValidatorEpochContextV1 {
    ValidatorEpochContextV1 { authorization: Range { first_height, last_height } }
}
"""

DRIVER = """
fn main() {
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut words = line.split_whitespace().map(|s| s.parse::<u64>().unwrap());
        let start = words.next().unwrap();
        let tip = words.next().unwrap();
        let count = words.next().unwrap();
        let mut decision_contexts = Vec::new();
        for _ in 0..count {
            decision_contexts.push(context(words.next().unwrap(), words.next().unwrap()));
        }
        let mut prepared = Vec::new();
        while let Some(begun_at) = words.next() {
            let deadline = words.next().unwrap();
            let state = words.next().unwrap();
            let vote = if state == 0 { AmxVoteV1::No } else { AmxVoteV1::Yes(()) };
            let settled = (state == 2).then_some(());
            prepared.push(AmxPreparedEntryV1 { begun_at, deadline, vote, settled });
        }
        let global = Global { current: context(start, tip) };
        let mut p = Participant { global, prepared, decision_contexts };
        print!("{}", p.covers_decision_intervals(start));
        p.prune_decision_contexts();
        for e in p.decision_contexts { print!(" {}", e.authorization.first_height); }
        println!();
    }
}
"""


def harness() -> str:
    """Compile the original closure and both methods, including their helper predicates."""
    def item(name):
        return rust_item(f"{SOURCE}::{name}")[2]

    helpers = "".join(item(name) for name in (
        "fn unresolved_yes(", "fn requires_context(", "fn decision_context_filter(",
    ))
    methods = item("fn covers_decision_intervals(") + item("pub fn prune_decision_contexts(")
    return TYPES + helpers + "impl Participant {\n" + methods + "}\n" + DRIVER


def cases():
    """Exercise every subset of uneven archive intervals at both ends of the height range."""
    for base in (0, MAX_HEIGHT - 15):
        ranges = [(base + first, base + last) for first, last in ((0, 0), (1, 3), (4, 5), (6, 9))]
        start = base + 10
        # One run ends below the largest representable deadline. The other
        # includes the last u64 height in the live suffix.
        for tip in (base + 12, base + 15):
            for mask in range(1 << len(ranges)):
                archive = [r for i, r in enumerate(ranges) if mask & (1 << i)]
                yield start, tip, archive, []
                for first, deadline in combinations(range(base, base + 16), 2):
                    yield start, tip, archive, [(first, deadline, OPEN)]
                # Reuse one witness across adjacent epochs, then switch to
                # another after a gap. Ignore settled obligations and No votes.
                yield start, tip, archive, [
                    (base, base + 2, OPEN), (base + 4, base + 8, SETTLED),
                    (base, tip, NO), (base + 7, base + 10, OPEN),
                ]
                yield start, tip, archive, [(base, tip, SETTLED), (base, tip, NO)]


def expected(start, tip, archive, entries):
    available = set(range(start, tip + 1))
    for first, last in archive:
        available.update(range(first, last + 1))
    required = set()
    covered = True
    for begin, deadline, state in entries:
        if state != OPEN:
            continue
        end = min(MAX_HEIGHT, deadline + 1)
        required.update(range(begin, end + 1))
        covered &= begin <= tip and all(h in available for h in range(begin, min(end, tip) + 1))
    kept = [str(first) for first, last in archive if any(h in required for h in range(first, last + 1))]
    return " ".join([str(covered).lower(), *kept])


def encode(start, tip, archive, entries):
    values = [start, tip, len(archive)]
    for row in archive + entries:
        values.extend(row)
    return " ".join(map(str, values))


def main():
    lean = ROOT / "formal/lean"
    corpus = list(cases())
    rows = [encode(*case) for case in corpus]
    answers = [expected(*case) for case in corpus]
    data = "\n".join(rows) + "\n"
    subprocess.run(["lake", "build", "Amx.DecisionCoverage", "Amx.DecisionContext"], cwd=lean, check=True)
    with tempfile.TemporaryDirectory(prefix="amx-decision-") as directory:
        source = Path(directory) / "check.rs"
        binary = source.with_suffix("")
        source.write_text(harness(), encoding="utf-8")
        subprocess.run(["rustc", "--edition=2024", str(source), "-o", str(binary)], cwd=ROOT, check=True)
        for name, command in (
            ("Rust", [str(binary)]),
            ("Lean", ["lake", "env", "lean", "--run", "tools/AmxDecisionReplay.lean"]),
        ):
            output = subprocess.check_output(command, cwd=lean, text=True, input=data).splitlines()
            if len(output) != len(rows):
                raise ValueError(f"{name} emitted {len(output)} rows for {len(rows)} inputs")
            for row, want, got in zip(rows, answers, output, strict=True):
                if want != got:
                    raise ValueError(f"{name} decision replay {row}: expected {want!r}, got {got!r}")
    print(f"Rust and Lean matched coverage and retained epochs on {len(rows)} AMX histories.")


if __name__ == "__main__":
    main()
