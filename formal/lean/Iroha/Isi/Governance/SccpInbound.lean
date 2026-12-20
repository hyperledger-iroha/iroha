import Iroha.Isi.Governance.SccpRefund

/-! `SubmitSccpInboundMessageV1` and `SettleSccpV1`. -/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

/-- A decoded inbound payload and its message identifier. -/
structure Payload where
  id : Nat
  amount : Nat
  recipient : Nat
  sender : Nat

structure Wire where
  /-- Canonical inbound payload of this lane and revision. -/
  decode : (network revision bytes : Nat) → Option Payload
  /-- The payload recipient is this account. -/
  recipientIs : AccountId → (recipient : Nat) → Bool

/-- `self_claim_fee_due`: the fee, clamped below the amount. -/
def feeDue (fee amount : Nat) : Nat := min fee (amount - 1)

def feeParam (s : State P) : Nat := (s.params.map Params.selfClaimFee).getD 0

namespace SubmitInbound

def checks (v : Wire) (n r bytes proof : Nat) (w : World (State P)) : List (Bool × Err) :=
  let s := w.fam
  let x := rev s n r
  let p := v.decode n r bytes
  [(s.params.isSome, .notFound), (x.any (fun x => x.activation != .staged), .policy), (p.isSome, .malformed),
   (admitsProof s n r proof, .policy),
   (p.all (fun p => (s.inbound p.id).isNone), .alreadyExists),
   (p.all (fun p => (s.unlock p.id).isNone), .alreadyExists),
   (p.all (fun p => decide (s.pendingFace (n, r) + p.amount ≤ u128Max ∧
     s.clock + s.grace ≤ u64Max)), .arithmetic),
   (p.all (fun p => s.event n proof == some (.transfer ((x.map Rev.deployment).getD 0) p.id)), .verification),
   (decide (s.pendingIn (n, r) + 1 ≤ u64Max), .arithmetic)]

/-- The proven message, recorded pending before its first settlement attempt. -/
def proven (v : Wire) (a : AccountId) (n r proof : Nat) (p : Payload) (s : State P) : State P :=
  let fee := if s.selfClaim && v.recipientIs a p.recipient then feeDue (feeParam s) p.amount else 0
  let m : InRec := ⟨n, r, p.amount, p.recipient, p.sender, fee, .pending .disabled⟩
  { learn n proof s with
           inbound := put s.inbound p.id (some m)
           unlock := put s.unlock p.id (some (s.clock + s.grace))
           pendingFace := put s.pendingFace (n, r) (s.pendingFace (n, r) + p.amount)
           pendingIn := put s.pendingIn (n, r) (s.pendingIn (n, r) + 1) }

def body (e : Env P) (v : Wire) (a : AccountId) (n r bytes proof : Nat) : Prog (State P) Unit := do
  let w ← view
  checkAll (checks v n r bytes proof w)
  let p ← expect (v.decode n r bytes) .malformed
  modifyFam (proven v a n r proof p)
  let _ ← settleInbound e p.id

def exec (e : Env P) (v : Wire) (a : AccountId) (n r bytes proof : Nat) : Prog (State P) Unit :=
  guarded e (body e v a n r bytes proof)

theorem ok_iff (e : Env P) (v : Wire) (a : AccountId) (n r bytes proof : Nat) (w w' : World (State P)) :
    (exec e v a n r bytes proof).run w = .ok ((), w') ↔
      captured e w.ledger w.fam = true ∧
      ((∀ g ∈ checks v n r bytes proof w, g.1 = true) ∧ ∃ p b, v.decode n r bytes = some p ∧
        Settled e p.id { w with fam := proven v a n r proof p w.fam } w' b) ∧
      balanced e w.ledger w.fam w'.ledger w'.fam = true := by
  unfold exec
  rw [guarded_ok]
  refine and_congr_right fun _ => and_congr_left fun _ => ?_
  unfold body
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, expect_ok_iff, modifyFam_ok_iff, settleInbound_ok,
    pure_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, p, _, ⟨hp, rfl⟩, _, _, rfl, b, _, hs, hr⟩
    obtain ⟨_, rfl⟩ := hr
    exact ⟨hc, p, b, hp, hs⟩
  · rintro ⟨hc, p, b, hp, hs⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, p, _, ⟨hp, rfl⟩, (), _, rfl, b, _, hs, trivial, rfl⟩

theorem within (e : Env P) (v : Wire) (a : AccountId) (n r bytes proof : Nat) :
    (exec e v a n r bytes proof).Within effectsOf := by
  refine guarded_within ?_
  unfold body
  effects [checkAll_within, settleInbound_within e]

/-- Anyone may prove a burn: the proof, not the signer, is the authority. The signer only decides
whether the recipient's own self-claim fee is due. -/
theorem proof_required {e : Env P} {v a n r bytes proof w w'}
    (h : (exec e v a n r bytes proof).run w = .ok ((), w')) : ∃ p x, v.decode n r bytes = some p ∧
      rev w.fam n r = some x ∧ x.activation ≠ .staged ∧
      w.fam.event n proof = some (.transfer x.deployment p.id) := by
  obtain ⟨_, ⟨hc, p, b, hp, _⟩, _⟩ := (ok_iff ..).1 h
  have h₁ := hc ((rev w.fam n r).any (fun x => x.activation != .staged), .policy) (by simp [checks])
  have h₂ := hc ((v.decode n r bytes).all (fun p => w.fam.event n proof ==
    some (.transfer (((rev w.fam n r).map Rev.deployment).getD 0) p.id)), .verification) (by simp [checks])
  obtain ⟨x, hx, ha⟩ := (Option.any_eq_true ..).1 h₁
  simp only [hp, Option.all_some, hx, Option.map_some, Option.getD_some, beq_iff_eq] at h₂
  exact ⟨p, x, hp, hx, by simpa using ha, h₂⟩

/-- A burn is recorded once: a message identifier that is already known is refused, whatever its
status. -/
theorem once {e : Env P} {v a n r bytes proof w w'} (h : (exec e v a n r bytes proof).run w = .ok ((), w')) :
    ∃ p, v.decode n r bytes = some p ∧ w.fam.inbound p.id = none ∧ (w'.fam.inbound p.id).isSome = true ∧
      ∀ j, j ≠ p.id → w'.fam.inbound j = w.fam.inbound j := by
  obtain ⟨_, ⟨hc, p, b, hp, hs⟩, _⟩ := (ok_iff ..).1 h
  have h₁ := hc ((v.decode n r bytes).all (fun p => (w.fam.inbound p.id).isNone), .alreadyExists)
    (by simp [checks])
  obtain ⟨m, st, _, _, hi, _⟩ := settled_record hs
  refine ⟨p, hp, by simpa [hp] using h₁, by rw [hi]; simp, fun j hj => ?_⟩
  rw [hi, put_ne _ _ hj]
  simp only [proven, learn, put_ne _ _ hj]

/-- A higher client head cannot override contradictory evidence at the pinned height. -/
theorem retained_cut {e : Env P} {v a n r bytes proof w w' cut row}
    (h : (exec e v a n r bytes proof).run w = .ok ((), w'))
    (hp : w.fam.pinned (n, r) = some cut)
    (hr : w.fam.checkpoint n proof cut.height = some row) : row = cut := by
  obtain ⟨_, ⟨hc, _⟩, _⟩ := (ok_iff ..).1 h
  have ha := hc (admitsProof w.fam n r proof, .policy) (by simp [checks])
  simp only [admitsProof, hp, hr, Option.all_some, Bool.and_eq_true, beq_iff_eq] at ha
  exact ha.2.2

theorem solvent {e : Env P} {v a n r bytes proof w w'}
    (h : (exec e v a n r bytes proof).run w = .ok ((), w')) (hs : Solvent e w) : Solvent e w' :=
  guarded_solvent h hs

theorem conserved {e : Env P} {v a n r bytes proof w w'}
    (h : (exec e v a n r bytes proof).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply :=
  (within e v a n r bytes proof).supply_eq rfl rfl rfl h

isi "iroha.instruction.v1::sccp::SubmitSccpInboundMessageV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::    SubmitSccpInboundMessageV1 => inbound::execute_submit_inbound,", "crates/iroha_core/src/smartcontracts/isi/sccp/inbound.rs::pub fn execute_submit_inbound(", "crates/iroha_core/src/smartcontracts/isi/sccp/inbound.rs::pub fn record_proven(", "crates/iroha_core/src/smartcontracts/isi/sccp/settle.rs::pub fn settle_inbound(", "crates/iroha_core/src/smartcontracts/isi/sccp/settle.rs::fn release_inbound(", "crates/iroha_core/src/smartcontracts/isi/sccp/settle.rs::fn bounce_inbound(", "crates/iroha_core/src/smartcontracts/isi/sccp/conservation.rs::    pub fn verify(self, world: &(impl WorldReadOnly + ?Sized)) -> Result<(), Error> {",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn claims_closed(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn check_open(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::fn at_or_before(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::fn checkpoint_agrees(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn check_cutoff(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn accept_proof(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::pub(super) fn enroll(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn adjust_face("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [proof_required, retained_cut]
  conservation := [conserved, solvent]
  invariant := [once, solvent]

end SubmitInbound

namespace Settle

/-- `charge_self_claim_fee`. -/
def charge (v : Wire) (a : AccountId) (i : Nat) (s : State P) : State P :=
  match s.inbound i with
  | some m => if s.selfClaim && v.recipientIs a m.recipient && m.status.isPending &&
      decide (m.fee < feeDue (feeParam s) m.amount) then
        let m' := { m with fee := feeDue (feeParam s) m.amount }
        { s with inbound := put s.inbound i (some m') } else s
  | none => s

inductive Target where
  | inbound (message : Nat)
  | refund (network revision nonce : Nat)

def body (e : Env P) (v : Wire) (a : AccountId) : Target → Prog (State P) Unit
  | .inbound i => do
    modifyFam (charge v a i)
    let b ← settleInbound e i
    require b .policy
  | .refund n r k => do
    let w ← view
    let i ← expect (w.fam.byNonce (n, r, k)) .notFound
    let b ← refund e i true
    require b.2 .policy

def exec (e : Env P) (v : Wire) (a : AccountId) (t : Target) : Prog (State P) Unit := guarded e (body e v a t)

/-- Exact effect of either target. -/
def Done (e : Env P) (v : Wire) (a : AccountId) (w w' : World (State P)) : Target → Prop
  | .inbound i => Settled e i { w with fam := charge v a i w.fam } w' true
  | .refund n r k => ∃ i b, w.fam.byNonce (n, r, k) = some i ∧ Refunded e i true w w' b ∧ b.2 = true

theorem ok_iff (e : Env P) (v : Wire) (a : AccountId) (t : Target) (w w' : World (State P)) :
    (exec e v a t).run w = .ok ((), w') ↔
      captured e w.ledger w.fam = true ∧ Done e v a w w' t ∧
      balanced e w.ledger w.fam w'.ledger w'.fam = true := by
  unfold exec
  rw [guarded_ok]
  refine and_congr_right fun _ => and_congr_left fun _ => ?_
  cases t with
  | inbound i =>
    simp only [body, Done, bind_ok_iff, modifyFam_ok_iff, settleInbound_ok, require_ok_iff]
    constructor
    · rintro ⟨_, _, rfl, b, _, hs, hb, rfl⟩; rw [hb] at hs; exact hs
    · intro hs; exact ⟨(), _, rfl, true, _, hs, rfl, rfl⟩
  | refund n r k =>
    simp only [body, Done, bind_ok_iff, view_ok_iff, expect_ok_iff, refund_ok, require_ok_iff]
    constructor
    · rintro ⟨_, _, ⟨rfl, rfl⟩, i, _, ⟨hi, rfl⟩, b, _, hs, hb, rfl⟩; exact ⟨i, b, hi, hs, hb⟩
    · rintro ⟨i, b, hi, hs, hb⟩; exact ⟨_, _, ⟨rfl, rfl⟩, i, _, ⟨hi, rfl⟩, b, _, hs, hb, rfl⟩

theorem within (e : Env P) (v : Wire) (a : AccountId) (t : Target) : (exec e v a t).Within effectsOf := by
  refine guarded_within ?_
  cases t <;> unfold body <;> effects [settleInbound_within e, refund_within e]

end Settle
end Iroha.Isi.Governance.Sccp
