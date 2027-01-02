import Iroha.Isi.Governance.SccpInbound

/-! `SettleSccpV1` registrations and `RecordSccpMessage`. -/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

namespace Settle

theorem conserved {e : Env P} {v a t w w'} (h : (exec e v a t).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (within e v a t).supply_eq rfl rfl rfl h

theorem solvent {e : Env P} {v a t w w'} (h : (exec e v a t).run w = .ok ((), w')) (hs : Solvent e w) :
    Solvent e w' := guarded_solvent h hs

theorem charge_status (v : Wire) (a : AccountId) (i : Nat) (s : State P) :
    ((charge v a i s).inbound i).map InRec.status = (s.inbound i).map InRec.status := by
  unfold charge
  cases hm : s.inbound i with
  | none => simp [hm]
  | some m => dsimp only; split <;> simp [hm]

/-- A terminal inbound message is never settled again, by anyone, in any later state. -/
theorem once {e : Env P} {v a i w} {m : InRec} (hm : w.fam.inbound i = some m)
    (ht : m.status.isPending = false) : ∀ w', (exec e v a (.inbound i)).run w ≠ .ok ((), w') := by
  intro w' h
  obtain ⟨_, hd, _⟩ := (ok_iff ..).1 h
  obtain ⟨m', hm', hp⟩ := settled_pending (w := { w with fam := charge v a i w.fam }) hd
  have hc := charge_status v a i w.fam
  simp only [hm, Option.map_some] at hc
  rw [show (charge v a i w.fam).inbound i = some m' from hm'] at hc
  simp only [Option.map_some, Option.some.injEq] at hc
  rw [hc, ht] at hp; cases hp

/-- Anyone may retry a settlement: the recorded message fixes every effect, so for a signer that is
not an exempt self-claimer the outcome does not depend on the signer. -/
theorem settle_permissionless {e : Env P} {v : Wire} {a b : AccountId} {t} {w w' : World (State P)}
    (hx : w.fam.selfClaim = false) (h : (exec e v a t).run w = .ok ((), w')) :
    (exec e v b t).run w = .ok ((), w') := by
  rw [ok_iff] at h ⊢
  refine ⟨h.1, ?_, h.2.2⟩
  cases t with
  | refund n r k => exact h.2.1
  | inbound i =>
    have hc : ∀ x, charge v x i w.fam = w.fam := fun x => by
      unfold charge; split
      · simp [hx]
      · rfl
    have := h.2.1
    simp only [Done, hc] at this ⊢
    exact this

isi "iroha.instruction.v1::sccp::SettleSccpV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::    SettleSccpV1 => settle::execute_settle,", "crates/iroha_core/src/smartcontracts/isi/sccp/settle.rs::pub fn execute_settle(", "crates/iroha_core/src/smartcontracts/isi/sccp/settle.rs::pub fn settle_inbound(", "crates/iroha_core/src/smartcontracts/isi/sccp/settle.rs::pub(super) fn refund(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/recipients.rs::pub fn classify_refund_sender(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/recipients.rs::pub fn ensure_refund_sender_registered(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/inbound.rs::pub fn charge_self_claim_fee(", "crates/iroha_core/src/smartcontracts/isi/sccp/conservation.rs::    pub fn verify(self, world: &(impl WorldReadOnly + ?Sized)) -> Result<(), Error> {",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::pub(super) fn release_allowed(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::impl ReleaseBacking {",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::pub(super) fn permits(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::pub(super) fn record_release(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::pub(super) fn discharged(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::fn rotate(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn claim_payout(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn claim_settled(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn reserve_residual("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [settle_permissionless]
  conservation := [conserved, solvent]
  invariant := [once, solvent]

end Settle

namespace Record

def canRecord (s : State P) (n r : Nat) (x : Rev) : Bool :=
  x.activation == .bidirectional && !x.destinationPaused && !x.heldByForgery && !s.fastTaira n &&
  !s.fastDestination (n, r)

/-- `q` is `taira_units(amount)`, exact whole Taira units. -/
def checks (e : Env P) (a : AccountId) (n r q recipient : Nat) (w : World (State P)) : List (Bool × Err) :=
  let s := w.fam
  let x := rev s n r
  [(s.params.isSome, .notFound), (enabled s, .policy), (x.isSome, .notFound), (x.any (canRecord s n r), .policy),
   (s.degraded == 0, .policy), (s.params.all (fun p => decide (p.minOutbound ≤ q)), .policy),
   ((s.transferLimit n).all (fun limit => decide (q ≤ limit)), .policy),
   (e.laneAmount q n, .policy), (e.validSender a, .malformed),
   (e.validRecipient n ((x.map Rev.deployment).getD 0) recipient, .malformed),
   (x.all (fun x => decide (x.liability + q ≤ u128Max ∧ x.liability + q ≤ x.cap)), .policy),
   (decide (s.leaves < e.maxLeaves), .policy), (s.exposure (n, r) q, .policy),
   (outboundOk e s n r q a recipient, .policy)]

def body (e : Env P) (a : AccountId) (n r q recipient : Nat) : Prog (State P) Unit := do
  let w ← view
  checkAll (checks e a n r q recipient w)
  let t ← expect (w.fam.routes.get n) .notFound
  transfer e.kernel slot .sccpLock a ⟨a, e.asset n, .global⟩ (escrowKey e n t) (q * unit)
  modifyFam (fun s => writeOutbound e n r q a recipient (credit s n r q))

def exec (e : Env P) (a : AccountId) (n r q recipient : Nat) : Prog (State P) Unit :=
  guarded e (body e a n r q recipient)

theorem ok_iff (e : Env P) (a : AccountId) (n r q recipient : Nat) (w w' : World (State P)) :
    (exec e a n r q recipient).run w = .ok ((), w') ↔
      captured e w.ledger w.fam = true ∧
      ((∀ g ∈ checks e a n r q recipient w, g.1 = true) ∧ ∃ t p l, w.fam.routes.get n = some t ∧
        Paid e.kernel w.authz .sccpLock a ⟨a, e.asset n, .global⟩ (escrowKey e n t) (q * unit) w.fam.pol
          w.ledger p l ∧
        w' = ⟨l, w.authz, writeOutbound e n r q a recipient (credit { w.fam with pol := p } n r q)⟩) ∧
      balanced e w.ledger w.fam w'.ledger w'.fam = true := by
  unfold exec
  rw [guarded_ok]
  refine and_congr_right fun _ => and_congr_left fun _ => ?_
  unfold body
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, expect_ok_iff, transfer_ok, modifyFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, t, _, ⟨ht, rfl⟩, _, _, ⟨p, l, hp, rfl⟩, rfl⟩
    exact ⟨hc, t, p, l, ht, hp, rfl⟩
  · rintro ⟨hc, t, p, l, ht, hp, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, t, _, ⟨ht, rfl⟩, (), _, ⟨p, l, hp, rfl⟩, rfl⟩

theorem within (e : Env P) (a : AccountId) (n r q recipient : Nat) :
    (exec e a n r q recipient).Within effectsOf := by
  refine guarded_within ?_
  unfold body
  effects [checkAll_within, transfer_within effectsOf rfl rfl]

/-- The signer's own balance is locked: source and sender are the signer. -/
theorem authority {e : Env P} {a n r q recipient w w'}
    (h : (exec e a n r q recipient).run w = .ok ((), w')) : ∃ t p l, w.fam.routes.get n = some t ∧
      Paid e.kernel w.authz .sccpLock a ⟨a, e.asset n, .global⟩ (escrowKey e n t) (q * unit) w.fam.pol
        w.ledger p l ∧ w'.ledger = l := by
  obtain ⟨_, ⟨_, t, p, l, ht, hp, rfl⟩, _⟩ := (ok_iff ..).1 h
  exact ⟨t, p, l, ht, hp, rfl⟩

/-- Every pause stops a new lock: SCCP disabled, revision not `Bidirectional`, destination paused,
forgery hold or quarantine, Taira or destination fast pause, or degraded finality. -/
theorem pause_respected {e : Env P} {a n r q recipient w w'}
    (h : (exec e a n r q recipient).run w = .ok ((), w')) : enabled w.fam = true ∧ w.fam.degraded = 0 ∧
      w.fam.fastTaira n = false ∧ w.fam.fastDestination (n, r) = false ∧
      ∃ x, rev w.fam n r = some x ∧ x.activation = .bidirectional ∧ x.destinationPaused = false ∧
        x.forged = false ∧ x.quarantine = false ∧ x.liability + q ≤ x.cap := by
  obtain ⟨_, ⟨hc, _⟩, _⟩ := (ok_iff ..).1 h
  have h₁ := hc (enabled w.fam, .policy) (by simp [checks])
  have h₂ := hc (w.fam.degraded == 0, .policy) (by simp [checks])
  have h₃ := hc ((rev w.fam n r).any (canRecord w.fam n r), .policy) (by simp [checks])
  have h₄ := hc ((rev w.fam n r).all (fun x => decide (x.liability + q ≤ u128Max ∧ x.liability + q ≤ x.cap)), .policy)
    (by simp [checks])
  obtain ⟨x, hx, hr⟩ := (Option.any_eq_true ..).1 h₃
  simp only [canRecord, Rev.heldByForgery, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true',
    Bool.or_eq_false_iff] at hr
  simp only [hx, Option.all_some, decide_eq_true_eq] at h₄
  exact ⟨h₁, by simpa using h₂, hr.1.2, hr.2, x, hx, hr.1.1.1.1, hr.1.1.1.2, hr.1.1.2.1, hr.1.1.2.2, h₄.2⟩

/-- No transfer is above the limit of its route, and the bond covers what it adds. -/
theorem limited {e : Env P} {a n r q recipient w w'}
    (h : (exec e a n r q recipient).run w = .ok ((), w')) :
    (∀ limit, w.fam.transferLimit n = some limit → q ≤ limit) ∧ w.fam.exposure (n, r) q = true := by
  obtain ⟨_, ⟨hc, _⟩, _⟩ := (ok_iff ..).1 h
  have h₁ := hc ((w.fam.transferLimit n).all (fun limit => decide (q ≤ limit)), .policy)
    (by simp [checks])
  have h₂ := hc (w.fam.exposure (n, r) q, .policy) (by simp [checks])
  exact ⟨fun limit hl => by simpa [hl] using h₁, h₂⟩

theorem solvent {e : Env P} {a n r q recipient w w'} (h : (exec e a n r q recipient).run w = .ok ((), w'))
    (hs : Solvent e w) : Solvent e w' := guarded_solvent h hs

theorem conserved {e : Env P} {a n r q recipient w w'} (h : (exec e a n r q recipient).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (within e a n r q recipient).supply_eq rfl rfl rfl h

isi "iroha.instruction.v1::sccp::RecordSccpMessage" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::    RecordSccpMessage => outbound::execute_record,", "crates/iroha_core/src/smartcontracts/isi/sccp/outbound.rs::pub fn execute_record(", "crates/iroha_core/src/smartcontracts/isi/sccp/outbound.rs::pub fn plan(", "crates/iroha_core/src/smartcontracts/isi/sccp/outbound.rs::pub fn write_planned(", "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub fn lock(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) fn route_asset(",
    "crates/iroha_data_model/src/sccp/escrow.rs::pub fn sccp_route_asset_definition_id(",
    "crates/iroha_data_model/src/bridge/sccp.rs::pub const fn source_chain(self)",
    "crates/iroha_core/src/smartcontracts/isi/sccp/hold.rs::pub(super) fn forgery_or_quarantine(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/transfer_limit.rs::pub(super) fn get(",
    "crates/iroha_data_model/src/parameter/sccp_transfer_limits.rs::pub fn in_force(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::pub(super) fn check_new_exposure(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::fn supported_client(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::pub(super) fn usable_in_transaction(",
    "crates/iroha_sccp/src/light_client/mod.rs::pub fn weak_subjectivity_deadline_ms_admitted<",
    "crates/iroha_sccp/src/light_client/mod.rs::fn signing_deadline<",
    "crates/iroha_sccp/src/light_client/ton.rs::pub(super) fn weak_subjectivity_deadline_ms_native(",
    "crates/iroha_sccp/src/light_client/ton.rs::fn decode_epoch_native(",
    "crates/iroha_sccp/src/light_client/solana.rs::pub(super) fn weak_subjectivity_deadline_ms(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk/continuity.rs::pub(super) fn permits_exposure(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::fn check_collateral(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/outbound_seats.rs::pub(crate) fn read(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/outbound_seats.rs::pub(crate) fn key<'a>(&'a self, voter: &'a PeerId)",
    "crates/iroha_core/src/smartcontracts/isi/sccp/liability.rs::pub(super) fn prior_pending_cuts<E>(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/liability.rs::fn offence_pending("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  conservation := [conserved, solvent]
  invariant := [pause_respected, limited, solvent]

end Record
end Iroha.Isi.Governance.Sccp
