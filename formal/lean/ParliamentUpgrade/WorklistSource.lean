import ParliamentUpgrade.ActivationRust

/-! Generated from the block-start worklist. A World map enumerates unique keys.
ChangeSetId is a fixed byte array with derived Ord. Its numeric projection reads
the bytes in big-endian order. Mutable callback effects on the change-set table
are explicit and the refinement theorem states their frame condition. -/
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub struct ChangeSetId(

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
