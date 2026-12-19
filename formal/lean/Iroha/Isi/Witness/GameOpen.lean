import Iroha.Isi.Witness.GameBase

/-! Success witnesses of opening a game session (through its characterization, because
`openSession` is noncomputable), registering and verifying an execution proof, joining, staking an item
and expiring an unfilled lobby. -/

namespace Iroha.Isi.Witness.Game
open Iroha Iroha.Isi.Game

theorem open_succeeds : (openSession ctx host openArgs).succeeds w0 = true := by
  refine Prog.succeeds_iff.2 ⟨(), opened, (openSession_ok).2 ⟨?_, (openScale w0.fam w0.ledger openArgs).getD 0, ?_, ?_, ?_, ?_, rfl⟩⟩
  · exact passed_of_all (by decide +kernel)
  · decide +kernel
  · intro k hk
    have : k ≠ ⟨alice, usd, .global⟩ ∧ k ≠ ⟨bob, usd, .global⟩ := by
      constructor <;> (intro h; subst h; cases hk)
    simp [w0, ledger, this.1, this.2]
  · decide +kernel
  · exact ⟨by decide, passed_of_all (by decide +kernel)⟩
witness "iroha.instruction.v1::game::OpenGameSessionV1" := open_succeeds

theorem profile_succeeds : (registerProfile ctx 0).succeeds w0 = true := by decide +kernel
witness "iroha.instruction.v1::game::RegisterExecutionProofProfileV1" := profile_succeeds

def proof : Proof := ⟨1, 0, ⟨0, 3, 5, 9, 6, 11, 17⟩, []⟩

theorem verify_succeeds : (verifyProof ctx proof).succeeds w0 = true := by decide +kernel
witness "iroha.instruction.v1::game::VerifyExecutionProofV1" := verify_succeeds

/-- Alice joins and pays the stake of 100 into the session's custody. -/
theorem join_succeeds : (joinSession ctx alice (joinArgs keyA)).succeeds opened = true := by
  decide +kernel
witness "iroha.instruction.v1::game::JoinGameSessionV1" := join_succeeds

def joinedA : World (State Unit) := after (joinSession ctx alice (joinArgs keyA)) opened
def joinedAB : World (State Unit) := after (joinSession ctx bob (joinArgs keyB)) joinedA

/-- Alice wagers her item `⟨5, 5⟩` in the lobby. -/
theorem stake_succeeds : (stakeItem ctx alice ⟨3, ⟨5, 5⟩, 9⟩).succeeds joinedAB = true := by
  decide +kernel
witness "iroha.instruction.v1::game::StakeGameItemV1" := stake_succeeds

/-- Only one player joined and the lobby deadline 20 has passed: the stake is refunded. -/
theorem expire_succeeds : (expire (at_ 21) 3).succeeds joinedA = true := by decide +kernel
witness "iroha.instruction.v1::game::ExpireGameSessionV1" := expire_succeeds

end Iroha.Isi.Witness.Game
