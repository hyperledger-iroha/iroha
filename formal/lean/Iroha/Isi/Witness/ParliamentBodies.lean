import Iroha.Isi.Witness.ParliamentWorld

/-! Success witnesses of the deliberation steps of the plain Parliament scenario: phases, absence,
public findings. Continues `ParliamentWorld.w8`, where the Rules Jury (body 1001, members 11, 12, 13)
and the Policy Jury (body 1002) are sealed. -/

namespace Iroha.Isi.Witness.Parliament
open Iroha Iroha.Isi.Governance Iroha.Isi.Governance.Parliament

def adv (i t : Nat) (w : World State) : World State :=
  go (AdvanceBodyPhase.exec (m 11) attemptId i t true) w

theorem advance_succeeds : (AdvanceBodyPhase.exec (m 11) attemptId 1001 0 true).succeeds w8 = true := by
  decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" / "AdvanceBodyPhase" := advance_succeeds

/-- The Rules Jury has deliberated up to the public finding phase (5) at height 120. -/
def w9 : World State := adv 1001 5 (adv 1001 4 (adv 1001 3 (adv 1001 2 (adv 1001 1 (adv 1001 0 w8)))))

/-- Member 13 recuses itself from the Rules Jury before any endorsement. -/
theorem absence_succeeds : (RecordAttemptAbsence.exec (m 13) attemptId 1001 13 true).succeeds w9 = true := by
  decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" / "RecordAttemptAbsence" := absence_succeeds

/-- A seated member endorses the finding root 42; quorum of three seats is two. -/
theorem endorse_succeeds : (EndorsePublicFinding.exec (m 11) attemptId 1001 42 true).succeeds w9 = true := by
  decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" / "EndorsePublicFinding" := endorse_succeeds

/-- After the inclusive finding deadline (140) without a result, the finding fails. -/
theorem failFinding_concrete :
    (FailPublicFindingNoResult.exec (m 14) attemptId 1001 true).succeeds (at_ 141 w9) = true := by decide +kernel

/-- Any signer, here an arbitrary `b`, submits it. -/
theorem failFinding_succeeds (b : AccountId) :
    (FailPublicFindingNoResult.exec b attemptId 1001 true).succeeds (at_ 141 w9) = true :=
  succeeds_of_runs failFinding_concrete (fun _ _ h => FailPublicFindingNoResult.permissionless h)
witness "iroha.governance.parliament.transition.submit.v1" / "FailPublicFindingNoResult" :=
  failFinding_succeeds

/-- The second endorsement reaches quorum, binds the finding and moves to the Policy Jury stage. -/
def w10 : World State :=
  go (EndorsePublicFinding.exec (m 12) attemptId 1001 42 true)
    (go (EndorsePublicFinding.exec (m 11) attemptId 1001 42 true) w9)

/-- The Policy Jury (hidden) deliberates up to the vote phase (6). -/
def w11 : World State :=
  adv 1002 6 (adv 1002 5 (adv 1002 4 (adv 1002 3 (adv 1002 2 (adv 1002 1 (adv 1002 0 w10))))))

end Iroha.Isi.Witness.Parliament
