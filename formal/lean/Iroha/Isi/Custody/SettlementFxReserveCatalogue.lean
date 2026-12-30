import Iroha.Isi.Custody.SettlementFxReserve

namespace Iroha.Isi.Custody.Settlement.Fx.Reserve

theorem registry_preserved (h : (exec c m a i).run w = .ok ((),v)) :
    v.fam.localState = w.fam.localState := by
  obtain ⟨p,_,n,ha,_,_,_,_,_,_,_,_,mid,_,rfl⟩ := (ok ..).1 h
  cases m <;> simp only [Admitted] at ha
  · rw [ha]; rfl
  · rw [ha]; rfl

namespace Funding

def exec (c : Codec) (a : AccountId) (i : ReserveInstruction) : Prog Full Unit := Reserve.exec c .fund a i

theorem ok (c a i w v) : (exec c a i).run w = .ok ((),v) ↔ Success c .fund a i w v := Reserve.ok ..

theorem within (c a i) : (exec c a i).Within (effectsOf .fund) := Reserve.within c .fund a i

theorem authority (h : (exec c a i).run w = .ok ((),v)) :
    ∃ r p, getRegistry w.fam.localState = some r ∧ r.policies i.policyId = some p ∧
    a = p.owner ∧ i.revision = p.revision := by
  obtain ⟨r,p,hr,hp,ha,rev,hd⟩ := Reserve.authority h
  exact ⟨r,p,hr,hp,ha,rev⟩

theorem conservation (h : (exec c a i).run w = .ok ((),v)) : v.ledger.supply = w.ledger.supply := Reserve.conservation h

theorem same_policy (h : (exec c a i).run w = .ok ((),v)) : v.fam.localState = w.fam.localState :=
  registry_preserved h

isi "iroha.settlement" / "FundFxCorridorEscrow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/settlement.rs::impl Execute for FundFxCorridorEscrow",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn validate_fx_escrow_instruction(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn validate_fx_policy_entities(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_fx_corridor_owner_funding(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_fx_corridor_escrow_binding(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovement {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn fx_corridor_registry(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn fx_registry_references_escrow(",
    "crates/iroha_data_model/src/parameter/custom/collection.rs::pub fn get_by_name(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn fx_registry_references_escrow_asset(",
    "crates/iroha_core/src/smartcontracts/isi/asset/uid_enrollment_movement.rs::fn ensure_uid_enrollment_movement("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [conservation]
  invariant := [same_policy]

end Funding

namespace Refund

def exec (c : Codec) (a : AccountId) (i : ReserveInstruction) : Prog Full Unit := Reserve.exec c .refund a i

theorem ok (c a i w v) : (exec c a i).run w = .ok ((),v) ↔ Success c .refund a i w v := Reserve.ok ..

theorem within (c a i) : (exec c a i).Within (effectsOf .refund) := Reserve.within c .refund a i

theorem authority (h : (exec c a i).run w = .ok ((),v)) :
    ∃ r p, getRegistry w.fam.localState = some r ∧ r.policies i.policyId = some p ∧
    a = p.owner ∧ i.revision = p.revision ∧ p.enabled = false := by
  obtain ⟨r,p,hr,hp,ha,rev,hd⟩ := Reserve.authority h
  exact ⟨r,p,hr,hp,ha,rev,hd rfl⟩

theorem conservation (h : (exec c a i).run w = .ok ((),v)) : v.ledger.supply = w.ledger.supply := Reserve.conservation h

theorem same_policy (h : (exec c a i).run w = .ok ((),v)) : v.fam.localState = w.fam.localState :=
  registry_preserved h

isi "iroha.settlement" / "RefundFxCorridorEscrow" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/settlement.rs::impl Execute for RefundFxCorridorEscrow",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn validate_fx_escrow_instruction(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn validate_fx_policy_entities(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_fx_corridor_owner_refund(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_fx_corridor_escrow_binding(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovement {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn fx_corridor_registry(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn fx_registry_references_escrow(",
    "crates/iroha_data_model/src/parameter/custom/collection.rs::pub fn get_by_name(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn fx_registry_references_escrow_asset(",
    "crates/iroha_core/src/smartcontracts/isi/asset/uid_enrollment_movement.rs::fn ensure_uid_enrollment_movement("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [conservation]
  invariant := [same_policy]

end Refund

end Iroha.Isi.Custody.Settlement.Fx.Reserve
