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

/-- Once its key has been selected Rust calls ready on the retrieved record.
This dispatch has no second scheduled-status or lateness filter. -/
def dispatch (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) : Option RowResult := do
  let candidate := if ActivationRust.ready b.verify b.digest b.committee id b.height b.nowMs r then
    (ActivationRust.apply s r x).filter (fun _ => ActivationRust.common x) else none
  let accepted ← ActivationRust.filterRelease x candidate
  match accepted with
  | none => return ⟨.lapsed, {r with status := .lapsed b.height}, s, some (.lapsed, id, b.height, none)⟩
  | some applied =>
    if !x.installs then none else
      return ⟨.activated, {r with status := .activated b.height},
        ⟨applied.selection, ActivationRust.insertAll s.definitions applied.published⟩,
        some (.activated, id, b.height, some r.changeSet.successor)⟩

/-- The native loop reads its record by ID on each iteration. Earlier installer
effects precede insertion of this iteration's new record under the same key. -/
def journal (b : Block) (obs : Observe) (effects : Effects) :
    List Key → ReadTable → Store → Option (List RowResult × Store)
  | [], _, s => some ([], s)
  | (_, id) :: rest, read, s => do
    let some r := read id | journal b obs effects rest read s
    let row ← dispatch b id r s (obs id r s)
    let (later, last) ← journal b obs effects rest
      (fun k => if k = id then some row.record else effects id row read k) row.store
    return (row :: later, last)

def loop (b : Block) (obs : Observe) (effects : Effects) (ks : List Key) (read : ReadTable) (s : Store) :=
  (journal b obs effects ks read s).map Prod.snd

def run (catalogOk : Bool) (b : Block) (s : Store) (table : Table) (obs : Observe)
    (effects : Effects) (finish : Store → FinalChecks) : Option Store := do
  if !catalogOk then none else
    let t ← loop b obs effects (keys b.height table) (fun id => table.lookup id) s
    if ActivationRust.canCommit (finish t) then some t else none

end ParliamentUpgrade.Worklist
