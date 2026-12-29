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
def terminal : GameCheckpointArgs := ⟨3, ⟨3, 0, 2, 11, 21, true⟩, [⟨0, sig⟩, ⟨1, sig⟩], none⟩

theorem checkpoint_succeeds : (commitGameCheckpoint ctx terminal).succeeds started = true := by
  decide +kernel
witness "iroha.instruction.v1::game::CommitGameCheckpointV1" := checkpoint_succeeds

/-- Relabelling the same valid certificate as Stock fails even under selection. -/
theorem stock_checkpoint_rejects_generic_session :
    (commitStockCheckpoint { ctx with policy := ⟨none, .admitting⟩ }
      terminal.dispatch.toStockCheckpointArgs).succeeds started = false := by
  decide +kernel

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

def proving : World (State Unit) := after (commitGameCheckpoint ctx terminal) started

def theProof : Proof := ⟨1, 0, ⟨0, 3, 5, 9, 6, 11, 17⟩, []⟩
def outcome : Outcome := ⟨2, [0], []⟩

/-- Alice wins the whole pool of 200. -/
theorem settle_succeeds : (settleGameSession ctx 3 theProof outcome).succeeds proving = true := by
  decide +kernel
witness "iroha.instruction.v1::game::SettleGameSessionV1" := settle_succeeds

/-- The asset family defers the payout, so alice's award of 200 stays claimable. -/
def deferred : World (State Unit) :=
  after (settleGameSession { ctx with kernel := deferring } 3 theProof outcome) proving

theorem claim_succeeds : (claim ctx alice ⟨3, 0, 200, alice⟩).succeeds deferred = true := by
  decide +kernel
witness "iroha.instruction.v1::game::ClaimGamePayoutV1" := claim_succeeds

/-! Stock witnesses use two symbolic images for the initial and sixth ticks. The adapters
recognize one fixed prefix and test the handler independently of the race implementation. -/

def stockProof : Proof :=
  { theProof with profile := 1, payload := [83, 67, 80, 49] ++ List.replicate 48 7 }
def stockOutcome : Outcome := { outcome with tick := 6 }

def stockCtx : Ctx Unit :=
  { ctx with policy := ⟨none, .admitting⟩, crypto := { crypto with
      compiled := fun i => some ⟨i, false⟩
      initialStockState := fun _ n => if n = 2 then some [0] else none
      acceptStockCheckpoint := fun s b data =>
        if s.simulation == [0] && b.tick == 6 && data == List.replicate 12 1 then some [6]
        else none
      advanceStockState := fun s =>
        if s.simulation == [0] && s.nextTick == 6 then some ([6], true) else none
      stockFromState := fun s =>
        if s.profile == 1 && s.simulation == [6] then some (stockProof, stockOutcome) else none
      stockFromReplay := fun s =>
        if s.checkpoint.any (fun c => c.body.terminal && c.replay == List.replicate 12 1)
        then some (stockProof, stockOutcome) else none } }

def stockLobbyWith (stake : Nat) : World (State Unit) :=
  let m := { manifest with profile := 1, maxTicks := 8100, batchTicks := 6, maxInput := 12 }
  let args := { openArgs with manifest := m, stake := stake }
  let s := sealed stockCtx (newSession stockCtx 0 args)
  { opened with fam := stored (withProfile stockCtx fam0 1) s }

def stockLobby := stockLobbyWith 0

def paidStockCtx := { stockCtx with policy := ⟨some usd, .admitting⟩ }

def restrictedStockCtx := { stockCtx with policy := ⟨none, .restricted⟩ }

theorem stock_profile_requires_open_admission :
    (registerProfile { stockCtx with policy := ⟨none, .dormant⟩ } 1).succeeds w0 = false ∧
    (registerProfile stockCtx 1).succeeds w0 = true ∧
    (registerProfile restrictedStockCtx 1).succeeds w0 = false := by
  decide +kernel

theorem restricted_stock_rejects_new_seat :
    (joinSession restrictedStockCtx alice { joinArgs ⟨1, .mlDsa65⟩ with stake := 0 }).succeeds
      stockLobby = false := by
  decide +kernel

/-- The proof qualification bit is false in stockCtx. Two distinct Stock
    entrants can fund a race under the selected root asset. -/
theorem paid_stock_seats_succeed :
    (joinSession paidStockCtx bob (joinArgs ⟨2, .mlDsa65⟩)).succeeds
      (after (joinSession paidStockCtx alice (joinArgs ⟨1, .mlDsa65⟩)) (stockLobbyWith 100)) = true := by
  decide +kernel

theorem paid_stock_missing_asset_rejected :
    (joinSession stockCtx alice (joinArgs ⟨1, .mlDsa65⟩)).succeeds (stockLobbyWith 100) = false := by
  decide +kernel

theorem paid_stock_wrong_asset_rejected :
    (joinSession { stockCtx with policy := ⟨some ⟨2⟩, .admitting⟩ }
      alice (joinArgs ⟨1, .mlDsa65⟩)).succeeds (stockLobbyWith 100) = false := by
  decide +kernel

def stockStarted : World (State Unit) :=
  let a := after (joinSession stockCtx alice { joinArgs ⟨1, .mlDsa65⟩ with stake := 0 }) stockLobby
  let b := after (joinSession stockCtx bob { joinArgs ⟨2, .mlDsa65⟩ with stake := 0 }) a
  after (start stockCtx 3) b

/-- The adapter decides the forced batch on the track. The same six ticks can
end the race, continue it, or be refused as an invalid transition. -/
theorem stock_forced_batch_uses_engine :
    let phase := fun (result : Option Bool) =>
      let c := {stockCtx with crypto := {stockCtx.crypto with
        advanceStockState := fun _ => result.map (fun over => ([6], over))}}
      (stockStarted.fam.sessions 3).bind fun s =>
        let t := {s with phase := .reveal, reveals := s.players.map (fun _ => some (List.replicate 12 0))}
        (advanceBatch c t false).map Session.phase
    phase (some true) = some .proof ∧ phase (some false) = some .commit ∧ phase none = none := by
  decide +kernel

def stockPrefix (signature : Sig) : StockCheckpointArgs :=
  ⟨3, ⟨⟨3, 0, 6, 11, 21, false⟩, [⟨0, signature⟩, ⟨1, signature⟩], List.replicate 12 1⟩, none⟩

/-- A rival buys a thousand blocks within the minimum time and still cannot end the selection.
Time alone does not end it either. Both limits together do. -/
theorem stock_blocks_cannot_cut_selection :
    let w := after (challenge stockCtx 3 0 0 ⟨3309, 0⟩) stockStarted
    (advanceDeadline { stockCtx with height := 1040, time := 180000 } 3).succeeds w = false ∧
    (advanceDeadline { stockCtx with height := 40, time := 180001 } 3).succeeds w = false ∧
    (advanceDeadline { stockCtx with height := 41, time := 180001 } 3).succeeds w = true := by
  decide +kernel

/-- A nonparticipant can submit the Stock prefix with both ML-DSA-65 signatures. -/
theorem stock_checkpoint_succeeds :
    (commitStockCheckpoint stockCtx (stockPrefix ⟨3309, 0⟩)).succeeds stockStarted = true := by
  decide +kernel
witness "iroha.instruction.v1::game::CommitStockCheckpointV1" := stock_checkpoint_succeeds

/-- A correct certificate cannot activate the replay release. -/
theorem dormant_stock_checkpoint_rejected :
    (commitStockCheckpoint { stockCtx with policy := ⟨none, .dormant⟩ }
      (stockPrefix ⟨3309, 0⟩)).succeeds stockStarted = false := by
  decide +kernel

theorem restricted_stock_checkpoint_succeeds :
    (commitStockCheckpoint restrictedStockCtx (stockPrefix ⟨3309, 0⟩)).succeeds stockStarted = true := by
  decide +kernel

theorem installed_checkpoint_rejects_stock_session :
    let a := stockPrefix ⟨3309, 0⟩
    (commitGameCheckpoint stockCtx ⟨a.id, a.checkpoint.body, a.checkpoint.sigs, a.frontier⟩).succeeds
      stockStarted = false := by
  decide +kernel

/-- Even when the abstract verifier accepts all inputs, an Ed25519 signature length fails. -/
theorem stock_checkpoint_rejects_short_signatures :
    (commitStockCheckpoint stockCtx (stockPrefix sig)).succeeds stockStarted = false := by
  decide +kernel

/-- The same certificate cannot be submitted under a non-ML-DSA spending authority. -/
theorem stock_checkpoint_rejects_wrong_submitter :
    (commitStockCheckpoint { stockCtx with relayer := ⟨77⟩ } (stockPrefix ⟨3309, 0⟩)).succeeds
      stockStarted = false := by
  decide +kernel

def stockProving : World (State Unit) :=
  let a := stockPrefix ⟨3309, 0⟩
  let certificate := { a.checkpoint with body := { a.checkpoint.body with terminal := true } }
  after (commitStockCheckpoint stockCtx { a with checkpoint := certificate }) stockStarted

theorem stock_start_and_checkpoint_store_images :
    (stockStarted.fam.sessions 3).map (·.simulation) = some [0] ∧
    (stockProving.fam.sessions 3).map (·.simulation) = some [6] := by
  decide +kernel

/-- A successful forced step may end the race with both drivers active before the cap.
The adapter rejects the same batch if its starting image is missing. -/
theorem stock_batch_uses_reported_finish :
    (stockStarted.fam.sessions 3).any (fun s =>
      let t := { s with phase := .reveal, reveals := [some [1], some [1]] }
      (advanceBatch stockCtx t false).any (fun u =>
        u.phase == .proof && u.simulation == [6] && u.nextTick == 6 && u.active.length == 2) &&
      (advanceBatch stockCtx { t with simulation := [] } false).isNone) = true := by
  decide +kernel

theorem stock_history_checks_phase_image_and_coverage :
    (stockProving.fam.sessions 3).any (fun s =>
      let check := fun t => verifiedHistory stockCtx.crypto t stockProof stockOutcome
      check s && !(check { s with phase := .commit }) && !(check { s with phase := .reveal }) &&
      !(check { s with simulation := [] }) && !(check { s with nextTick := 13 })) = true := by
  decide +kernel

theorem stock_envelope_checks_magic_and_encoded_length :
    stockEnvelope stockCtx.crypto { stockProof with payload := List.replicate 52 7 } = false ∧
    stockEnvelope { stockCtx.crypto with stockEnvelopeBytes := fun _ => 1024 } stockProof = true ∧
    stockEnvelope { stockCtx.crypto with stockEnvelopeBytes := fun _ => 1025 } stockProof = false := by
  decide +kernel

/-- A declared result covers at most one additional forced batch and cannot
settle while the session is still collecting commitments. -/
theorem stock_settlement_requires_sealed_covered_history :
    let accepts := fun phase next => (stockProving.fam.sessions 3).any fun s =>
      verifiedHistory stockCtx.crypto {s with phase := phase, nextTick := next} stockProof stockOutcome
    accepts .proof 12 = true ∧ accepts .proof 13 = false ∧ accepts .commit 6 = false := by
  decide +kernel

/-- A forced race ends after six ticks with both drivers still active. The last reveal must
advance the retained state and open settlement. A rejected adapter step cannot be saved. -/
theorem stock_forced_finish :
    let c := { stockCtx with height := 41, time := 180001 }
    let challenged := after (challenge stockCtx 3 0 0 ⟨3309, 0⟩) stockStarted
    let forced := after (advanceDeadline c 3) challenged
    let commit := fun i => commitInputs c { inputOf i with sig := ⟨3309, 0⟩ }
    let both := after (commit 1) (after (commit 0) forced)
    let controls := fun i => InputReveal.mk 3 0 0 i (List.replicate 12 1) 0
    let first := after (reveal c (controls 0)) both
    let done := after (reveal c (controls 1)) first
    let refusing := { c with crypto := { c.crypto with advanceStockState := fun _ => none } }
    (reveal refusing (controls 1)).succeeds first = false ∧
    (settleStockSession c 3 stockProof stockOutcome).succeeds done = true := by
  decide +kernel

/-- The proof of a selected terminal history can still settle after admission closes. -/
theorem stock_settlement_succeeds :
    (settleStockSession restrictedStockCtx 3 stockProof stockOutcome).succeeds stockProving = true := by
  decide +kernel
witness "iroha.instruction.v1::game::SettleStockSessionV1" := stock_settlement_succeeds

theorem settlement_requires_the_correct_selected_wire :
    (settleGameSession stockCtx 3 stockProof stockOutcome).succeeds stockProving = false ∧
    (settleStockSession stockCtx 3 theProof outcome).succeeds proving = false ∧
    (settleStockSession { stockCtx with policy := ⟨none, .dormant⟩ } 3 stockProof stockOutcome).succeeds
      stockProving = false := by
  decide +kernel

theorem stock_settlement_rechecks_authority_and_history :
    (settleStockSession { stockCtx with relayer := ⟨77⟩ } 3 stockProof stockOutcome).succeeds
      stockProving = false ∧
    (settleStockSession stockCtx 3 { stockProof with payload := [] } stockOutcome).succeeds
      stockProving = false := by
  decide +kernel

end Iroha.Isi.Witness.Game
