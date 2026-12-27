import ParliamentUpgrade.RestoredEnactment
import ParliamentUpgrade.SchedulePublication
import ParliamentUpgrade.ActivationReadiness
import ParliamentUpgrade.AttestationCoverage
import ParliamentUpgrade.WorklistProgress
import ParliamentUpgrade.BlockStartRefinement

/-! Conditional progress for the stored Parliament schedule, its signed support and
its activation at the effective block. The pass, inputs and block are supplied by
the execution environment. -/
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::pub(super) fn apply(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn attest(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(
-- Rust: crates/iroha_core/src/state.rs::fn apply_block_start_world_transitions<

namespace ParliamentUpgrade.GovernedProgress
open Iroha.Isi.Runtime.ChangeSets
open RestoredEnactment (Readers WorldTables acceptsCut restore)

/-- Observations from G3 and the later block that have to be available for
progress. The attestation state reads the very row that G3 published. -/
structure Window (ctx : Enactment.Context) (cs : ChangeSet) (proposed : Nat) (notice : Notice)
    (b : Upgrade.Block) where
  state : State
  crypto : Crypto
  inputs : List Attestation
  row : state.records cs.id = some (Enactment.scheduled ctx.atPass cs proposed notice (ctx.supportWindow cs))
  committee : state.committee = b.committee
  verify : crypto.verify = b.verify
  started : cs.effective ≤ b.height
  inside : b.height < Upgrade.windowEnd (Enactment.scheduled ctx.atPass cs proposed notice (ctx.supportWindow cs))
  proposalNotice : Iroha.Isi.Runtime.satAdd proposed notice.ms ≤ b.nowMs
  approvalNotice : Iroha.Isi.Runtime.satAdd ctx.atPass.time notice.cushion ≤ b.nowMs
  signed : AttestationCoverage.Covers b (Enactment.scheduled ctx.atPass cs proposed notice (ctx.supportWindow cs)) inputs

/-- Publication for a supplied block-start World containing the signed row. Service
availability ensures the earlier and later work finishes. The target must still
be installable on the store left by the actual earlier changes. -/
def CommitsInWorld (b : Upgrade.Block) (id : Nat) (r : Record) : Prop :=
  ∀ (table : Worklist.Table) (obs : Worklist.Observe) (start : Upgrade.Store)
    (effects : Worklist.Effects) (finish : Upgrade.Store → ActivationRust.FinalChecks) (catalog : Bool),
    (table.map Prod.fst).Nodup → Worklist.Frame effects → (id, r) ∈ table →
    let ws := Worklist.work b.height table obs
    let target : ActivationRust.Work := ⟨id, r, obs id r⟩
    (∀ w ∈ ws, ∀ s, ActivationRust.Available w s) →
    (∀ pre post s, ws = pre ++ target :: post → ActivationRust.runRows b start pre = some s →
      ActivationRust.Clear b start pre ∧ ActivationRust.Installable r.changeSet s (obs id r s)) →
    catalog = true → (∀ final, ActivationRust.runRows b start ws = some final →
      ActivationRust.canCommit (finish final) = true) →
    ∃ final earlier active later,
      Worklist.run catalog b start table obs effects finish = some final ∧
      WorklistProgress.runJournal catalog b start table obs effects finish = some (earlier ++ active :: later, final) ∧
      active.event = some (.activated, id, b.height, some r.changeSet.successor) ∧
      active.record = { r with status := .activated b.height } ∧
      (∀ k d, start.definitions k = some d → final.definitions k = some d) ∧
      (∀ k d, active.store.definitions k = some d → final.definitions k = some d) ∧
      ((∀ row ∈ later, row.outcome ≠ .activated) → final.selection = r.changeSet.successor)

theorem commits_of_authorized {b id r} (authorized : Upgrade.Authorization b id r) : CommitsInWorld b id r := by
  intro table obs start effects finish catalog unique frame found
  dsimp only
  intro available install catalogOk finalOk
  obtain ⟨pre, post, split, publish⟩ := WorklistProgress.ready_in_world (start := start)
    (catalog := catalog) (finish := finish) (obs := obs) unique frame found authorized.scheduled authorized.started
  obtain ⟨s, ran⟩ := ActivationRust.rows_complete (b := b) (start := start) (ws := pre)
    (fun w h => available w (by rw [split]; exact List.mem_append_left _ h))
  obtain ⟨clear, service⟩ := install pre post s split ran
  have ready := ActivationRust.row_ready_of authorized service
  let active := ActivationRust.activatedRow b id r s (obs id r s)
  obtain ⟨final, completed⟩ := ActivationRust.rows_complete (b := b) (start := active.store) (ws := post)
    (fun w h => available w (by rw [split]; exact List.mem_append_right _ (List.mem_cons_of_mem _ h)))
  have allRan : ActivationRust.runRows b start (Worklist.work b.height table obs) = some final := by
    rw [split, RustRefinement.runRows_append _ _ _ _ clear, ran]
    simpa [ActivationRust.runRows, ActivationRust.runRowsFrom, ActivationRust.stepRow,
      ActivationRust.advance, ActivationRust.runRow_of_ready ready, active, ActivationRust.activatedRow,
      show (Upgrade.Outcome.activated == Upgrade.Outcome.skipped) = false from rfl] using completed
  obtain ⟨doneBlock, earlier, later, journal, _, event, _, last⟩ :=
    publish s final ran clear ready completed catalogOk (finalOk final allRan)
  exact ⟨final, earlier, active, later, doneBlock, journal, event, rfl,
    fun _ _ old => Upgrade.fold_preserves_definitions (ActivationRust.completed_rows allRan) old,
    fun _ _ old => Upgrade.fold_preserves_definitions (ActivationRust.completed_rows completed) old, last⟩

/-- Witnesses native publication and the exact activation event under the stated
host, timing and participation conditions. Relay order is arbitrary. Delivery
includes a journal of all attempts and retains each signer's strongest evidence. -/
theorem restored_schedule_progress
    [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]
    {r : Readers P H D} {c : RestoreRust.Calls S R} {d i o m bodies results cert aux}
    {cut key facts chain} {otherHeights : A → SnapshotHeight.StoredAttempt} {otherChecks}
    {view : W → WorldTables S P H D R A} {rollback : W → B → Except E (WorldTables S P H D R A)}
    {world : W} {budget : B} {ctx : Enactment.Context} {cs : ChangeSet} {proposed : Nat} {notice : Notice}
    (snapshot : SnapshotCuts.validate view rollback (SnapshotCuts.checkBool (acceptsCut r c d otherHeights otherChecks))
      () world chain ctx.network cut budget = .ok ())
    (stored : (key, Sum.inl ⟨i, o, .schedule cs proposed notice, m, bodies, results, cert, aux, facts⟩) ∈ (view world).attempts)
    {schedule : ScheduleAdmission.Host} {g : G3Rust.Host} {oldReceipt : Option Enactment.Receipt}
    {e : ReceiptRefinement.Env α} {xs : List (ReceiptRefinement.Raw α)} {payload : Enactment.Receipt → α}
    (headerHeight createdMs : UInt64) (peers : List Peer) (keyOf : Peer → Nat)
    (verify : Attestation → Bool) :
    let b := BlockStart.block headerHeight createdMs peers keyOf verify
    let initial := Enactment.scheduled ctx.atPass cs proposed notice (ctx.supportWindow cs)
    ∃ p, restore r c d i o (.schedule cs proposed notice) ctx.network m bodies results cert .certified aux = some p ∧
    (RestoredEnactment.expected r (r.head m.expectedHead) = none →
    SchedulePublication.Ready ctx schedule g p.certificate cs oldReceipt →
    ReceiptCustody.admits (RustRefinement.blockView e payload) (ReceiptRefinement.viewVec xs)
      (SchedulePublication.receipt ctx p.certificate) →
    ∀ window : Window ctx cs proposed notice b,
    let receipt := SchedulePublication.receipt ctx p.certificate
    G3Rust.rustG3Item g (RustRefinement.custodyContext (ScheduleAdmission.context schedule ctx) e xs payload)
      p.certificate ⟨ScheduleAdmission.findRow schedule cs.id, none, oldReceipt⟩ =
      ⟨true, ⟨some initial, some .enacted, some receipt⟩, some receipt⟩ ∧
    ReceiptRefinement.admit e (RustRefinement.raw payload receipt) xs = (none, xs ++ [RustRefinement.raw payload receipt]) ∧
    Parliament.ApprovalRule .policy p.emergency p.evidence.policy.tally ∧
    ∃ (next : State) (votes : List Attestation), next.records cs.id = some {initial with attestations := votes} ∧
      AttestationCoverage.Delivery initial [] window.inputs votes ∧
      AttestationRust.Trace initial votes ∧ CommitsInWorld b cs.id {initial with attestations := votes} ∧
      ∀ store x, ActivationRust.Installable cs store x →
      ∃ outcome, ActivationRust.runRow b cs.id {initial with attestations := votes} store x = some outcome ∧
      outcome.record = {initial with attestations := votes, status := .activated b.height} ∧
      outcome.store.selection = cs.successor ∧
      outcome.event = some (.activated, cs.id, b.height, some cs.successor)) := by
  dsimp only
  let b := BlockStart.block headerHeight createdMs peers keyOf verify
  obtain ⟨p, restored, _⟩ := RestoredEnactment.certified_in_snapshot snapshot stored
  refine ⟨p, restored, ?_⟩
  intro absent ready capacity window
  obtain ⟨_, action, expect, _, ⟨checked⟩⟩ := RestoredEnactment.restore_checked restored
  obtain ⟨published, custody⟩ := SchedulePublication.publish ready
    (show p.certificate.action = _ from action) (show p.certificate.expected = none from expect.trans absent) capacity
  let initial := Enactment.scheduled ctx.atPass cs proposed notice (ctx.supportWindow cs)
  obtain ⟨next, votes, _, kept, log, trace, allVotes⟩ := AttestationCoverage.covered_relay
    (r := initial) window.crypto window.state AttestationRust.Trace.empty
    window.row window.committee window.verify rfl window.started window.inside window.signed (by simp)
  let voted := {initial with attestations := votes}
  have auth : Upgrade.Authorization b cs.id voted :=
    ⟨rfl, window.started, window.inside, window.proposalNotice, window.approvalNotice, allVotes⟩
  have approval := ((Parliament.certificate_iff ..).mp (RustRefinement.certificate_valid checked)).2.1
  refine ⟨published, custody, approval, next, votes, kept, log, trace, commits_of_authorized auth, ?_⟩
  intro store x install
  exact ⟨_, ActivationRust.runRow_of_ready (ActivationRust.row_ready_of auth install), rfl, rfl, rfl⟩

end ParliamentUpgrade.GovernedProgress
