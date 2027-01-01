import Iroha.Isi.Custody.SettlementFxPolicy

/-! Installation of one FX custom parameter in an admitted retained graph. Updating this custom
key preserves the gas, fraud, fee, staking, crypto and validity projections. The immediate
publication has no intervening event or graph writer. The consensus model assumes successful
node-local graph/event buffer reservation and omits the configuration notification. -/
namespace Iroha.Isi.Custody.Settlement.Fx

def install (r : Registry) (s : State) : State := {s with registry := some (some r)}

def setPolicy (p : Policy) (a : AccountId) : Prog State Unit := do
  let next ← preparePolicy p a
  let w ← view
  require (w.fam.graphPool == w.fam.committeePool) .policy
  modifyFam (install next)

theorem setPolicy_ok (p a w v) : (setPolicy p a).run w = .ok ((),v) ↔
    policyAuthority w a p.policyId ∧ entityChecks p w ∧ ∃ old, getRegistry w.fam = some old ∧
      setRevision w p old ∧ w.fam.graphPool = w.fam.committeePool ∧
      v = {w with fam := install (insertPolicy old p) w.fam} := by
  isi_ok [setPolicy,preparePolicy_ok]
  grind

theorem setPolicy_within (p a) : (setPolicy p a).Within Effects.tables := by
  unfold setPolicy preparePolicy
  effects

theorem setPolicy_authority (h : (setPolicy p a).run w = .ok ((),v)) :
    w.authz.holds a ⟨"CanManageFxCorridors",[]⟩ ∨ w.authz.holds a ⟨"CanSetFxCorridorPolicy",[p.policyId]⟩ := by
  have hp := ((setPolicy_ok ..).1 h).1
  simpa [policyAuthority] using hp

theorem setPolicy_revision (h : (setPolicy p a).run w = .ok ((),v)) (hr : getRegistry w.fam = some r)
    (prev : r.policies p.policyId = some previous) :
    p.revision.toNat = previous.revision.toNat + 1 ∧ p.owner = previous.owner ∧
    p.toCorridor = previous.toCorridor ∧ ∃ next, getRegistry v.fam = some next ∧
    next.policies p.policyId = some p ∧ next.usage = r.usage := by
  obtain ⟨ha,he,r₀,h₀,rev,_,rfl⟩ := (setPolicy_ok ..).1 h
  rw [hr] at h₀
  cases h₀
  have pre := (preparePolicy_ok p a w w (insertPolicy r p)).2 ⟨ha,he,r,hr,rev,rfl,rfl⟩
  obtain ⟨hi,ho,hd,row,usage⟩ := exact_revision pre hr prev
  exact ⟨hi,ho,hd,_,rfl,row,usage⟩

isi "iroha.settlement" / "SetFxCorridorPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/settlement.rs::impl Execute for SetFxCorridorPolicy",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn can_set_fx_corridor_policy(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn fx_policy_registry(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn validate_fx_policy_entities(",
    "crates/iroha_core/src/smartcontracts/isi/settlement.rs::fn prepare_fx_policy_registry(",
    "crates/iroha_core/src/state/parameter_publication.rs::fn prepare_parameter_change_with_events(",
    "crates/iroha_core/src/state/parameter_publication.rs::fn install_parameter_change(",
    "crates/iroha_core/src/pipeline_gas_policy/ingress.rs::fn prepare_parameter_with_cadence(",
    "crates/iroha_data_model/src/isi/settlement.rs::pub fn invariant_error(&self)",
    "crates/iroha_data_model/src/isi/settlement.rs::pub fn from_custom_parameter(",
    "crates/iroha_data_model/src/isi/settlement.rs::pub fn fx_corridor_escrow_account_id_v1("]
  model := setPolicy
  characterization := [setPolicy_ok]
  effects := [setPolicy_within]
  authority := [setPolicy_authority]
  invariant := [setPolicy_revision]

end Iroha.Isi.Custody.Settlement.Fx
