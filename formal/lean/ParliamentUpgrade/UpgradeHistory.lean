import ParliamentUpgrade.Upgrade

/-! One committed change-set row over arbitrarily many block starts. This projection starts once
the schedule is stored. Genesis may admit a plan against the selection it will meet, but
the same absence check still precedes every insertion. Later change sets can move the
root's selection and definition table.
For the tracked row it admits any cancellation or replacement attestation while scheduled,
a superset of what the authenticated handlers allow. A fresh schedule requires an absent row. -/

-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn record_attestation(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn check_attestation(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn enact(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn enact(

namespace ParliamentUpgrade.Upgrade.History
open Iroha.Isi.Runtime.ChangeSets

/-- The update to `runtime_change_sets[id]` paired with the change-set event. A skipped row
is outside the block's worklist and is left untouched. -/
def writeOutcome (height : Nat) (r : Record) : Outcome → Record
  | .skipped => r
  | .lapsed => { r with status := .lapsed height }
  | .activated => { r with status := .activated height }

inductive Event | settled (outcome : Outcome) | attested | cancelled | unrelated
  deriving DecidableEq

structure State where
  record : Record
  store : Store

/-- A step that actually committed. A local refusal publishes neither a row nor an event. -/
inductive Step (id : Nat) : State → Event → State → Prop
  | settle {s : State} (b : Block) (c : Checks) {o : Outcome} {t : Store}
      (committed : settleOne b id s.record s.store c = some (o, t)) :
      Step id s (.settled o) ⟨writeOutcome b.height s.record o, t⟩
  | attest {s : State} (a : Attestation) (scheduled : s.record.status = .scheduled)
      (target : a.changeSet = id) : Step id s .attested
        { s with record := { s.record with attestations := recordAtt a s.record.attestations } }
  | cancel {s : State} (height : Nat) (scheduled : s.record.status = .scheduled) :
      Step id s .cancelled { s with record := { s.record with status := .cancelled height } }
  | unrelated (s : State) (store : Store) : Step id s .unrelated { s with store := store }

inductive Trace (id : Nat) : State → List Event → State → Prop
  | nil (s : State) : Trace id s [] s
  | cons {s t u e es} : Step id s e t → Trace id t es u → Trace id s (e :: es) u

private theorem step_terminal {id s e t} (step : Step id s e t) (done_ : s.record.status ≠ .scheduled) :
    t.record = s.record ∧ e ≠ .settled .activated := by
  cases step with
  | settle b c h =>
    rw [terminal_skipped done_] at h
    cases h
    exact ⟨rfl, by decide⟩
  | attest _ hs _ | cancel _ hs => exact (done_ hs).elim
  | unrelated => exact ⟨rfl, by decide⟩

/-- Lapse, cancellation and activation are durable across all future blocks. The complete row,
including the terminal height, approvals and signatures, survives committee and selection changes. -/
theorem terminal_permanent {id s es t} (trace : Trace id s es t) (done_ : s.record.status ≠ .scheduled) :
    t.record = s.record ∧ Event.settled .activated ∉ es := by
  induction trace with
  | nil => exact ⟨rfl, List.not_mem_nil⟩
  | cons st _ ih =>
    obtain ⟨same, skipped⟩ := step_terminal st done_
    obtain ⟨last, rest⟩ := ih (by rwa [same])
    exact ⟨last.trans same, by simpa [eq_comm, skipped] using rest⟩

private theorem activated_terminal {id s t} (st : Step id s (.settled .activated) t) :
    ∃ h, t.record.status = .activated h := by cases st; exact ⟨_, rfl⟩

/-- The change-set identity can produce at most one fresh activation event in any history. -/
theorem at_most_one_activation {id s es t} (trace : Trace id s es t) :
    es.count (.settled .activated) ≤ 1 := by
  induction trace with
  | nil => decide
  | @cons s t u e es step tail ih =>
    by_cases isActivation : e = .settled .activated
    · subst e
      obtain ⟨h, final⟩ := activated_terminal step
      have no := (terminal_permanent tail (by simp [final])).2
      simp [List.count_eq_zero_of_not_mem no]
    · simpa [List.count_cons, isActivation] using ih

/-- An event in the log recovers the exact height stored permanently in the final row, even if
the node later executes unrelated governance decisions. -/
theorem activation_persists {id s es t} (trace : Trace id s es t)
    (logged : Event.settled .activated ∈ es) : ∃ h, t.record.status = .activated h := by
  induction trace with
  | nil => cases logged
  | cons step tail ih =>
    rcases List.mem_cons.1 logged with eq | later
    · subst eq
      obtain ⟨h, final⟩ := activated_terminal step
      exact ⟨h, by rw [(terminal_permanent tail (by simp [final])).1, final]⟩
    · exact ih later

end ParliamentUpgrade.Upgrade.History
