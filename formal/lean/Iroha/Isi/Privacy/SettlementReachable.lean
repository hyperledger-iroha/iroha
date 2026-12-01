import Iroha.Isi.Privacy.SettlementFinalize
import Iroha.Isi.Privacy.SettlementRotation

/-! Every private-settlement instruction preserves an existing spend's original receipt
reference. Governance sees the same pools, origins, locked heads and finalized legs
published by carriers. -/
namespace Iroha.Isi.Privacy.Settlement

def governanceLens : Lens CarrierState State where
  get := CarrierState.toState
  put s t := {s with toState := t}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

theorem governed_spends {p : Prog State Unit} {w v : World CarrierState}
    (h : (p.lift governanceLens).run w = .ok ((),v)) : v.fam.nullifiers = w.fam.nullifiers := by
  rw [Prog.run_lift] at h
  split at h
  · contradiction
  · cases h; rfl

inductive Reachable (c : Material) (start : World CarrierState) : World CarrierState → Prop
  | initial : Reachable c start start
  | activation : Reachable c start w → ((activate c.hashes a g ns).lift governanceLens).run w = .ok ((),v) →
      Reachable c start v
  | rotation : Reachable c start w → ((rotate c.hashes a e g).lift governanceLens).run w = .ok ((),v) →
      Reachable c start v
  | registration : Reachable c start w → (prepare c a b).run w = .ok ((),v) → Reachable c start v
  | abortion : Reachable c start w → (abort c a m reason).run w = .ok ((),v) → Reachable c start v
  | finalization : Reachable c start w → (finalize c a packet).run w = .ok ((),v) → Reachable c start v

theorem reachable_nullifier_immutable {c start v k ref} (h : Reachable c start v)
    (spent : start.fam.nullifiers k = some ref) : v.fam.nullifiers k = some ref := by
  induction h with
  | initial => exact spent
  | activation _ he hi => rw [governed_spends he]; exact hi
  | rotation _ he hi => rw [governed_spends he]; exact hi
  | registration _ he hi => rw [(prepare_no_finalization he).2.2.2.1]; exact hi
  | abortion _ he hi => rw [(abort_preserves_funds he).2.2]; exact hi
  | finalization _ he hi => exact finalized_spend_persists he hi

end Iroha.Isi.Privacy.Settlement
