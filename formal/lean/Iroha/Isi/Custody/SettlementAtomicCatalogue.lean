import Iroha.Isi.Custody.SettlementAtomicReachable

/-! Catalog entry for SettleAtomic. The payer floor, the openings and the receipt are stated on
the complete handler. Hashes and canonical encodings are inputs; transfer and escrow events,
finality telemetry and the submission-time replay classifier are omitted. -/
namespace Iroha.Isi.Custody.Settlement.Atomic
open Iroha.Isi.Asset.Batch (ListSteps)
open EscrowNative (rows)
open Escrow (coherent)

theorem accounts_balances {ps : List Escrow.Prepared} {w v ys} (h : ListSteps account ps w ys v) :
    v.ledger.bal = w.ledger.bal := by
  induction ps generalizing w ys with
  | nil => rw [h.2]
  | cons p ps ih =>
    obtain ⟨_,m,_,hp,rest,_⟩ := h
    obtain ⟨_,rfl⟩ := EscrowNative.ensured_ok.1 hp
    refine (ih rest).trans ?_
    cases ha : w.ledger.account p.row.custody <;> simp [Escrow.withAccount,ha]

/-- Before any leg runs, every debited bucket holds the sum of all its movement and escrow
legs. Incoming legs of the same intent are never counted toward an outgoing one. -/
theorem prefunded_sources {c a i w v} (h : (exec c a i).run w = .ok ((),v)) :
    ∃ ps, openings (Joined.sub nativeLens w) i = some ps ∧
      ∀ l ∈ i.movements.map movement ++ ps.map funding, ∃ before,
        w.ledger.bal l.source = some before ∧
        outbound l.source (i.movements.map movement ++ ps.map funding) ≤ before := by
  obtain ⟨_,_,_,n,hn,_⟩ := (ok ..).1 h
  obtain ⟨ps,ho,_,m,hm,k,⟨ag,_,⟨_,b,hb,_⟩,_⟩,_⟩ := hn
  refine ⟨ps,ho,fun l hl => ?_⟩
  obtain ⟨before,hb',le⟩ := budget_covers hb hl
  have : m.ledger.bal l.source = some before := hb'
  rw [accounts_balances hm] at this
  exact ⟨before,this,le⟩

/-- Every escrow of the intent is recorded at an identifier that was unused, owned by its
debited account, with the complete quantity still locked. -/
theorem opens_funded {c a i w v} (h : (exec c a i).run w = .ok ((),v)) :
    ∃ ps, openings (Joined.sub nativeLens w) i = some ps ∧ escrows v = opened ps (escrows w) ∧
      ∀ p ∈ ps, escrows w p.row.id = none ∧ p.row.remaining = p.row.amount ∧
        ∃ e ∈ i.escrows, p.row.id = e.id ∧ p.row.seller = e.source.account := by
  obtain ⟨_,_,_,n,hn,rfl⟩ := (ok ..).1 h
  obtain ⟨ps,ho,_,m,hm,k,_,_,hk⟩ := hn
  refine ⟨ps,ho,?_,fun p hp => ?_⟩
  · have e : rows n = _ := retained_rows hk
    have same : rows m = rows (Joined.sub nativeLens w) := accounts_rows hm
    exact e.trans (congrArg (opened ps) same)
  · obtain ⟨x,_,y,z⟩ := openings_shape ho p hp
    exact ⟨x,y,z⟩

/-- The receipt of a committed settlement survives every later settlement or escrow step. -/
theorem finality {c a i w v z} (h : (exec c a i).run w = .ok ((),v)) (hist : Reach v z) :
    w.fam.receipts i.id = none ∧ ∃ n, z.fam.receipts i.id = some (.inr n) := by
  obtain ⟨fresh,⟨n,hn⟩,_⟩ := committed h
  exact ⟨fresh,n,reach_receipt hist hn⟩

/-- An atomic settlement cannot reopen, overwrite or pay out of a closed escrow. -/
theorem closed_escrow_kept {c a i w v k r} (h : (exec c a i).run w = .ok ((),v))
    (hi : coherent (escrows w)) (row : escrows w k = some r) (closed : r.status.live = false) :
    escrows v k = some r := step_final (.atomic h) hi row closed

theorem keeps_coherent {c a i w v} (h : (exec c a i).run w = .ok ((),v))
    (hi : coherent (escrows w)) : coherent (escrows v) := step_coherent (.atomic h) hi

isi "iroha.settlement" / "Atomic" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/settlement.rs::impl Execute for SettlementInstructionBox",
    "crates/iroha_core/src/smartcontracts/isi/settlement/atomic.rs::impl Execute for SettleAtomic",
    "crates/iroha_core/src/smartcontracts/isi/settlement/atomic.rs::fn validate_atomic_intent(",
    "crates/iroha_core/src/smartcontracts/isi/settlement/atomic/returns.rs::pub(super) fn prepare(",
    "crates/iroha_core/src/executor/settlement_replay.rs::pub(super) fn direct_payment",
    "crates/iroha_core/src/smartcontracts/isi/settlement/atomic.rs::fn create_escrow_custody_accounts(",
    "crates/iroha_core/src/smartcontracts/isi/settlement/atomic.rs::fn remove_escrow_custody_accounts(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn settlement_consent_sources(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn settlement_receipt(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn prepare_conditional_escrow_opening(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn record_funded(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_settlement_numeric_batch(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_verified_settlement_numeric_batch(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovementBatch"]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [conservation, prefunded_sources]
  invariant := [allowance_retained, finality, closed_escrow_kept, keeps_coherent, opens_funded]
  property := [no_replay, rollback]

end Iroha.Isi.Custody.Settlement.Atomic
