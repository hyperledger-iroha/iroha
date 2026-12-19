import Iroha.Isi.Privacy.SettlementRotation

/-! A rotation retry can acknowledge a predecessor that does not appear in its lineage.
Both requests are submitted by an authorized governor and both leave the state unchanged. -/
namespace Iroha.Isi.Privacy.Settlement

def retryPrevious : Revision := ⟨11,1,1,2,none,3⟩
def retryReplacement : Governance := ⟨1,⟨⟨1,1,3⟩,1⟩,9,⟨13,2,2,3,none,5⟩,[]⟩
def retryCurrent : Governance := {retryReplacement with prior := [retryPrevious]}

def retryState (p : Pool) : State where
  ctx := ⟨3,2⟩
  policy := fun _ => none
  lanes := fun i => if i == 1 then some ⟨1,3,1,none⟩ else none
  governance := fun k => if k == retryReplacement.key then some retryCurrent else none
  pools := fun k => if k == retryReplacement.key then some {p with key := k, governance := 5} else none
  origins := fun _ => none
  registeredPools := []
  receiptLegs := []

theorem rotation_predecessor_counterexample (w : World State) (a : AccountId) (c : Crypto) (p : Pool)
    (authorized : w.authz.holds a canEnactGovernance = true)
    (profile : c.profile .ivm = true) (settlement : c.settlementProfile = true) :
    retryPrevious.digest ≠ 7 ∧
    (rotate c a 7 retryReplacement).run {w with fam := retryState p} = .ok ((),{w with fam := retryState p}) := by
  refine ⟨by decide, (rotate_ok ..).2 ?_⟩
  have adm : admittedNow c (retryState p) = true := by
    simp [admittedNow,admitted,retryState,profile,settlement]
    decide
  refine ⟨Or.inr authorized, ?_, retryCurrent, by rfl,
    {p with key := retryReplacement.key, governance := 5}, by rfl,retryState p,?_,rfl⟩
  · intro q hq
    simp only [rotationChecks,List.mem_cons,List.not_mem_nil,or_false] at hq
    rcases hq with rfl | rfl | rfl | rfl | rfl | rfl | rfl <;> first | exact adm | rfl | decide
  · rfl

end Iroha.Isi.Privacy.Settlement
