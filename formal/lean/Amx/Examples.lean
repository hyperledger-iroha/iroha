import Amx.Settlement
import Iroha.Isi.Witness.AmxParticipant
import Iroha.Isi.Amx.Veto

/-! Executable boundary cases using the ISI witness ledgers and abstract cryptography.
The coordinator trace starts with zero AMX transactions and two registered data spaces.
Only the vote and settlement examples rely on the fixture's permissive proof predicates. -/

-- Rust: crates/iroha_core/src/sumeragi/amx/native/tests.rs::fn native_amx_pruning_retires_only_closed_records_and_preserves_late_delivery(
-- Rust: crates/iroha_core/src/sumeragi/amx/native/tests.rs::fn native_amx_certified_commit_reserves_receiver_capacity_and_survives_tighter_limit(
-- Rust: crates/iroha_core/src/sumeragi/amx/native/tests.rs::fn native_amx_full_receiver_votes_no_and_certified_abort_reserves_refund_capacity(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tests.rs::fn sumeragi_amx_commit_needs_every_yes_by_the_deadline(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tests.rs::fn sumeragi_amx_first_no_or_the_deadline_aborts(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tests.rs::fn sumeragi_amx_participant_escrows_once_and_applies_on_commit(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tests.rs::fn sumeragi_amx_delayed_decisions_survive_three_rotations_and_restart(

namespace Amx.Examples
open Iroha Iroha.Isi.Amx Iroha.Isi.Witness.Amx

private def initial : Sys Unit := ⟨⟨noLedger, noAuthz, twoSpaces⟩, gctx.height, gctx.time, fun _ => pbase⟩
private def begun : Sys Unit := { initial with coordinator := after (begin gctx tx) initial.coordinator }
private def due : Sys Unit := { begun with time := tx.expires }
private def resolved : Sys Unit := { due with coordinator :=
  { due.coordinator with fam := closeBlock due.coordinator.fam due.height due.time } }

private theorem beginStep : SysStep crypto initial begun := by
  have h := Prog.succeeds_iff.mp begin_succeeds
  obtain ⟨u, v, hv⟩ := h
  show SysStep crypto initial { initial with coordinator := after (begin gctx tx) initial.coordinator }
  apply SysStep.begin gctx tx _ rfl rfl rfl
  change (begin gctx tx).run ⟨noLedger, noAuthz, twoSpaces⟩ = .ok ((), after (begin gctx tx) _)
  simp [after, initial, hv]

private theorem initiallyPending : Pending begun.coordinator.fam txBegun :=
  ⟨newEntry gctx twoSpaces tx, by decide +kernel, rfl, rfl⟩

/-- No votes arrive. The next committed block hits the exact signed time cutoff while its
height is still below the deadline. Thereafter the example may stutter forever. -/
private def deadlines : Nat → Sys Unit
  | 0 => initial
  | 1 => begun
  | 2 => due
  | _+3 => resolved

private def deadlineTrace : Trace Unit crypto where
  atStep := deadlines
  next
    | 0 => beginStep
    | 1 => .tick begun.height tx.expires (by decide) (by decide)
    | 2 => .close
    | _+3 => .tick _ _ (Nat.le_refl _) (Nat.le_refl _)

/-- The deadline theorem has an execution with an actual successful Begin, a durable Abort
at time equality, and a pruned coordinator row. -/
theorem abort_after_begin : SysReachable crypto initial resolved ∧
    resolved.coordinator.fam.entries = [] ∧ ∀ j ≥ 3, Decided (deadlineTrace.atStep j).coordinator.fam 3 .abort := by
  refine ⟨deadlineTrace.reaches (i := 0) (j := 3) (by decide), by decide +kernel, ?_⟩
  have := due_close_aborts (f := due.coordinator.fam) (b := txBegun)
    (h := due.height) (t := due.time) initiallyPending (by decide)
  exact fun j hj => deadlineTrace.decided_later (i := 3) hj this

private def idle : Trace Unit crypto where
  atStep := fun | 0 => initial | _+1 => begun
  next
    | 0 => beginStep
    | _+1 => .tick _ _ (Nat.le_refl _) (Nat.le_refl _)

/-- A real Begin followed by stuttering produces no decision. Local wall-clock passage cannot
replace the assumption that a global deadline block or a deciding vote is finalized. -/
theorem idle_open_forever : ∀ i, Pending (idle.atStep (i+1)).coordinator.fam txBegun ∧
    ∀ o, ¬Decided (idle.atStep (i+1)).coordinator.fam txBegun.tx o := by
  intro i
  refine ⟨initiallyPending, fun o => ?_⟩
  change ¬Decided begun.coordinator.fam txBegun.tx o
  cases o <;> unfold Decided <;> decide +kernel

private def firstYes : World GState := after (relay gctx voteProof) begun.coordinator
private def vote₂ (v : Option Nat) : RecordProof := ⟨.prepared ⟨3, 2, v⟩, block1⟩
private def finalVote (ctx : GCtx) (v : Option Nat) : GState := (after (relay ctx (vote₂ v)) firstYes).fam

/-- The same first Yes can be retried without adding a vote. The other participant can commit
at the last allowed height, can veto, or can arrive exactly at expiry and be aborted at close. -/
theorem votes_and_deadlines :
    (after (relay gctx voteProof) firstYes).fam.entries = firstYes.fam.entries ∧
    (finalVote { gctx with height := tx.deadline } (some 88)).written =
      [.begun txBegun, .decision ⟨3, .commit⟩] ∧
    (finalVote gctx none).written = [.begun txBegun, .decision ⟨3, .abort⟩] ∧
    (finalVote { gctx with time := tx.expires } (some 88)).written = [.begun txBegun] ∧
    (closeBlock (finalVote { gctx with time := tx.expires } (some 88)) gctx.height tx.expires).written =
      [.begun txBegun, .decision ⟨3, .abort⟩] := by decide +kernel

private def decideArgs (o : Outcome) : SettleArgs :=
  { commitArgs with proof := { commitArgs.proof with record := .decision ⟨3, o⟩ } }

/-- One rooted ledger actually debits the 40-unit leg, then pays it or refunds it. Both
branches run the full modeled Settle and leave zero in custody. -/
theorem release_or_refund : ∀ o,
    (settle pctx (decideArgs o)).succeeds prepared = true ∧
    (attempt pctx (decideArgs o) prepared).ledger.amount payerKey = (if o = .commit then 60 else 100) ∧
    (attempt pctx (decideArgs o) prepared).ledger.amount { payerKey with account := payee } =
      (if o = .commit then 40 else 0) ∧
    (attempt pctx (decideArgs o) prepared).ledger.amount (custodyOf custody leg) = 0 := by
  intro o; cases o <;> decide +kernel

/-- Three effective handoffs move the prepared transaction's decision epoch
outside both live slots. All three use the registered native instruction model. -/
private def rotated : World (PState Unit) :=
  let second := after (globalHandoff pctx 1 boundary) prepared
  let third := after (globalHandoff pctx 1 ⟨3, 2, 200, 300, some ⟨3, 201, 300, 9⟩⟩) second
  after (globalHandoff pctx 1 ⟨4, 3, 300, 400, some ⟨4, 301, 400, 10⟩⟩) third

/-- This certificate fixture accepts only the originally enrolled first epoch
of the global tracker and the exact certified block. Its inclusion predicate
also binds the precise decision. -/
private def delayedCtx (o : Outcome) : PCtx Unit :=
  { pctx with crypto := { crypto with
      certified := fun _ global epoch block => global && epoch == epoch1 && block == commitArgs.proof.block
      included := fun _ record => record == .decision ⟨3, o⟩ } }

/-- A retained authority pays or refunds the original escrow after all three rotations.
Changing the certified block refuses settlement on that same ledger. -/
theorem delayed_after_three_handoffs (o : Outcome) :
    (rotated.fam.participant.map (fun p => (p.tracker.current.number, p.contexts))) =
      some (4, [epoch1]) ∧
    (settle (delayedCtx o) (decideArgs o)).succeeds rotated = true ∧
    (attempt (delayedCtx o) (decideArgs o) rotated).ledger.amount (custodyOf custody leg) = 0 ∧
    (settle (delayedCtx o) { decideArgs o with proof.block.id := 999 }).succeeds rotated = false := by
  cases o <;> decide +kernel

/-- The watermark is past the deadline. The funded Yes survives all three handoffs.
Its settlement reclaims the record in that same publication. Restoring the closed
record without its vote would be an error. -/
theorem late_settlement_reclaims (o : Outcome) :
    let result := attempt (delayedCtx o) (decideArgs o) rotated
    rotated.fam.participant.any (fun p =>
      (Resident.rows p).length == 1 && Resident.validate pctx.effects p (Resident.rows p)) = true ∧
    result.fam.participant.any (fun p =>
      p.prepared.isEmpty && (Resident.rows p).isEmpty &&
      Resident.validate pctx.effects p (Resident.rows p) &&
      !(Resident.validate pctx.effects p p.escrows)) = true := by
  cases o <;> decide +kernel

/-- An open orphan reaches validation. A timely Commit must retain a row with
exactly the certified outcome and the committed original payment. -/
theorem resident_linkage :
    prepared.fam.participant.any (fun p =>
      let orphan := { p with prepared := [] }
      (Resident.rows orphan).length == 1 &&
      !(Resident.validate pctx.effects orphan (Resident.rows orphan))) = true ∧
    (attempt pctx commitArgs prepared).fam.participant.any (fun p =>
      let xs := Resident.rows p
      Resident.validate pctx.effects p xs && !(Resident.validate pctx.effects p []) &&
      !(Resident.validate pctx.effects p (xs.map fun s => { s with settled := some .abort })) &&
      !(Resident.validate pctx.effects p (xs.map fun s => { s with leg.amount := 41 }))) = true := by
  decide +kernel

/-- The payment to the original payee is refused, while funding itself is allowed. -/
private def denied : PCtx Unit :=
  { pctx with kernel := { kernelOk with
      delivery := fun _ _ payment => if payment = leg then some false else some true } }

theorem denied_delivery_votes_no :
    let instruction := prepare denied operator prepareArgs
    let result := after instruction registered
    instruction.succeeds registered = true ∧
    result.fam.written = [.prepared ⟨3, 1, none⟩] ∧
    escrowsOf result.fam = [] ∧ result.ledger.amount payerKey = 100 ∧
    result.ledger.amount (custodyOf custody leg) = 0 := by decide +kernel

/-- Neither an inconclusive preflight nor a failed custody debit publishes a vote. -/
theorem admission_faults_stop_prepare :
    let failed := { pctx with kernel := { kernelOk with delivery := fun _ _ _ => none } }
    let unfunded := { pctx with kernel := { kernelOk with fundingAllowed := fun _ _ _ => false } }
    (prepare failed operator prepareArgs).succeeds registered = false ∧
    (prepare unfunded operator prepareArgs).succeeds registered = false := by decide +kernel

/-- After the 40-unit Yes, the same incoming restriction and loss of the approval
leave both certified outcomes executable exactly once. -/
theorem policy_change_after_yes (o : Outcome) :
    let w := { prepared with authz := noAuthz }
    let result := attempt denied (decideArgs o) w
    (settle denied (decideArgs o)).succeeds w = true ∧
    result.ledger.amount payerKey = (if o = .commit then 60 else 100) ∧
    result.ledger.amount { payerKey with account := payee } = (if o = .commit then 40 else 0) ∧
    result.ledger.amount (custodyOf custody leg) = 0 ∧
    (settle denied (decideArgs o)).succeeds result = false := by
  cases o <;> decide +kernel

/-- A certified decision still requires the exact account and the funded balance. -/
theorem structural_failure_keeps_escrow :
    let missing := { prepared with ledger := { prepared.ledger with
      account := fun a => a != payee && prepared.ledger.account a } }
    let empty := { prepared with ledger := prepared.ledger.setBal (custodyOf custody leg) none }
    (settle denied commitArgs).succeeds missing = false ∧
    (attempt denied commitArgs missing).ledger.amount (custodyOf custody leg) = 40 ∧
    (settle denied commitArgs).succeeds empty = false := by decide +kernel

end Amx.Examples
