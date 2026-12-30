import Sumeragi.CompiledSigningTrace
import Sumeragi.CompiledEnter
import Sumeragi.CompiledViewInvariantProgram

/-!
# A compiled fresh height entry starts the signing trace

`CompiledSigningTrace.follows` needs a start state that `Matches` the history. This
module discharges that premise for a compiled fresh height entry with no restored
record.

* `CompiledEnter.entryOps` is the generated sequence of `enter_height`'s writes and
  calls. `entryWrite` maps each of them to its effect on `CompiledSigningTrace.Sig`.
  `timeout_view := None`, `mine := Mine::default()` and `high_pqc := None` are the
  three signer-state writes of `enter_height`'s own body. `select_keys` writes
  `Core.safety`, as compiled into `CompiledViewInvariantProgram.selectedSafety` (from
  `select_keys` bb19–bb20, bb26–bb31 and bb40, and from `SafetyRecord::fresh`).
* Every other operation leaves `Sig` unchanged. This is checked on the MIR by
  `scripts/formal/sumeragi_view_invariant_mir.py`, not proved here:
  - `enter_height`'s signer-state writes are exactly those three, and they store
    `None`, `Mine::default()` and `None`;
  - its `Core` callees other than `select_keys`, `propose` and `restore_round`
    (`CompiledViewInvariantProgram.entryFrame`) reach no signer-state writer;
  - its non-`Core` callees receive no `Core` reference and no mutable loan of a
    signer field.
  `Mine::default()` has no own vote or timeout (`sumeragi_signing_trace_mir.py`,
  `MINE_DEFAULT`). The final `propose` at view zero only schedules a build
  (`CompiledEnter.fresh_proposal`). The build runs in a later handler call, which is
  a later trace step. `restore_round` is the restored entry, which belongs to
  package `restart` and is excluded here by `CompiledEnter.no_restore`.
-/

namespace Sumeragi.SigningTraceEntry

open CompiledSigningProgram CompiledSigningTrace
open CompiledViewInvariantProgram (selectedSafety freshImage)

/-- The effect of one compiled `enter_height` operation on the signer state. `conflict`
and `key` are `select_keys`' outcome (`CompiledEnter.selected`'s third and second
components). `other` collects the record's identity fields. -/
def entryWrite (conflict : Bool) (key : Option Nat) (other : Nat) (σ : Sig) :
    CompiledEnter.Op → Sig
  | .write "timeout_view" "none" => {σ with timeoutView := none}
  | .write "mine" "defaultMine" => {σ with mine := {}}
  | .write "high_pqc" "none" => {σ with high := none}
  | .call "select_keys" => {σ with safety := selectedSafety conflict key other}
  | _ => σ

/-- The signer state after the compiled entry operations, starting from any prior state. -/
def entered (same topo halted restore conflict : Bool) (key : Option Nat) (other : Nat)
    (σ : Sig) : Sig :=
  (CompiledEnter.entryOps same topo halted restore).foldl (entryWrite conflict key other) σ

/-- With no restored record, the entry ends in `freshSig` of `select_keys`' record. This
holds for every parent, topology and halt case and every prior state. -/
theorem entered_fresh (same topo halted conflict : Bool) (key : Option Nat) (other : Nat)
    (σ : Sig) :
    entered same topo halted false conflict key other σ =
      freshSig (selectedSafety conflict key other) := by
  cases same <;> cases topo <;> cases halted <;> rfl

/-- The compiled entry of `CompiledEnter`. The halt and restore flags are the ones
`take_restore` actually returns (`CompiledEnter.steps`). If pruning leaves no record due
at the target height, `take_restore` restores nothing (`CompiledEnter.no_restore`). The
entry then ends in the fresh state of the selected key's record. -/
theorem compiled_entry (i : CompiledEnter.Inputs) (c : AppliedNotice.Config) (t : UInt64)
    (other : Nat) (σ : Sig)
    (noneDue : CompiledEnter.dueRecords (CompiledEnter.pruneKeys i.keys t) t = []) :
    (CompiledEnter.steps i c t).foldl
        (entryWrite (CompiledEnter.selected i c t).2.2 (CompiledEnter.selected i c t).2.1 other) σ =
      freshSig (selectedSafety (CompiledEnter.selected i c t).2.2
        (CompiledEnter.selected i c t).2.1 other) := by
  have noR := CompiledEnter.no_restore i.keys (CompiledEnter.selected i c t).1 false t
    i.matchesTip noneDue
  have taken : CompiledEnter.taken i c t = (CompiledEnter.pruneKeys i.keys t, false, none) := noR
  simp only [CompiledEnter.steps, taken, Bool.or_false, Option.isSome_none]
  exact entered_fresh _ _ _ _ _ _ σ

/-- `SafetyRecord::fresh` has no Prepare and no Timeout reservation. -/
theorem selected_clean (conflict : Bool) (key : Option Nat) (other : Nat) :
    ∀ r, selectedSafety conflict key other = some r → r.prepare = none ∧ r.timeout = none := by
  intro r h
  cases conflict <;> cases key <;> simp [selectedSafety, freshImage] at h
  subst h
  exact ⟨rfl, rfl⟩

/-- **Fresh entry.** After a compiled fresh entry with no restored record, the signer
state matches the empty history. -/
theorem entry_matches (i : CompiledEnter.Inputs) (c : AppliedNotice.Config) (t : UInt64)
    (other : Nat) (σ : Sig)
    (noneDue : CompiledEnter.dueRecords (CompiledEnter.pruneKeys i.keys t) t = []) :
    Matches (fun _ => .idle) 0
      ((CompiledEnter.steps i c t).foldl
        (entryWrite (CompiledEnter.selected i c t).2.2 (CompiledEnter.selected i c t).2.1 other) σ) := by
  rw [compiled_entry i c t other σ noneDue]
  exact fresh_start _ (selected_clean _ _ _)

/-- **Fresh entry composed with `follows`.** Every trace of compiled reducer stretches
from the state a compiled fresh entry leaves extends the empty history to one that
follows the signer rule. The trace ends with the projection of the final state, and
every released vote or timeout has an event at or before its release. The `bounded`
premise of each `Seg.timeout` in `trace` remains. `CompiledViewInvariant.fresh_follows`
removes it. -/
theorem fresh_follows (i : CompiledEnter.Inputs) (c : AppliedNotice.Config) (t : UInt64)
    (other : Nat) (σ : Sig)
    (noneDue : CompiledEnter.dueRecords (CompiledEnter.pruneKeys i.keys t) t = [])
    {h : Nat → Event} {n : Nat} {σ' : Sig} {rel : List (Event × Nat)}
    (trace : Trace (fun _ => .idle) 0
      ((CompiledEnter.steps i c t).foldl
        (entryWrite (CompiledEnter.selected i c t).2.2 (CompiledEnter.selected i c t).2.1 other) σ)
      h n σ' rel) :
    Signer.Follows h ∧ Signer.before h n = proj σ' ∧ (∀ x k, (x, k) ∈ rel → ∃ s ≤ k, h s = x) :=
  have idle : Signer.Follows (fun _ => Event.idle) := fun _ => trivial
  let run := follows idle (entry_matches i c t other σ noneDue) trace
  ⟨run.1, run.2.1, run.2.2.1⟩

/-- A key conflict leaves no record, and an observer has none. A signing key gets the
fresh record. -/
example : selectedSafety true (some 5) 0 = none ∧ selectedSafety false none 0 = none ∧
    selectedSafety false (some 5) 3 = some (freshImage 3) := ⟨rfl, rfl, rfl⟩

end Sumeragi.SigningTraceEntry
