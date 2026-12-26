import Iroha.Isi.Witness.OracleBase
import Iroha.Isi.Finance.OracleGovernance
import Iroha.Isi.Finance.OracleBindings

/-! Success witnesses of feed registration, the change-proposal lifecycle (propose, vote, rollback)
and the two Twitter binding instructions. -/

namespace Iroha.Isi.Witness.Oracle
open Iroha.Isi.Finance.Oracle

theorem register_succeeds : (Register.exec p1 feed4).succeeds world = true := by decide +kernel
witness "iroha.instruction.v1::oracle::RegisterOracleFeed" := register_succeeds

def proposed : Proposed := ⟨7, feed4, .low, 9, [11]⟩

theorem propose_succeeds : (Propose.exec p1 proposed).succeeds world = true := by decide +kernel
witness "iroha.instruction.v1::oracle::ProposeOracleChange" := propose_succeeds

/-- The world right after `proposed` was submitted. -/
def pendingWorld : World State :=
  {world with fam := storeChange world.fam 7 (newProposal world.fam p1 proposed)}

/-- The single intake approval completes the stage and starts the next one. -/
theorem vote_succeeds : (Vote.exec p2 ⟨7, .intake, true, [12]⟩).succeeds pendingWorld = true := by
  decide +kernel
witness "iroha.instruction.v1::oracle::VoteOracleChangeStage" := vote_succeeds

theorem rollback_succeeds :
    (Rollback.exec p1 7 none "regression").succeeds pendingWorld = true := by decide +kernel
witness "iroha.instruction.v1::oracle::RollbackOracleChange" := rollback_succeeds

/-- A fresh binding of UAID 5 for provider 1, observed at height 10, expiring at 20, backed by a
retained successful report whose value is the digest's low 127 bits. -/
def binding : Binding := ⟨"pep", 4, 5, .following, none, none, 20, 10, 1, 1, 3⟩

def bindingWorld : World State :=
  {world with fam := {state with
    now := 12
    history := fun k => if k = "px" then
      some [⟨"px", 3, 1, 1, .success ⟨4, 0⟩ [], 10, []⟩] else none}}

theorem recordBinding_succeeds :
    (RecordBinding.exec p1 "px" binding).succeeds bindingWorld = true := by decide +kernel
witness "iroha.instruction.v1::oracle::RecordTwitterBinding" := recordBinding_succeeds

/-- The recorded binding is revoked again. -/
def boundWorld : World State :=
  {bindingWorld with fam := setBinding bindingWorld.fam p1 "px" binding}

theorem revokeBinding_succeeds : (RevokeBinding.exec p1 4).succeeds boundWorld = true := by
  decide +kernel
witness "iroha.instruction.v1::oracle::RevokeTwitterBinding" := revokeBinding_succeeds

end Iroha.Isi.Witness.Oracle
