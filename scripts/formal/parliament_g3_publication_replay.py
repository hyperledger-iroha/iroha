#!/usr/bin/env python3
"""Run the actual G3 publisher method against observable callbacks and Lean's rustPhysical.

The callback outcomes are independent so the probe also checks short-circuiting of unused
ones. A successful prepare_apply denotes the whole preflight. The World/custody are test
cells; storage, trigger processing and execution are separate native implementation boundaries.
"""
from pathlib import Path
import subprocess
import tempfile

from parliament_g3_refinement import ITEMS, ROOT
from sumeragi_rust_source import _source_code, read_body

# The probe only provides the callees and reduced types around the production method.
RUST = r'''
use std::cell::{Cell, RefCell};

mod smartcontracts { pub mod isi { pub mod triggers { pub mod set { pub mod lifecycle_journal {
    #[derive(Clone, Copy)]
    pub enum LifecycleJournalFailure { OutputLimit(&'static str), Allocation(&'static str), Refused(&'static str) }
}}}}}
use smartcontracts::isi::triggers::set::lifecycle_journal::LifecycleJournalFailure as Trigger;

mod ivm {
    pub enum ExecutionDeferral { AllocationUnavailable, LocalInvariantViolation }
}
enum ExecutionError { Original(u32), Deferral(ivm::ExecutionDeferral) }
impl From<ivm::ExecutionDeferral> for ExecutionError {
    fn from(e: ivm::ExecutionDeferral) -> Self { Self::Deferral(e) }
}
enum AnonymousPassWorldErrorV1 { Storage(u32), Execution(ExecutionError), Results(u32), World(&'static str) }
struct SelectedResultOwner;
struct RuntimeEnactmentReceiptV1(u32);

struct Probe {
    case: u32,
    calls: RefCell<String>,
    world: Cell<u32>,
    custody: Cell<u32>,
}
impl Probe {
    fn ready(&self, bit: u32) -> bool { self.case & (1 << bit) != 0 }
    fn call(&self, c: char) { self.calls.borrow_mut().push(c); }
    fn token(&self, tag: u32) -> u32 { tag * 100 + self.case }
}
struct Triggers<'a>(&'a Probe);
impl Triggers<'_> {
    fn lifecycle_failure(&self) -> Option<Trigger> {
        self.0.call('T');
        match self.0.case / 16 {
            0 => None, 1 => Some(Trigger::OutputLimit("trigger detail")),
            2 => Some(Trigger::Allocation("trigger detail")), _ => Some(Trigger::Refused("trigger detail")),
        }
    }
}
struct World<'a> { triggers: Triggers<'a> }
struct StateTransaction<'a, 'b> { world: World<'a>, probe: &'b Probe, staged: u32 }
impl StateTransaction<'_, '_> {
    fn prepare_apply(&mut self) -> Result<(), &'static str> {
        self.probe.call('P');
        self.probe.ready(0).then_some(()).ok_or("original preflight reason")
    }
    fn require_storage_admission(&self) -> Result<(), u32> {
        self.probe.call('S');
        self.probe.ready(1).then_some(()).ok_or(self.probe.token(1))
    }
    fn ensure_execution_ready(&self) -> Result<(), ExecutionError> {
        self.probe.call('E');
        self.probe.ready(2).then_some(()).ok_or(ExecutionError::Original(self.probe.token(2)))
    }
    fn apply_prepared(self) {
        self.probe.call('A');
        self.probe.world.set(self.staged);
    }

    /* PRODUCTION METHOD */
}
struct RuntimeEnactmentResultsV1<'a>(&'a Probe);
impl RuntimeEnactmentResultsV1<'_> {
    fn admit(&mut self, receipt: RuntimeEnactmentReceiptV1) -> Result<(), u32> {
        self.0.call('R');
        if !self.0.ready(3) { return Err(self.0.token(3)); }
        self.0.custody.set(receipt.0);
        Ok(())
    }
}

fn main() {
    for case in 0..64 {
        let probe = Probe { case, calls: RefCell::default(), world: Cell::new(0), custody: Cell::new(0) };
        let transaction = StateTransaction { probe: &probe, world: World { triggers: Triggers(&probe) }, staged: probe.token(4) };
        let result = transaction.publish_parliament_enactment(
            &SelectedResultOwner, RuntimeEnactmentReceiptV1(probe.token(5)), &mut RuntimeEnactmentResultsV1(&probe));
        let (kind, payload) = match result {
            Ok(()) => ("ok", 0),
            Err(AnonymousPassWorldErrorV1::Storage(x)) => ("storage", x),
            Err(AnonymousPassWorldErrorV1::Execution(ExecutionError::Original(x))) => ("execution", x),
            Err(AnonymousPassWorldErrorV1::Results(x)) => ("results", x),
            Err(AnonymousPassWorldErrorV1::World("original preflight reason")) => ("output", 0),
            Err(AnonymousPassWorldErrorV1::World(_)) => ("different_world_error", 0),
            Err(AnonymousPassWorldErrorV1::Execution(ExecutionError::Deferral(ivm::ExecutionDeferral::AllocationUnavailable))) => ("allocation", 0),
            Err(AnonymousPassWorldErrorV1::Execution(ExecutionError::Deferral(ivm::ExecutionDeferral::LocalInvariantViolation))) => ("invariant", 0),
        };
        println!("{case} {} {kind} {payload} {} {}", probe.calls.borrow(), probe.world.get(), probe.custody.get());
    }
}
'''

LEAN = '''
import ParliamentUpgrade.G3Rust
import ParliamentUpgrade.Examples

open ParliamentUpgrade ParliamentUpgrade.G3Rust ParliamentUpgrade.Enactment
namespace G3PublicationProbe

-- Inputs are the whole preflight result and the result of admitting this receipt. The
-- rechecks in the World's prepared apply succeed after an accepted preflight.
def agrees (index : Nat) (prepare admit success : Bool) (world custody : Nat) : Bool := Id.run do
  let receipt : Receipt := ⟨500 + index, ⟨2, 1, 1⟩, .enacted⟩
  let prior : Rows := ⟨none, none, none⟩
  let child : Rows := ⟨none, some .enacted, some ⟨400 + index, receipt.atPass, .enacted⟩⟩
  let h := { available none with finalStateReady := prepare }
  let c := { Examples.context.toContext with admitReceipt := fun _ => admit }
  let p := rustPhysical h c prior child receipt
  return p.success == success &&
    (p.world.receipt.map Receipt.attempt).getD 0 == world &&
    (p.admitted.map Receipt.attempt).getD 0 == custody
'''


def expected_diagnostics(case):
    """Trace and correlated payload at each possible public method exit."""
    if case & 1:
        return ("PRA", "ok", 0) if case & 8 else ("PR", "results", 300 + case)
    if not case & 2:
        return "PS", "storage", 100 + case
    if not case & 4:
        return "PSE", "execution", 200 + case
    return "PSET", ("invariant", "output", "allocation", "invariant")[case // 16], 0


def replay():
    path, owner, decl = ITEMS["physical"]
    source = (ROOT / path).read_text()
    method = read_body(source, _source_code(source), decl, owner, path)
    with tempfile.TemporaryDirectory(prefix="parliament-publication-") as temp:
        folder = Path(temp)
        rs = folder / "publisher.rs"
        rs.write_text(RUST.replace("/* PRODUCTION METHOD */", method))
        exe = folder / "publisher"
        subprocess.run(["rustc", "--edition=2024", "-A", "dead_code", "-o", str(exe), str(rs)],
                       check=True, cwd=ROOT)
        lines = subprocess.check_output([exe], text=True).splitlines()
        if len(lines) != 64:
            raise ValueError(f"expected 64 publisher results, got {len(lines)}")
        guards = []
        for case, line in enumerate(lines):
            index, calls, kind, payload, world, custody = line.split()
            if int(index) != case or (calls, kind, int(payload)) != expected_diagnostics(case):
                raise ValueError(f"publisher probe case {case} had unexpected call order or error: {line}")
            flags = " ".join(str(flag).lower() for flag in (bool(case & 1), bool(case & 8), kind == "ok"))
            guards.append(f"example : agrees {case} {flags} {int(world)} {int(custody)} = true := by decide")
        checks = folder / "Publisher.lean"
        checks.write_text(LEAN + "\n".join(guards) + "\nend G3PublicationProbe\n")
        subprocess.run(["lake", "build", "ParliamentUpgrade.G3Rust", "ParliamentUpgrade.Examples"],
                       cwd=ROOT / "formal/lean", check=True)
        subprocess.run(["lake", "env", "lean", str(checks)], cwd=ROOT / "formal/lean", check=True)


if __name__ == "__main__":
    replay()
    print("Compiled Rust publisher and Lean agree on 64 callback combinations.")
