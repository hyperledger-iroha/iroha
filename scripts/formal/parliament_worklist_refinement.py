#!/usr/bin/env python3
"""Translate activate_due's World-table selection, tuple order, re-read and keyed write."""
import argparse
from pathlib import Path
import re

from parliament_activation_rust import COMMON, CORE, LIFECYCLE, RULES, capture
from sumeragi_rust_source import _scope, _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/WorklistSource.lean"
ID = """#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode,
    iroha_schema::IntoSchema, norito::NoritoSchema,)]
    #[norito_schema(name = "iroha_data_model::runtime::lifecycle::ChangeSetId")]
    pub struct ChangeSetId(pub [u8; 32]);"""


def sources():
    source = (ROOT / CORE).read_text()
    imports = _source_code(source)
    for match in re.finditer(r"(?:^|(?<=[,{]))\s*ChangeSetId\s*,", imports):
        groups, _ = _scope(imports, match.start())
        owners = ["".join(imports[start:opening].split()) for _, start, opening in groups]
        if (len(owners) == 3 and owners[0] == "useiroha_data_model::"
                and owners[1].endswith(",runtime::") and owners[2].endswith("lifecycle::")):
            break
    else:
        raise ValueError("activation no longer imports the ordered lifecycle ChangeSetId")
    types = (ROOT / LIFECYCLE).read_text()
    end = "pub struct ChangeSetId(pub [u8; 32]);"
    code = _source_code(types)
    if code.count("pub struct ChangeSetId(") != 1:
        raise ValueError("expected one lifecycle ChangeSetId")
    pos = code.index(end)
    # Take the whole item, so a cfg or alternate ordering attribute also fails.
    groups, start = _scope(code, pos)
    if groups:
        raise ValueError("ChangeSetId must belong to the production lifecycle module")
    start += len(code[start:pos]) - len(code[start:pos].lstrip())
    return {"activate": read_body(source, _source_code(source), "pub fn activate_due(", None, CORE),
            "identity": types[start:pos + len(end)]}


def generate(items):
    # Reuse the activation grammar for the complete enclosing method. The imported
    # runRow and final checks translate the bodies of its callback and decision sites.
    pattern = RULES["activate"][3].replace(
        "@due@", "record.status == ChangeSetStatusV1::Scheduled && record.change_set.effective_height <= height")
    fields = capture({"activate": (pattern, items["activate"]), "identity": (ID, items["identity"])})
    # The shared live census is acquired lazily inside the first applicable row.
    # Check its capture site as well as the outer loop that owns it.
    capture({"common": (COMMON, fields["common"])})
    return f"""import ParliamentUpgrade.ActivationRust

/-! Generated from the block-start worklist. A World map enumerates unique keys.
ChangeSetId is a fixed byte array with derived Ord. Its numeric projection reads
the bytes in big-endian order. Mutable callback effects on the change-set table
are explicit and the refinement theorem states their frame condition. -/
-- Rust: {CORE}::pub fn activate_due(
-- Rust: {LIFECYCLE}::pub struct ChangeSetId(

namespace ParliamentUpgrade.Worklist
open Iroha.Isi.Runtime.ChangeSets (Record)
open Upgrade (Block Store)
open ActivationRust (Observations RowResult Work FinalChecks)

abbrev Table := List (Nat × Record)
abbrev Key := Nat × Nat
abbrev ReadTable := Nat → Option Record
abbrev Observe := Nat → Record → Store → Observations
abbrev Effects := Nat → RowResult → ReadTable → ReadTable

def order (a b : Key) : Bool := decide (a.1 < b.1 ∨ (a.1 = b.1 ∧ a.2 ≤ b.2))

def keys (height : Nat) (table : Table) : List Key :=
  ((table.filter fun e => ActivationRust.due e.2 height).map fun e =>
    (e.2.changeSet.effective, e.1)).mergeSort order

def collect (read : ReadTable) (obs : Observe) (ks : List Key) : List Work :=
  ks.filterMap fun (_, id) => (read id).map fun r => ⟨id, r, obs id r⟩

def work (height : Nat) (table : Table) (obs : Observe) : List Work :=
  collect (fun id => table.lookup id) obs (keys height table)

/-- A selected key has no second status or lateness filter. -/
def dispatch (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) : Option RowResult :=
  ActivationRust.runDue b id r s x

/-- A waiting row writes nothing. The loop carries its barrier across every
later due row, including those that lapse at their own deadlines. -/
def journalFrom (b : Block) (obs : Observe) (effects : Effects) (waiting : Bool) :
    List Key → ReadTable → Store → Option (List RowResult × Store)
  | [], _, s => some ([], s)
  | (_, id) :: rest, read, s => do
    let some r := read id | journalFrom b obs effects waiting rest read s
    let row ← if waiting then some (ActivationRust.blockedRow b id r s) else dispatch b id r s (obs id r s)
    let skip := row.outcome == .skipped
    let next := if skip then read else fun k => if k = id then some row.record else effects id row read k
    let (later, last) ← journalFrom b obs effects (waiting || skip) rest next row.store
    return (row :: later, last)

def journal (b : Block) (obs : Observe) (effects : Effects) := journalFrom b obs effects false

def loop (b : Block) (obs : Observe) (effects : Effects) (ks : List Key) (read : ReadTable) (s : Store) :=
  (journal b obs effects ks read s).map Prod.snd

def run (catalogOk : Bool) (b : Block) (s : Store) (table : Table) (obs : Observe)
    (effects : Effects) (finish : Store → FinalChecks) : Option Store := do
  if !catalogOk then none else
    let t ← loop b obs effects (keys b.height table) (fun id => table.lookup id) s
    if ActivationRust.canCommit (finish t) then some t else none

end ParliamentUpgrade.Worklist
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    result = generate(sources())
    if args.write:
        OUTPUT.write_text(result)
    elif OUTPUT.read_text() != result:
        parser.exit(1, "Stale Parliament block-start worklist translation\n")
    print("Checked Parliament block-start key selection, tuple order, row lookup and write.")


if __name__ == "__main__":
    main()
