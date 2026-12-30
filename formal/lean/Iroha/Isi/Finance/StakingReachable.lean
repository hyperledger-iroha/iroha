import Iroha.Isi.Finance.StakingReplay
import Iroha.Isi.Finance.StakingCandidate

/-! Reachability quantifies over every staking wire, every caller and every payload. The sole
supply-changing branch is the account-admission burn nested in the reward transfer. -/
namespace Iroha.Isi.Finance.Staking

inductive Command where
  | validator (x : Registration)
  | candidate (x : Candidate)
  | activate (key : VKey)
  | rebind (x : Rebind)
  | exit (key : VKey) (release : Nat)
  | bond (x : BondRequest)
  | schedule (x : UnbondRequest)
  | finalize (x : FinalizeRequest)
  | slash (x : SlashRequest)
  | claim (x : ClaimRequest)

def Command.program (a : AccountId) : Command → Prog State Unit
  | .validator x => registerValidator a x
  | .candidate x => registerCandidate a x
  | .activate k => Staking.activate a k
  | .rebind x => Staking.rebind a x
  | .exit k t => exitValidator a k t
  | .bond x => Staking.bond a x
  | .schedule x => scheduleUnbond a x
  | .finalize x => finalizeUnbond a x
  | .slash x => Staking.slash a x
  | .claim x => Staking.claim a x

inductive Step (w v : World State) : Prop where
  | run (a : AccountId) (cmd : Command) (ok : (cmd.program a).run w = .ok ((),v))

inductive Reachable (w : World State) : World State → Prop where
  | refl : Reachable w w
  | next : Reachable w m → Step m z → Reachable w z

theorem Step.no_inflation (h : Step w v) (d : AssetDefId) : v.ledger.supply d ≤ w.ledger.supply d := by
  obtain ⟨a,c,h⟩ := h
  cases c with
  | validator x => rw [registerValidator_conservation _ _ h]; exact Nat.le_refl _
  | candidate x => rw [registerCandidate_conservation _ _ h]; exact Nat.le_refl _
  | activate k => rw [(activate_within a k).supply_eq rfl rfl rfl h]; exact Nat.le_refl _
  | rebind x => rw [(rebind_within a x).supply_eq rfl rfl rfl h]; exact Nat.le_refl _
  | exit k t => rw [(exit_within a k t).supply_eq rfl rfl rfl h]; exact Nat.le_refl _
  | bond x => rw [bond_conservation _ _ h]; exact Nat.le_refl _
  | schedule x => rw [schedule_conservation _ _ h]; exact Nat.le_refl _
  | finalize x => rw [finalize_conservation _ _ h]; exact Nat.le_refl _
  | slash x => rw [slash_conservation a x h]; exact Nat.le_refl _
  | claim x =>
    obtain ⟨_,_,hc⟩ := claim_conservation a x h d
    omega

theorem Reachable.no_inflation (h : Reachable initial v) (d : AssetDefId) :
    v.ledger.supply d ≤ initial.ledger.supply d := by
  induction h with
  | refl => exact Nat.le_refl _
  | next _ s ih => exact Nat.le_trans (s.no_inflation d) ih

end Iroha.Isi.Finance.Staking
