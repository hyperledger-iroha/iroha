import ParliamentUpgrade.WorklistRefinement
import ParliamentUpgrade.ActivationBatchProgress

/-! Conditional block-start progress from one identified row of the actual World
table. The journal observes the native write and event in worklist order and is
returned only after final validation succeeds. -/
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(

namespace ParliamentUpgrade.WorklistProgress
open Worklist
open Upgrade (Block Store)
open ActivationRust (Observations Work RowResult FinalChecks RowReady activatedRow)

/-- A successful final block returns exactly the journal of its native loop. -/
def runJournal (catalogOk : Bool) (b : Block) (s : Store) (table : Table) (obs : Observe)
    (effects : Effects) (finish : Store → FinalChecks) : Option (List RowResult × Store) := do
  if !catalogOk then none else
    let result ← journal b obs effects (keys b.height table) (fun id => table.lookup id) s
    if ActivationRust.canCommit (finish result.2) then some result else none

/-- The target is selected from the stored rows. The prefix determines the exact
store at which its readiness must hold. Publication survives arbitrary successful
later activations. A suffix with no activation also preserves the successor. -/
theorem ready_in_world {b : Block} {start : Store} {table : Table} {obs : Observe}
    {effects : Effects} {catalog : Bool} {finish : Store → FinalChecks} {id r}
    (unique : (table.map Prod.fst).Nodup) (frame : Frame effects)
    (found : (id,r) ∈ table) (scheduled : r.status = .scheduled) (reached : r.changeSet.effective ≤ b.height) :
    let target : Work := ⟨id, r, obs id r⟩
    ∃ pre post, work b.height table obs = pre ++ target :: post ∧
      ∀ before final, ActivationRust.runRows b start pre = some before →
      ActivationRust.Clear b start pre → RowReady b id r before (obs id r before) →
      ActivationRust.runRows b (activatedRow b id r before (obs id r before)).store post = some final →
      catalog = true → ActivationRust.canCommit (finish final) = true →
      run catalog b start table obs effects finish = some final ∧
      ∃ earlier later,
        let active := activatedRow b id r before (obs id r before)
        runJournal catalog b start table obs effects finish = some (earlier ++ active :: later, final) ∧
        earlier.length = pre.length ∧ active.event = some (.activated, id, b.height, some r.changeSet.successor) ∧
        (∀ k d, (k, d) ∈ ActivationRust.publications (obs id r before).descriptors → final.definitions k = some d) ∧
        ((∀ row ∈ later, row.outcome ≠ .activated) → final.selection = r.changeSet.successor) := by
  intro target
  have mem : target ∈ work b.height table obs := (mem_work obs unique found).mpr ⟨scheduled, reached⟩
  obtain ⟨pre, post, split⟩ := List.append_of_mem mem
  refine ⟨pre, post, split, ?_⟩
  intro before final first clear ready rest cat last
  obtain ⟨succeeded, ⟨earlier, later, wrote, idx, selection⟩, descriptors, _⟩ :=
    ActivationRust.ready_in_block (target := target) first clear ready rest cat last
  have obsEq := Worklist.journal_refines b start table obs effects unique frame
  rw [split, wrote] at obsEq
  refine ⟨by rwa [run_refines _ _ _ _ _ _ _ unique frame, split], earlier, later, ?_, idx, rfl,
    descriptors, selection⟩
  simp [runJournal, cat, obsEq, last, target]

end ParliamentUpgrade.WorklistProgress
