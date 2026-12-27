import Amx.Settlement
import Amx.DecisionContext

/-! Settlement of the original transparent Yes escrow after the participant observes
Global heights and epoch handoffs. Amounts use the ledger after maintenance charges
and before the principal and any reserved payment fee are released. On a private
root, sponsor backing must be disjoint from payer, beneficiary, AMX custody and
any payment treasury for that currency. Prepare checks disjointness before Yes,
including while a selected guard reserves the account ahead of program activation.
Selection must preserve already opened escrows. These are premises on the Rust
instantiation of the kernel, outside the history proof. -/

-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn retained(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn precheck_numeric_asset_transfer_delta_exact_with_control_policy(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_resolved_numeric_asset_transfer_policies(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_not_private_fee_custody(
-- Rust: crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::pub(crate) fn custody_protected(
-- Rust: crates/iroha_core/src/runtime/catalog/private_sponsorship.rs::pub(crate) fn check_transition(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn settle<E: AmxEscrow>(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn settle_prepared<E: AmxEscrow>(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/participant.rs::fn observe(
-- Rust: crates/iroha_core/src/sumeragi/amx/native.rs::fn execute_settle_original(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_amx_movement(
-- Rust: crates/iroha_core/src/retail_fee/amx.rs::pub(crate) fn commit_native_amx_payment(
-- Rust: crates/iroha_core/src/retail_fee/amx.rs::fn collect_after_delivery(

namespace Amx.HandoffSettlement
open Iroha Iroha.Isi.Amx Amx.DecisionContext

variable {A : Type}

/-- Handoffs and observations preserve logical escrow history and root identity.
`Resident.observed_iff` determines which of those rows remain in native State. -/
theorem history_frame {p q : Participant} (hist : History p q) :
    q.escrows = p.escrows ∧ q.custody = p.custody ∧ q.dataspace = p.dataspace ∧
      q.parent = p.parent := by
  induction hist with
  | start => exact ⟨rfl, rfl, rfl, rfl⟩
  | observed _ _ ih => exact ih
  | advanced _ _ _ _ ih => exact ih

/-- Every open entry on a captured participant root still has its authentic opening
and a live closure. Uncaptured roots need no archived opening. -/
def CapturesValid (ctx : PCtx A) (f : PState A) (p : Participant) : Prop :=
  f.captured = true → ∀ e ∈ p.prepared, e.open = true →
    ∃ s cap, p.escrow e.tx = some s ∧ s.settled = none ∧ e.vote = some s.effects ∧
      s.custody = p.custody ∧ ctx.effects s.leg = s.effects ∧ f.captures e.tx = some cap ∧
      cap.opening = ctx.opening p e s ∧ f.closureLive cap.closure = true

private theorem capture_row {ctx : PCtx A} {f : PState A} {p : Participant} (h : CapturesValid ctx f p)
    {e : PEntry} (member : e ∈ p.prepared) (unsettled : e.open = true) :
    captureOkP ctx f p e = true := by
  cases cap : f.captured with
  | false => simp [captureOkP, cap]
  | true =>
    obtain ⟨s, c, book, live, vote, custody, effects, saved, bound, active⟩ := h cap e member unsettled
    simp [captureOkP, cap, book, live, vote, custody, effects, saved, bound, active, unsettled]

private theorem checked_cohort {ctx : PCtx A} {w : World (PState A)} {q : Participant}
    (here : w.fam.participant = some q) (captures : CapturesValid ctx w.fam q) :
    cohortOk ctx w.fam = true := by
  have ready : (q.prepared.filter PEntry.open).all (captureOkP ctx w.fam q) = true := by
    apply List.all_eq_true.mpr
    intro e he
    obtain ⟨mem, live⟩ := List.mem_filter.mp he
    exact capture_row captures mem live
  simp only [cohortOk, here, Option.all_some, ready, Bool.or_true]

/-- The custody and destination are distinct. A sufficient on-ledger source and
representable source subtraction and destination addition enable the native posting. -/
structure Funded (l : Ledger) (m : Move) : Prop where
  distinct : m.1 ≠ m.2.1
  definition : m.1.definition = m.2.1.definition
  registered : l.account m.2.1.account = true
  balance : l.bal m.1 = some (l.amount m.1)
  sufficient : m.2.2 ≤ l.amount m.1
  difference : representable (l.amount m.1 - m.2.2) = true
  sum : representable (l.amount m.2.1 + m.2.2) = true
  spec : ∃ s, l.spec m.1.definition = some s ∧ s.admits m.2.2 = true ∧
    s.admits (l.amount m.1) = true ∧ s.admits (l.amount m.2.1) = true

private theorem post {l : Ledger} {m : Move} (h : Funded l m) :
    ∃ l', l.move m.1 m.2.1 m.2.2 = .ok l' := by
  obtain ⟨s, spec, qty, src, dst⟩ := h.spec
  have sub := checkedSub_eq_some.mpr ⟨h.sufficient, h.difference, rfl⟩
  have add := checkedAdd_eq_some.mpr ⟨h.sum, rfl⟩
  simp [Ledger.move, ← h.definition, spec, qty, h.balance, src, sub, h.registered,
    h.distinct, dst, add]

private theorem find_closed {tx : Nat} {o : Outcome} (xs : List Escrow) {s : Escrow}
    (he : xs.find? (fun e => e.tx == tx) = some s) :
    (xs.map (fun e => if e.tx = tx then { e with settled := some o } else e)).find?
      (fun e => e.tx == tx) = some { s with settled := some o } := by
  induction xs with
  | nil => simp at he
  | cons a xs ih =>
    by_cases eq : a.tx = tx
    · simp [eq] at he
      subst a
      simp [eq]
    · simp [eq] at he
      simpa [eq] using ih he

/-- The settlement transcript and the exact posting must be possible after fees.
The original Yes already admitted the payment. -/
structure ReleaseReady (ctx : PCtx A) (w : World (PState A)) (m : Move) (charged : Ledger) : Prop where
  fees : replay ((ctx.kernel.charges w.fam.asset w.ledger m).1.map moveEvent) w.ledger = .ok charged
  nonzero : m.2.2 ≠ 0
  transcript : ctx.kernel.transcript false (ctx.kernel.charges w.fam.asset w.ledger m).2 m = true
  funds : Funded charged m

/-- A reviewed Commit needs the frozen billing record and enough remaining custody
to post a nonzero fee after principal. Abort and ordinary legs require neither. -/
structure CollectionReady (ctx : PCtx A) (w : World (PState A)) (s : Escrow) (o : Outcome)
    (charged : Ledger) : Prop where
  receipt : let m := releaseMove s o
            ∃ a, collectPayment ctx s o
              (ctx.kernel.apply false (ctx.kernel.charges w.fam.asset w.ledger m).2 m) = some a
  funds : let m := releaseMove s o
          ∀ posted, charged.move m.1 m.2.1 m.2.2 = .ok posted → (feeMove s o).2.2 ≠ 0 →
            (feeMove s o).2.1.account ≠ s.custody ∧ Funded posted (feeMove s o)

/-- The authenticated Decision consumes original custody once. Commit pays the
approved principal and any reserved fee. Abort returns the full debit to the source.
The closed record below belongs to logical history even if publication reclaims it.
Post-handoff entry, original escrow lookup, receipt checks and all five protocol guards
are consequences of the opening, history, root identity and certified block. -/
theorem certified_release {ctx : PCtx A} {p q : Participant} {x : PEntry} {s : Escrow} {e : Epoch}
    {w : World (PState A)} {a : SettleArgs} {d : Decision}
    (hist : History p q) (known : Known p e) (entry : p.entry d.tx = some x)
    (yes : x.vote = some s.effects) (unresolved : x.settled = none)
    (book : p.escrow d.tx = some s) (locked : s.settled = none)
    (custody : s.custody = p.custody) (scope : s.leg.source.scope = .dataspace ⟨p.dataspace⟩)
    (effect : s.effects = ctx.effects s.leg)
    (rec : a.proof.record = .decision d) (epoch : a.proof.block.epoch = e.number)
    (covered : e.first ≤ a.proof.block.height ∧ a.proof.block.height ≤ e.last)
    (afterBegin : x.begunAt ≤ a.proof.block.height ∧ x.begunTime ≤ a.proof.block.time)
    (timely : match d.outcome with
      | .commit => a.proof.block.height ≤ x.deadline ∧ a.proof.block.time < x.expires
      | .abort => a.proof.block.height ≤ x.deadline + 1)
    (cert : ctx.crypto.certified p.tracker.inst p.tracker.global e a.proof.block = true)
    (inc : ctx.crypto.included a.proof.block (.decision d) = true)
    (here : w.fam.participant = some q) (root : ctx.scope = some (p.parent, a.dataspace))
    (space : p.dataspace = a.dataspace) (controller : p.custody = ctx.custody)
    (owned : ctx.owned = true) (captures : CapturesValid ctx w.fam q)
    (graph : ctx.graphOk (settledNext q d a.proof.block.height) = true)
    (charged : Ledger) (ready : ReleaseReady ctx w (releaseMove s d.outcome) charged)
    (collection : CollectionReady ctx w s d.outcome charged) :
    let m := releaseMove s d.outcome
    ∃ v, (settle ctx a).run w = .ok ((), v) ∧
      v.fam.participant = some (settledNext q d a.proof.block.height) ∧
      (settledNext q d a.proof.block.height).escrow d.tx = some {s with settled := some d.outcome} ∧
      v.ledger.amount m.1 = charged.amount m.1 - s.leg.funded ∧
      v.ledger.amount m.2.1 = charged.amount m.2.1 + m.2.2 +
        (if m.2.1 = (feeMove s d.outcome).2.1 then (feeMove s d.outcome).2.2 else 0) ∧
      v.ledger.supply = w.ledger.supply := by
  dsimp only
  obtain ⟨fees, nonzero, transcript, funds⟩ := ready
  have openYes : x.open = true := by simp [PEntry.open, unresolved, yes]
  have interval : inObligation x d.outcome a.proof.block = true := by
    cases eq : d.outcome <;> simp_all [inObligation] <;> omega
  have bound : a.proof.block.height ≤ x.deadline + 1 := by
    cases eq : d.outcome <;> simp [eq] at timely <;> omega
  obtain ⟨_, hx, _, _⟩ := entry_context_survives hist known entry openYes
    (Nat.le_trans afterBegin.1 covered.2) (Nat.le_trans covered.1 bound)
  have verified := delayed_decision_verifies ctx.crypto hist known entry openYes rec epoch covered interval cert inc
  obtain ⟨escrows, keptCustody, ds, parent⟩ := history_frame hist
  have escrow : q.escrow d.tx = some s := by simpa [Participant.escrow, escrows] using book
  have origin : original ctx w.fam a.dataspace = some q := by
    simp [original, here, root, parent, ds, space, keptCustody, controller, owned]
  have cr := capture_row captures (List.mem_of_find?_eq_some hx) openYes
  have matched : escrowMatches ctx q d.tx s = true := by
    simp [escrowMatches, hx, locked, keptCustody, custody, scope, ds, yes, effect]
  have checks : Settles ctx a w q d :=
    ⟨checked_cohort here captures, origin, by simp [SettleArgs.decision, rec],
      by simp [settleGuards, passed_cons, passed_nil, hx, verified, interval, cr, unresolved], graph⟩
  have closing : closes q d.tx = true := by simp [closes, hx, yes]
  obtain ⟨posted, posting⟩ := post funds
  obtain ⟨asset, receipt⟩ := collection.receipt
  obtain ⟨l, hl⟩ := fee_posted_of_ready (s := s) (o := d.outcome) (w := posted) (fun h => by
    obtain ⟨treasury, funded⟩ := collection.funds posted posting h
    exact ⟨treasury, post funded⟩)
  have rel : ∃ mid, Released ctx q d w mid ∧ mid.ledger = l := by
    exact ⟨_, .inr ⟨closing, s, escrow, matched, _, ⟨charged, posted, fees, nonzero,
      rfl, transcript, posting, rfl⟩, asset, l, receipt, hl, rfl⟩, rfl⟩
  obtain ⟨mid, released, resultLedger⟩ := rel
  have ok := (settle_ok (u := ())).2 ⟨q, d, mid, checks, released, rfl⟩
  have quantities := (Ledger.move_ok posting).2.2.2.2.2.2.2.2
  refine ⟨_, ok, rfl, ?_, ?_, ?_, settle_conserves ok⟩
  · simpa only [Participant.escrow, settledNext, Participant.observe, settledRaw, hx, closing, if_true]
      using find_closed (o := d.outcome) q.escrows escrow
  · show mid.ledger.amount _ = _
    rw [resultLedger, fee_posted_amount hl, if_pos rfl, quantities, if_neg funds.distinct,
      if_pos rfl, Nat.sub_sub, release_sum]
  · show mid.ledger.amount _ = _
    rw [resultLedger, fee_posted_amount hl, if_neg (Ne.symm funds.distinct), quantities,
      if_neg funds.distinct, if_neg (Ne.symm funds.distinct), if_pos rfl]
    split <;> simp

/-- A later retry about the same transaction cannot debit the closed escrow, even
if the row has already been pruned and the native handler accepts a held decision.
The retry may see different proof and fee inputs. -/
theorem retry_preserves_ledger {ctx : PCtx A} {a : SettleArgs} {d : Decision} {s : Escrow}
    {p q : Participant} {w : World (PState A)} {o : Outcome}
    (hist : History p q) (here : w.fam.participant = some q)
    (closed : p.escrow d.tx = some s) (marked : s.settled = some o)
    (rec : a.proof.record = .decision d) :
    (attempt ctx a w).ledger = w.ledger := by
  unfold attempt
  split
  next result h =>
    obtain ⟨selected, decision, mid, hs, hr, rfl⟩ := settle_ok.mp h
    have sel := hs.participant
    rw [original, here] at sel
    simp only [Option.filter_some] at sel
    split at sel
    next =>
      obtain rfl := Option.some.inj sel
      have agree : decision = d := by
        have hd := hs.decision
        simpa [SettleArgs.decision, rec] using (congrArg id hd).symm
      subst decision
      rcases hr with ⟨_, rfl⟩ | ⟨_, other, lookup, matched, _⟩
      · rfl
      · have book : q.escrow d.tx = some s := by
          simpa [Participant.escrow, (history_frame hist).1] using closed
        rw [book] at lookup
        obtain rfl := Option.some.inj lookup
        simp [escrowMatches, marked] at matched
    next => contradiction
  next => rfl

end Amx.HandoffSettlement
