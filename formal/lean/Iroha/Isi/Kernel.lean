import Iroha.Core.Catalog

/-!
# Kernel instructions without ledger effect

`Log` writes only to the node's log after the retail-fee assessment marker accepts it; the closed
instructions never execute. This file doubles as the smallest complete example of a family.
-/

namespace Iroha.Isi.Kernel

/-- Tables of this family: the pending retail-fee assessment of the executing transaction. -/
structure State where
  /-- `!multisig_deferred_execution_stack.is_empty()`. -/
  inDeferred : Bool
  /-- `world.retail_fee_assessment_marker_pending`. -/
  markerPending : Bool
  /-- `world.retail_fee_assessment`. -/
  assessment : Option Nat

/-- Outcome of `decode_assessment_marker` on one log message. -/
inductive Marker where
  /-- An ordinary message. -/
  | plain
  /-- Malformed marker. -/
  | malformed
  /-- A marker carrying this assessment. -/
  | assessment (a : Nat)

/-- The state after the message was accepted. -/
def Log.after (m : Marker) (s : State) : State :=
  match m with
  | .assessment _ => { s with markerPending := false }
  | _ => s

/-- The message is an ordinary one, or the single authenticated deferred marker. -/
def Log.accepted (m : Marker) (s : State) : Prop :=
  match m with
  | .plain => True
  | .malformed => False
  | .assessment a => s.inDeferred = true ∧ s.markerPending = true ∧ s.assessment = some a

/-- `Log`: ordinary messages change nothing; an assessment marker is consumed exactly once. -/
def Log.exec (m : Marker) : Prog State Unit := do
  let w ← view
  match m with
  | .plain => pure ()
  | .malformed => fail .malformed
  | .assessment a =>
    require (w.fam.inDeferred && w.fam.markerPending && w.fam.assessment == some a) .policy
    modifyFam (fun s => { s with markerPending := false })

theorem Log.exec_ok_iff (m : Marker) (w w' : World State) :
    (Log.exec m).run w = .ok ((), w') ↔
      Log.accepted m w.fam ∧ w' = { w with fam := Log.after m w.fam } := by
  cases m <;> isi_ok [Log.exec, Log.accepted, Log.after]

theorem Log.exec_within (m : Marker) : (Log.exec m).Within Effects.tables := by
  unfold Log.exec; effects

/-- An ordinary message is accepted in every world, so whoever submits it. -/
theorem Log.plain_permissionless (w : World State) : (Log.exec .plain).run w = .ok ((), w) := rfl

/-- A marker cannot be consumed twice. -/
theorem Log.no_replay (a : Nat) (w w' : World State)
    (h : (Log.exec (.assessment a)).run w = .ok ((), w')) :
    (Log.exec (.assessment a)).run w' = .error .policy := by
  obtain ⟨_, rfl⟩ := (Log.exec_ok_iff _ _ _).1 h
  simp [Log.exec, Log.after]

isi "iroha.log" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for Log"]
  model := Log.exec
  characterization := [Log.exec_ok_iff]
  effects := [Log.exec_within]
  authority := [Log.plain_permissionless]
  invariant := [Log.no_replay]

end Iroha.Isi.Kernel
