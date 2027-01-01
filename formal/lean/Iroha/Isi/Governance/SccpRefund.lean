import Iroha.Isi.Governance.SccpSettleSpec

/-! Refunds of voided outbound messages (`settle.rs::refund`). -/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

inductive RDecision where
  | refuse (e : Err)
  | hold (r : Reason) (new : Option AccountId)
  | release (a : AccountId) (new : Option AccountId) (amount : Nat)
  | strand (amount : Nat)
  deriving DecidableEq

def isEscrow (s : State P) (a : AccountId) : Bool := s.routes.any (fun e => e.2.escrow == a)

def OutStatus.refundPending : OutStatus → Bool
  | .voided (some _) => true
  | _ => false

/-- `refund` up to its effect. -/
def decideRefund (e : Env P) (s : State P) (l : Ledger) (i : Nat) (may : Bool) : RDecision :=
  match s.outbound i with
  | none => .refuse .notFound
  | some o =>
    if !o.status.refundPending then .refuse .policy else
    match s.routes.get o.network, rev s o.network o.revision with
    | some t, some x =>
      match earlyHold s o.network o.revision x with
      | some r => .hold r none
      | none =>
        let due := match s.refundShortfall (o.network, o.revision) with
          | none => some o.amount
          | some (b, d) => payout b d o.amount x.liability
        match due with
        | none => .refuse .malformed
        | some q =>
          if x.liability < q then .hold .shortfall none
          else if attested o.network && !releaseAllowed s i o.network o.revision x.cap o.amount then
            .hold .held none
          else if q == 0 || isEscrow s o.sender then .strand q
          else match e.classifyRefundSender s.pol l o.sender with
            | none => .refuse .policy
            | some .uncreditable => .strand q
            | some (.creditable a reg) =>
              if may = false then .hold .refundDeferred none
              else if (e.refused s.pol l t.escrow [(a, q)]).isSome then
                .hold .creditRefused (if reg then none else some a)
              else .release a (if reg then none else some a) q
    | _, _ => .refuse .notFound

def setOut (s : State P) (i : Nat) (o : OutRec) (st : OutStatus) : State P :=
  { s with outbound := put s.outbound i (some { o with status := st }) }

/-- `risk::discharged` and `risk::record_release` of an attested network: the whole lock counts
toward the daily limit, even when an insolvent pool pays less. -/
def dischargeRefund (s : State P) (i : Nat) (o : OutRec) (paid : Bool) : State P :=
  let k := (o.network, o.revision)
  if attested o.network then { s with
    unlock := put s.unlock i none
    released := if paid then put s.released k (s.released k + o.amount) else s.released }
  else s

theorem dischargeRefund_outbound (s : State P) (i : Nat) (o : OutRec) (b : Bool) :
    (dischargeRefund s i o b).outbound = s.outbound := by unfold dischargeRefund; split <;> rfl

theorem dischargeRefund_inbound (s : State P) (i : Nat) (o : OutRec) (b : Bool) :
    (dischargeRefund s i o b).inbound = s.inbound := by unfold dischargeRefund; split <;> rfl

/-- The refund leaves `Pending`: liability, counters and the pending refund amount follow. -/
def closeRefund (s : State P) (o : OutRec) (q : Nat) : State P :=
  let k := (o.network, o.revision)
  let t := debit s o.network o.revision q
  reserveResidual { t with
    pendingOut := put t.pendingOut k (t.pendingOut k - 1)
    refunds := put t.refunds k (t.refunds k - o.amount) } o.network o.revision

def refundAfter (i : Nat) (o : OutRec) (d : RDecision) (s : State P) : State P :=
  match d with
  | .refuse _ => s
  | .hold r _ => setOut s i o (.voided (some r))
  | .release _ _ q => setOut (dischargeRefund (closeRefund s o q) i o true) i o .refunded
  | .strand q => setOut (dischargeRefund (closeRefund (strand s o.network q) o q) i o false) i o .stranded

def refundChecks (o : OutRec) (d : RDecision) (s : State P) : List (Bool × Err) :=
  let k := (o.network, o.revision)
  match d with
  | .refuse x => [(false, x)]
  | .hold .. => []
  | .release .. => [(decide (1 ≤ s.pendingOut k ∧ o.amount ≤ s.refunds k), .arithmetic)]
  | .strand q => [(decide (1 ≤ s.pendingOut k ∧ o.amount ≤ s.refunds k), .arithmetic),
      ((s.routes.get o.network).any (fun t => decide (t.stranded + q ≤ u128Max)), .arithmetic)]

def refundNew : RDecision → List AccountId
  | .hold _ (some a) => [a]
  | .release _ (some a) _ => [a]
  | _ => []

def refundPay : RDecision → List (AccountId × Nat)
  | .release a _ q => [(a, q)]
  | _ => []

/-- `refund`; returns whether value left escrow and whether anything changed. -/
def refund (e : Env P) (i : Nat) (may : Bool) : Prog (State P) (Bool × Bool) := do
  let w ← view
  let o ← expect (w.fam.outbound i) .notFound
  let d := decideRefund e w.fam w.ledger i may
  checkAll (refundChecks o d w.fam)
  register (refundNew d)
  payAll e o.network (((w.fam.routes.get o.network).map Route.escrow).getD ⟨0⟩) (refundPay d)
  modifyFam (refundAfter i o d)
  pure (match d with
    | .hold r new => (false, o.status != .voided (some r) || new.isSome)
    | .release .. => (true, true)
    | _ => (false, true))

def Refunded (e : Env P) (i : Nat) (may : Bool) (w w' : World (State P)) (b : Bool × Bool) : Prop :=
  ∃ o, w.fam.outbound i = some o ∧
    let d := decideRefund e w.fam w.ledger i may
    (∀ g ∈ refundChecks o d w.fam, g.1 = true) ∧
    (∃ p l, PaidAll e w.authz o.network (((w.fam.routes.get o.network).map Route.escrow).getD ⟨0⟩) (refundPay d)
        w.fam.pol (withAccounts w.ledger (refundNew d)) p l ∧
      w' = ⟨l, w.authz, refundAfter i o d { w.fam with pol := p }⟩) ∧
    b = (match d with
      | .hold r new => (false, o.status != .voided (some r) || new.isSome)
      | .release .. => (true, true)
      | _ => (false, true))

theorem refund_ok (e : Env P) (i : Nat) (may : Bool) (w w' : World (State P)) (b : Bool × Bool) :
    (refund e i may).run w = .ok (b, w') ↔ Refunded e i may w w' b := by
  unfold refund Refunded
  simp only [bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, register_ok, payAll_ok,
    modifyFam_ok_iff, pure_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, m, _, ⟨hm, rfl⟩, _, _, ⟨hc, rfl⟩, _, _, rfl, _, _, ⟨p, l, hp, rfl⟩, _, _, rfl, hb, rfl⟩
    exact ⟨m, hm, hc, ⟨p, l, hp, rfl⟩, hb⟩
  · rintro ⟨m, hm, hc, ⟨p, l, hp, rfl⟩, hb⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, m, _, ⟨hm, rfl⟩, (), _, ⟨hc, rfl⟩, (), _, rfl, (), _, ⟨p, l, hp, rfl⟩, (), _, rfl, hb, rfl⟩

theorem refund_within (e : Env P) (i : Nat) (may : Bool) : (refund e i may).Within effectsOf := by
  unfold refund
  effects [checkAll_within, register_within effectsOf rfl, payAll_within effectsOf rfl rfl]

theorem setRev_outbound (s : State P) (n r : Nat) (f : Rev → Rev) : (setRev s n r f).outbound = s.outbound := by
  unfold setRev; split; · rfl
  · split <;> rfl

theorem strand_outbound (s : State P) (n q : Nat) : (strand s n q).outbound = s.outbound := by
  unfold strand; split <;> rfl

/-- Progress of an outbound message: recorded, voided, then one terminal outcome. -/
def outRank : OutStatus → Nat
  | .recorded => 0 | .voided _ => 1 | _ => 2

/-- A refund attempt needs a voided message with a pending refund, writes only its record, never
returns it to `Recorded`, and keeps its identity. -/
theorem refunded_record {e : Env P} {i : Nat} {may : Bool} {w w' : World (State P)} {b : Bool × Bool}
    (h : Refunded e i may w w' b) : ∃ o st, w.fam.outbound i = some o ∧ o.status.refundPending = true ∧
      w'.fam.outbound = put w.fam.outbound i (some { o with status := st }) ∧ 1 ≤ outRank st ∧
      w'.fam.inbound = w.fam.inbound := by
  obtain ⟨o, ho, hc, ⟨p, l, _, rfl⟩, _⟩ := h
  have hp : o.status.refundPending = true := by
    cases hp : o.status.refundPending with
    | true => rfl
    | false =>
      have : decideRefund e w.fam w.ledger i may = .refuse .policy := by simp [decideRefund, ho, hp]
      rw [this] at hc
      exact absurd (hc (false, .policy) (by simp [refundChecks])) (by simp)
  cases hd : decideRefund e w.fam w.ledger i may with
  | refuse x => rw [hd] at hc; exact absurd (hc (false, x) (by simp [refundChecks])) (by simp)
  | hold r new => exact ⟨o, .voided (some r), ho, hp, rfl, Nat.le_refl 1, rfl⟩
  | release a new q =>
    refine ⟨o, .refunded, ho, hp, ?_, by decide, ?_⟩
    · simp only [refundAfter, setOut, dischargeRefund_outbound, closeRefund, reserveResidual, debit,
        setRev_outbound]
    · simp only [refundAfter, setOut, dischargeRefund_inbound, closeRefund, reserveResidual, debit,
        setRev_inbound]
  | strand q =>
    refine ⟨o, .stranded, ho, hp, ?_, by decide, ?_⟩
    · simp only [refundAfter, setOut, dischargeRefund_outbound, closeRefund, reserveResidual, debit,
        setRev_outbound, strand_outbound]
    · simp only [refundAfter, setOut, dischargeRefund_inbound, closeRefund, reserveResidual, debit,
        setRev_inbound, strand_inbound]

/-- A refund that pays on an attested network has waited for its delay, and the whole lock fits
what the revision may release within a day. -/
theorem attested_refund {e : Env P} {i : Nat} {may : Bool} {w w' : World (State P)} {b : Bool × Bool}
    (h : Refunded e i may w w' b) (hb : b.1 = true) : ∃ o x, w.fam.outbound i = some o ∧
      rev w.fam o.network o.revision = some x ∧ (attested o.network = true →
        ∃ unlock, w.fam.unlock i = some unlock ∧ unlock ≤ w.fam.clock ∧
          w.fam.released (o.network, o.revision) + o.amount ≤ x.cap / 10) := by
  obtain ⟨o, ho, _, _, hr⟩ := h
  cases hd : decideRefund e w.fam w.ledger i may with
  | refuse | hold | strand => rw [hd] at hr; rw [hr] at hb; cases hb
  | release a new q =>
    unfold decideRefund at hd
    simp only [ho] at hd
    split at hd
    · cases hd
    · split at hd
      · rename_i t x _ hx
        refine ⟨o, x, ho, hx, fun hn => ?_⟩
        cases ha : releaseAllowed w.fam i o.network o.revision x.cap o.amount with
        | true => exact attested_release hn ha
        | false =>
          simp only [hn, ha, Bool.not_false, Bool.and_self, if_true] at hd
          repeat' first | cases hd | split at hd
      · cases hd

end Iroha.Isi.Governance.Sccp
