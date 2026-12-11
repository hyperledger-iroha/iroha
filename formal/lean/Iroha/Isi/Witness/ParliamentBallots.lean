import Iroha.Isi.Witness.ParliamentBodies

/-! Success witnesses of the hidden-ballot steps of the plain Parliament scenario. Continues
`ParliamentBodies.w11`: the Policy Jury (body 1002) votes by a timed-OVN ballot registered at height
130, closing registration at 140, freezing survivors at 150, committing by 160, released at 165. -/

namespace Iroha.Isi.Witness.Parliament
open Iroha Iroha.Isi.Governance Iroha.Isi.Governance.Parliament

/-- Ballot 6002 with its time-lock identifier derived from key 9, beacon 7 and release 165. -/
theorem registerBallot_succeeds :
    (RegisterBallotAttempt.exec (m 11) attemptId 1002 6002 0 6183 9 7 165 true).succeeds
      (at_ 130 w11) = true := by decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" / "RegisterBallotAttempt" :=
  registerBallot_succeeds

def w12 : World State := go (RegisterBallotAttempt.exec (m 11) attemptId 1002 6002 0 6183 9 7 165 true) (at_ 130 w11)

/-- Member 11 registers as a ballot participant. -/
theorem join_succeeds :
    (RegisterBallotParticipant.exec (m 11) attemptId 6002 1 true).succeeds (at_ 131 w12) = true := by
  decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" / "RegisterBallotParticipant" := join_succeeds

/-- A ballot whose registration window has passed without a close fails. -/
theorem failBallot_concrete :
    (FailBallotNoResult.exec (m 14) attemptId 6002 true).succeeds (at_ 141 w12) = true := by decide +kernel

/-- Any signer, here an arbitrary `b`, submits it. -/
theorem failBallot_succeeds (b : AccountId) :
    (FailBallotNoResult.exec b attemptId 6002 true).succeeds (at_ 141 w12) = true :=
  succeeds_of_runs failBallot_concrete (fun _ _ h => FailBallotNoResult.permissionless h)
witness "iroha.governance.parliament.transition.submit.v1" / "FailBallotNoResult" := failBallot_succeeds

def w13 : World State :=
  at_ 131 (go (RegisterBallotParticipant.exec (m 13) attemptId 6002 3 true)
    (go (RegisterBallotParticipant.exec (m 12) attemptId 6002 2 true)
      (go (RegisterBallotParticipant.exec (m 11) attemptId 6002 1 true) (at_ 131 w12))))

/-- Registration closes exactly at height 140 with three participants. -/
theorem close_concrete :
    (CloseBallotRegistration.exec (m 14) attemptId 6002 true).succeeds (at_ 140 w13) = true := by decide +kernel

/-- Any signer, here an arbitrary `b`, submits it. -/
theorem close_succeeds (b : AccountId) :
    (CloseBallotRegistration.exec b attemptId 6002 true).succeeds (at_ 140 w13) = true :=
  succeeds_of_runs close_concrete (fun _ _ h => CloseBallotRegistration.permissionless h)
witness "iroha.governance.parliament.transition.submit.v1" / "CloseBallotRegistration" := close_succeeds

def w14 : World State := go (CloseBallotRegistration.exec (m 14) attemptId 6002 true) (at_ 140 w13)

/-- Member 13 drops its registration after the close. -/
theorem dropout_succeeds :
    (RecordBallotDropout.exec (m 13) attemptId 6002 true).succeeds (at_ 141 w14) = true := by
  decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" / "RecordBallotDropout" := dropout_succeeds

/-- Without dropout the three survivors freeze exactly at height 150. -/
theorem freeze_concrete :
    (FreezeBallotSurvivors.exec (m 14) attemptId 6002 true).succeeds (at_ 150 w14) = true := by decide +kernel

/-- Any signer, here an arbitrary `b`, submits it. -/
theorem freeze_succeeds (b : AccountId) :
    (FreezeBallotSurvivors.exec b attemptId 6002 true).succeeds (at_ 150 w14) = true :=
  succeeds_of_runs freeze_concrete (fun _ _ h => FreezeBallotSurvivors.permissionless h)
witness "iroha.governance.parliament.transition.submit.v1" / "FreezeBallotSurvivors" := freeze_succeeds

def w15 : World State := go (FreezeBallotSurvivors.exec (m 14) attemptId 6002 true) (at_ 150 w14)

/-- One chunk of three ballot records completes the corpus. -/
theorem corpus_concrete :
    (FreezeTimedOvnCorpus.exec (m 14) attemptId 6002 [1, 2, 3] true).succeeds (at_ 155 w15) = true := by decide +kernel

/-- Any signer, here an arbitrary `b`, submits it. -/
theorem corpus_succeeds (b : AccountId) :
    (FreezeTimedOvnCorpus.exec b attemptId 6002 [1, 2, 3] true).succeeds (at_ 155 w15) = true :=
  succeeds_of_runs corpus_concrete (fun _ _ h => FreezeTimedOvnCorpus.permissionless h)
witness "iroha.governance.parliament.transition.submit.v1" / "FreezeTimedOvnCorpus" := corpus_succeeds

def w16 : World State :=
  go (FreezeTimedOvnCorpus.exec (m 14) attemptId 6002 [1, 2, 3] true) (at_ 155 w15)

/-- The verified pulse opens the ballot awaiting release slot 165. -/
theorem opening_concrete :
    (BeginBallotOpeningBatch.exec (m 14) attemptId [6002] 7 165 6000 true).succeeds (at_ 166 w16) = true := by decide +kernel

/-- Any signer, here an arbitrary `b`, submits it. -/
theorem opening_succeeds (b : AccountId) :
    (BeginBallotOpeningBatch.exec b attemptId [6002] 7 165 6000 true).succeeds (at_ 166 w16) = true :=
  succeeds_of_runs opening_concrete (fun _ _ h => BeginBallotOpeningBatch.permissionless h)
witness "iroha.governance.parliament.transition.submit.v1" / "BeginBallotOpeningBatch" := opening_succeeds

def w17 : World State :=
  go (BeginBallotOpeningBatch.exec (m 14) attemptId [6002] 7 165 6000 true) (at_ 166 w16)

/-- The release signature opens the tally (2 aye, 1 nay): the Policy Jury approves and the attempt is
certified. -/
theorem finalize_concrete :
    (FinalizeOpenedBallot.exec (m 14) attemptId 6002 1 true).succeeds (at_ 167 w17) = true := by decide +kernel

/-- Any signer, here an arbitrary `b`, submits it. -/
theorem finalize_succeeds (b : AccountId) :
    (FinalizeOpenedBallot.exec b attemptId 6002 1 true).succeeds (at_ 167 w17) = true :=
  succeeds_of_runs finalize_concrete (fun _ _ h => FinalizeOpenedBallot.permissionless h)
witness "iroha.governance.parliament.transition.submit.v1" / "FinalizeOpenedBallot" := finalize_succeeds

end Iroha.Isi.Witness.Parliament
