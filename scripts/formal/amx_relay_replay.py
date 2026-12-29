#!/usr/bin/env python3
"""Replay pending carrier searches, certified expiry and handoff decisions in Lean."""

from itertools import product
from pathlib import Path
import subprocess
import tempfile

from isi_catalog import ROOT, rust_item


def handoff_harness():
    """Compile the original rules with lease, effect proof and route outcome as inputs."""
    ledger = "crates/irohad/src/amx_relay/ledger.rs::"
    _, _, visit = rust_item(ledger + "enum HandoffVisit {")
    _, _, select = rust_item(ledger + "fn handoff_visit(")
    _, _, applied = rust_item(ledger + "pub(super) fn handoff_applied(")
    return """
mod handoff {
    type Result<T> = std::result::Result<T, ()>;
    struct PendingObservationLease {
        source_plan: (), instruction: (), handoff_effect: Option<()>,
    }
    struct Ledger { valid: bool, handoff: Option<((), bool)> }
    fn locked<T>(state: &T) -> Result<&T> { Ok(state) }
    impl Ledger {
        fn check_observation(&self, _: &PendingObservationLease, _: (), _: (), _: Option<()>)
            -> Result<()> { self.valid.then_some(()).ok_or(()) }
""" + applied + """
    }
""" + visit + select + """
    pub(super) fn observe(w: &[u64]) {
        let effect = (w[0] == 1).then_some(());
        let lease = PendingObservationLease { source_plan: (), instruction: (), handoff_effect: effect };
        let ledger = Ledger { valid: w[1] == 1, handoff: effect.map(|k| (k, w[5] == 1)) };
        let result = (w[4] == 1).then_some(()).ok_or(());
        println!("{}", ledger.handoff_applied(&lease, &result));
    }
    pub(super) fn window(w: &[u64]) {
        match handoff_visit(w[0], w[1], (w[5] == 0).then_some(w[4]).ok_or(())) {
            Ok(HandoffVisit::Workflow) => println!("workflow"),
            Ok(HandoffVisit::Inspect(h)) => println!("inspect {h}"),
            Ok(HandoffVisit::Extend(h)) => println!("carrier {h}"),
            Err(()) => println!("refused"),
        }
    }
}
"""


def harness():
    """Compile the original selection arms and the native expiry guard."""
    _, _, item = rust_item("crates/irohad/src/amx_relay/ledger.rs::async fn outcome(")
    _, _, expiry = rust_item("crates/irohad/src/amx_relay/ledger.rs::fn certified_expiry(")
    start = item.index("let location = self.source.locate")
    selection = item[start : item.index("\n        };", start)] + "\n};"
    for call, value in (
        ("self.source.locate(hash).await", "location"),
        ("self.source.applied_height().await", "tip"),
    ):
        if selection.count(call) != 1:
            raise ValueError(f"review changed carrier search input {call}")
        selection = selection.replace(call, value)
    return handoff_harness() + expiry + """
use std::io::{self, BufRead};
enum Location { Absent, Observed(Option<u64>) }
enum CommittedOutcome { ExactAbsence, ObservedNotFinal, Walk(u64, bool) }
macro_rules! eyre { ($msg:literal) => { () } }
fn replay(inspected: u64, target: u64, location: Result<Location, ()>, tip: Result<u64, ()>)
    -> Result<CommittedOutcome, ()> {
""" + selection + """
    Ok(CommittedOutcome::Walk(height, retry_on_miss))
}
fn main() {
    for line in io::stdin().lock().lines() {
        let w: Vec<u64> = line.unwrap().split_whitespace().map(|s| s.parse().unwrap()).collect();
        if w[2] == 4 { handoff::observe(&w); continue; }
        if w[2] == 5 { handoff::window(&w); continue; }
        if w[2] == 6 {
            println!("{}", certified_expiry(w[0], w[1], w[3], w[5] == 1));
            continue;
        }
        let location = match w[2] {
            0 => Ok(Location::Observed(Some(w[3]))),
            1 => Ok(Location::Absent),
            2 => Ok(Location::Observed(None)),
            3 => Err(()),
            _ => unreachable!(),
        };
        let tip = if w[5] == 1 { Err(()) } else { Ok(w[4]) };
        match replay(w[0], w[1], location, tip) {
            Ok(CommittedOutcome::Walk(h, retry)) => println!("walk {h} {retry}"),
            Ok(CommittedOutcome::ExactAbsence) => println!("identical"),
            Ok(CommittedOutcome::ObservedNotFinal) | Err(()) => println!("wait"),
        }
    }
}
"""


def expiry_vectors(values):
    """Cover both sides of the deadline and pin the exact equality mutation."""
    rows = []
    ties = []
    for inspected, time, deadline, included in product(values, values, values, range(2)):
        row = f"{inspected} {time} 6 {deadline} 0 {included}"
        rows.append(row)
        if inspected >= 2 and time == deadline and not included:
            ties.append((row, "false", "true"))
    return rows, ties


def main():
    lean = ROOT / "formal/lean"
    heights = (0, 1, 2, 3, 4, 5, 10, 64, 65, 2**32, 2**64 - 2, 2**64 - 1)
    # A zero target represents an unstarted search. The index and the applied
    # height can disagree, be invalid, or fail independently of each other.
    rows = [
        f"{seen} {target} {kind} {height} {tip or 0} {int(tip is None)}"
        for seen, target, kind in product(heights, heights, range(4))
        if seen <= target and target != 1
        for height in (heights if kind == 0 else (0,))
        for tip in (*heights, None)
    ]
    searches = len(rows)
    rows.extend(
        f"{bound} {lease} 4 0 {complete} {effect}"
        for bound, lease, complete, effect in product(range(2), repeat=4)
    )
    # Negative authenticated handoff checkpoint with a signed local carrier.
    # A growing window assumes successful publication before the carrier read.
    rows.extend(
        f"{seen} {target} 5 0 {tip or 0} {int(tip is None)}"
        for seen, target in product(heights, repeat=2)
        if 0 < seen <= target and target >= 2
        for tip in (*heights, None)
    )
    handoffs = len(rows) - searches
    expiry, ties = expiry_vectors(heights)
    rows.extend(expiry)
    data = "\n".join(rows) + "\n"
    subprocess.run(["lake", "build", "Amx.RelayHistoricalHandoff"], cwd=lean, check=True)
    expected = subprocess.check_output(
        ["lake", "env", "lean", "--run", "tools/AmxRelayReplay.lean"],
        cwd=lean, text=True, input=data,
    ).splitlines()
    with tempfile.TemporaryDirectory(prefix="amx-relay-") as directory:
        source = Path(directory) / "check.rs"
        binary = source.with_suffix("")
        source.write_text(harness(), encoding="utf-8")
        for mutation in (None, "HC880", "HC897", "DAMX106", "DAMX107", "DAMX108", "DAMX111"):
            flags = ["--cfg", "test", "--cfg", f'sumeragi_daemon_mutation="{mutation}"'] if mutation else []
            subprocess.run(["rustc", "--edition=2024", source, *flags, "-o", binary], check=True)
            actual = subprocess.check_output([binary], input=data, text=True).splitlines()
            mismatches = [
                (row, want, got) for row, want, got in zip(rows, expected, actual, strict=True)
                if want != got
            ]
            if mutation and not mismatches:
                raise ValueError(f"AMX relay replay failed to detect {mutation}")
            if mutation == "DAMX111" and mismatches != ties:
                raise ValueError("DAMX111 must expire exactly absent non-genesis carriers at equality")
            if not mutation and mismatches:
                raise ValueError(f"AMX relay, Lean, Rust: {mismatches[0]}")
    print(f"Rust and Lean matched {searches} AMX carrier searches, {handoffs} handoff cases "
          f"and {len(expiry)} expiry guards. Detected HC880, HC897, DAMX106–108 and DAMX111 "
          f"({len(ties)} deadline ties).")


if __name__ == "__main__":
    main()
