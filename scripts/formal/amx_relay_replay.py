#!/usr/bin/env python3
"""Compare the daemon's pending carrier search with Amx.RelayDelivery.search."""

from itertools import product
from pathlib import Path
import subprocess
import tempfile

from isi_catalog import ROOT, rust_item


def harness():
    """Supply only the two asynchronous observations. Compile the original selection arms."""
    _, _, item = rust_item("crates/irohad/src/amx_relay/ledger.rs::async fn outcome(")
    start = item.index("let (height, absent) = match")
    selection = item[start : item.index("\n        };", start)] + "\n};"
    for call, value in (
        ("self.source.locate(hash).await", "location"),
        ("self.source.applied_height().await", "tip"),
    ):
        if selection.count(call) != 1:
            raise ValueError(f"review changed carrier search input {call}")
        selection = selection.replace(call, value)
    return """
use std::io::{self, BufRead};
enum Location { Absent, Observed(Option<u64>) }
enum CommittedOutcome { ExactAbsence, ObservedNotFinal, Walk(u64, bool) }
macro_rules! eyre { ($msg:literal) => { () } }
fn replay(inspected: u64, target: u64, location: Result<Location, ()>, tip: Result<u64, ()>)
    -> Result<CommittedOutcome, ()> {
""" + selection + """
    Ok(CommittedOutcome::Walk(height, absent))
}
fn main() {
    for line in io::stdin().lock().lines() {
        let w: Vec<u64> = line.unwrap().split_whitespace().map(|s| s.parse().unwrap()).collect();
        let location = match w[2] {
            0 => Ok(Location::Observed(Some(w[3]))),
            1 | 4 => Ok(Location::Absent),
            2 => Ok(Location::Observed(None)),
            3 => Err(()),
            _ => unreachable!(),
        };
        let tip = if w[2] == 4 { Err(()) } else { Ok(w[3]) };
        match replay(w[0], w[1], location, tip) {
            Ok(CommittedOutcome::Walk(h, retry)) => println!("walk {h} {retry}"),
            Ok(CommittedOutcome::ExactAbsence) => println!("identical"),
            Ok(CommittedOutcome::ObservedNotFinal) | Err(()) => println!("wait"),
        }
    }
}
"""


def main():
    lean = ROOT / "formal/lean"
    heights = (0, 1, 2, 3, 4, 5, 10, 64, 65, 2**32, 2**64 - 2, 2**64 - 1)
    # An unstarted search has target zero. External inputs start after genesis.
    rows = [
        f"{seen} {target} {kind} {height}"
        for seen, target, kind, height in product(heights, heights, range(5), heights)
        if seen <= target and target != 1 and (kind != 0 or height >= 2)
    ]
    data = "\n".join(rows) + "\n"
    subprocess.run(["lake", "build", "Amx.RelayDelivery"], cwd=lean, check=True)
    expected = subprocess.check_output(
        ["lake", "env", "lean", "--run", "tools/AmxRelayReplay.lean"],
        cwd=lean, text=True, input=data,
    ).splitlines()
    with tempfile.TemporaryDirectory(prefix="amx-relay-") as directory:
        source = Path(directory) / "check.rs"
        binary = source.with_suffix("")
        source.write_text(harness(), encoding="utf-8")
        for mutated in (False, True):
            flags = ["--cfg", "test", "--cfg", 'sumeragi_daemon_mutation="HC880"'] if mutated else []
            subprocess.run(["rustc", "--edition=2024", source, *flags, "-o", binary], check=True)
            actual = subprocess.check_output([binary], input=data, text=True).splitlines()
            mismatches = [
                (row, want, got) for row, want, got in zip(rows, expected, actual, strict=True)
                if want != got
            ]
            if mutated and not mismatches:
                raise ValueError("HC880 failed to distinguish premature retransmission")
            if not mutated and mismatches:
                raise ValueError(f"carrier, Lean, Rust: {mismatches[0]}")
    print(f"Rust and Lean matched {len(rows)} AMX carrier searches and detected HC880.")


if __name__ == "__main__":
    main()
