import Iroha.Isi.Witness.GameOpen

/-! Success witnesses of playing a game session: start, challenge, deadline advance, input commit and
reveal, the terminal checkpoint, settlement (immediate and deferred) and the payout claim. Alice and
bob are both in; every world is the model's own successor of the previous instruction. -/

namespace Iroha.Isi.Witness.Game
open Iroha Iroha.Isi.Game

theorem start_succeeds : (start ctx 3).succeeds joinedAB = true := by decide +kernel
witness "iroha.instruction.v1::game::StartGameSessionV1" := start_succeeds

def started : World (State Unit) := after (start ctx 3) joinedAB

/-- A terminal checkpoint at tick 2, signed by both seats. -/
def terminal : CheckpointArgs := ⟨3, ⟨⟨3, 0, 2, 11, 21, true⟩, [⟨0, sig⟩, ⟨1, sig⟩]⟩, none⟩

theorem checkpoint_succeeds : (commitCheckpoint ctx terminal).succeeds started = true := by
  decide +kernel
witness "iroha.instruction.v1::game::CommitGameCheckpointV1" := checkpoint_succeeds

theorem challenge_succeeds : (challenge ctx 3 0 0 sig).succeeds started = true := by decide +kernel
witness "iroha.instruction.v1::game::ChallengeGameSessionV1" := challenge_succeeds

def selecting : World (State Unit) := after (challenge ctx 3 0 0 sig) started

/-- The challenge deadline 40 has passed at height 41. -/
theorem advanceDeadline_succeeds : (advanceDeadline (at_ 41) 3).succeeds selecting = true := by
  decide +kernel
witness "iroha.instruction.v1::game::AdvanceGameDeadlineV1" := advanceDeadline_succeeds

def committing : World (State Unit) := after (advanceDeadline (at_ 41) 3) selecting

def inputOf (slot : Nat) : InputCommit := ⟨3, 0, 0, slot, 16, sig⟩

theorem commitInputs_succeeds : (commitInputs (at_ 41) (inputOf 0)).succeeds committing = true := by
  decide +kernel
witness "iroha.instruction.v1::game::CommitGameInputsV1" := commitInputs_succeeds

def revealing : World (State Unit) :=
  after (commitInputs (at_ 41) (inputOf 1)) (after (commitInputs (at_ 41) (inputOf 0)) committing)

theorem reveal_succeeds : (reveal (at_ 41) ⟨3, 0, 0, 0, [1], 0⟩).succeeds revealing = true := by
  decide +kernel
witness "iroha.instruction.v1::game::RevealGameInputsV1" := reveal_succeeds

def proving : World (State Unit) := after (commitCheckpoint ctx terminal) started

def theProof : Proof := ⟨1, 0, ⟨0, 3, 5, 9, 6, 11, 17⟩, []⟩
def outcome : Outcome := ⟨2, [0], []⟩

/-- Alice wins the whole pool of 200. -/
theorem settle_succeeds : (settle ctx 3 theProof outcome).succeeds proving = true := by decide +kernel
witness "iroha.instruction.v1::game::SettleGameSessionV1" := settle_succeeds

/-- The asset family defers the payout, so alice's award of 200 stays claimable. -/
def deferred : World (State Unit) :=
  after (settle { ctx with kernel := deferring } 3 theProof outcome) proving

theorem claim_succeeds : (claim ctx alice ⟨3, 0, 200, alice⟩).succeeds deferred = true := by
  decide +kernel
witness "iroha.instruction.v1::game::ClaimGamePayoutV1" := claim_succeeds

end Iroha.Isi.Witness.Game
