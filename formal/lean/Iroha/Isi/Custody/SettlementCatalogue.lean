import Iroha.Isi.Custody.SettlementExecution

/-! DvP and PvP specialize the two whole-intent domains. Every successful command appends a
receipt at a fresh key, so an original receipt survives every modeled bilateral execution. -/
namespace Iroha.Isi.Custody.Settlement
open Bilateral (Context Full Success)

inductive BilateralSteps : World Full → World Full → Prop where
  | initial : BilateralSteps w w
  | next : BilateralSteps w m → (Bilateral.exec k c a p).run m = .ok ((),v) → BilateralSteps w v

theorem BilateralSteps.retained (st : BilateralSteps w v) (row : w.fam.localState i = some r) :
    v.fam.localState i = some r := by
  induction st with
  | initial => exact row
  | next _ h ih =>
    obtain ⟨fresh,_,_,other⟩ := Bilateral.committed h
    rw [other i (by intro eq; rw [←eq,ih] at fresh; contradiction),ih]

namespace Dvp

def exec (c : Context) (a : AccountId) (p : Proposal) : Prog Full Unit := Bilateral.exec .dvp c a p

theorem ok (c a p w v) : (exec c a p).run w = .ok ((),v) ↔ Success .dvp c a p w v := Bilateral.ok ..

theorem within (c a p) : (exec c a p).Within Effects.transfers := Bilateral.within .dvp c a p

theorem authority (h : (exec c a p).run w = .ok ((),v)) : p.first.sender = a ∧
    ∃ key, selectSource c.encoding.decode w.authz a p.id (c.encoding.hash .dvp p)
      p.second.sender p.second.definition = some key := Bilateral.authority h

theorem conservation (h : (exec c a p).run w = .ok ((),v)) : v.ledger.supply = w.ledger.supply :=
  Bilateral.conservation h

theorem finality (h : (exec c a p).run w = .ok ((),v)) (st : BilateralSteps v z) :
    w.fam.localState p.id = none ∧ ∃ ps, z.fam.localState p.id = some (.inl (Bilateral.receipt c .dvp a p ps)) := by
  obtain ⟨fresh,ps,row,_⟩ := Bilateral.committed h
  exact ⟨fresh,ps,st.retained row⟩

theorem rollback (h : (exec c a p).run w = .error e) : Tx.apply [exec c a p] w = w := Bilateral.atomic h

isi "iroha.settlement" / "Dvp" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/settlement.rs::impl Execute for SettlementInstructionBox",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::impl Execute for DvpIsi",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn validate_dvp_preconditions(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn ensure_bilateral_settlement_shape(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn resolve_authorized_settlement_leg_asset_ids(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn settlement_consent_sources(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn settlement_receipt(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::impl VerifiedSettlementNumericPair",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_settlement_numeric_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_authorized_numeric_asset_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovementBatch"]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [conservation]
  invariant := [finality]
  property := [rollback]

end Dvp

namespace Pvp

def exec (c : Context) (a : AccountId) (p : Proposal) : Prog Full Unit := Bilateral.exec .pvp c a p

theorem ok (c a p w v) : (exec c a p).run w = .ok ((),v) ↔ Success .pvp c a p w v := Bilateral.ok ..

theorem within (c a p) : (exec c a p).Within Effects.transfers := Bilateral.within .pvp c a p

theorem authority (h : (exec c a p).run w = .ok ((),v)) : p.first.sender = a ∧
    ∃ key, selectSource c.encoding.decode w.authz a p.id (c.encoding.hash .pvp p)
      p.second.sender p.second.definition = some key := Bilateral.authority h

theorem conservation (h : (exec c a p).run w = .ok ((),v)) : v.ledger.supply = w.ledger.supply :=
  Bilateral.conservation h

theorem finality (h : (exec c a p).run w = .ok ((),v)) (st : BilateralSteps v z) :
    w.fam.localState p.id = none ∧ ∃ ps, z.fam.localState p.id = some (.inl (Bilateral.receipt c .pvp a p ps)) := by
  obtain ⟨fresh,ps,row,_⟩ := Bilateral.committed h
  exact ⟨fresh,ps,st.retained row⟩

theorem rollback (h : (exec c a p).run w = .error e) : Tx.apply [exec c a p] w = w := Bilateral.atomic h

isi "iroha.settlement" / "Pvp" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/settlement.rs::impl Execute for SettlementInstructionBox",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::impl Execute for PvpIsi",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn validate_pvp_preconditions(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn ensure_bilateral_settlement_shape(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn resolve_authorized_settlement_leg_asset_ids(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn settlement_consent_sources(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn settlement_receipt(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::impl VerifiedSettlementNumericPair",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_settlement_numeric_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_authorized_numeric_asset_pair(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovementBatch"]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [conservation]
  invariant := [finality]
  property := [rollback]

end Pvp

end Iroha.Isi.Custody.Settlement
