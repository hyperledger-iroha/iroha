import Iroha.Isi.Registry.LifecycleUnregisterDefinition

/-! Catalog entry for Unregister<AssetDefinition>. The retirement owner's quantity candidate,
journal and archive only observe the operation ("failure affects only capture; it never changes
the original business operation or error order"), so they are no part of this state. Deletion
events are omitted. -/
namespace Iroha.Isi.Registry.LifecycleUnregisterDefinition
open LifecycleRetirement (State suffix selected)

/-- No open or funded native escrow or VPN custody of the definition is destroyed. -/
theorem custody_released {a d w v} (h : (completed a d).run w = .ok ((),v)) :
    (∀ defn acc status, (defn,acc,status) ∈ w.fam.first.escrows → defn = d →
      status.active = false ∧ w.ledger.amount ⟨acc,d,.global⟩ = 0) ∧
    (∀ defn acc active, (defn,acc,active) ∈ w.fam.first.vpn → defn = d →
      active = false ∧ w.ledger.amount ⟨acc,d,.global⟩ = 0) := by
  have hg := ((completed_ok ..).1 h).1
  have e := hg (!(w.fam.first.escrows.any fun (defn,acc,status) => d == defn &&
      (status.active || w.ledger.amount ⟨acc,defn,.global⟩ != 0)),Err.policy)
    (by simp [guards,LifecycleRetention.firstGuards,authorityWorld])
  have p := hg (!(w.fam.first.vpn.any fun (defn,acc,active) => d == defn &&
      (active || w.ledger.amount ⟨acc,defn,.global⟩ != 0)),Err.policy)
    (by simp [guards,LifecycleRetention.firstGuards,authorityWorld])
  simp only [Bool.not_eq_true',List.any_eq_false] at e p
  constructor
  · rintro defn acc status row rfl
    simpa using e _ row
  · rintro defn acc active row rfl
    simpa using p _ row

/-- A definition named by a bond, as principal or payment currency, is permanent. -/
theorem bond_definitions_kept {a d w v} (h : (completed a d).run w = .ok ((),v))
    {b p} (row : (b,p) ∈ w.fam.first.bonds) : d ≠ b ∧ d ≠ p := by
  apply LifecycleRetention.first_bonds (w := authorityWorld w) (v := authorityWorld w) (a := a) _ row
  apply (LifecycleRetention.first_ok ..).2
  exact ⟨fun g hg => ((completed_ok ..).1 h).1 g (by simp [guards,hg]),rfl⟩

/-- The asset of an SCCP route backs its escrow, so it stays while the route has a revision. -/
theorem sccp_route_assets_kept {a d w v} (h : (completed a d).run w = .ok ((),v))
    {asset} (row : asset ∈ w.fam.first.sccpRoutes) : d ≠ asset := by
  apply LifecycleRetention.first_sccp_routes (w := authorityWorld w) (v := authorityWorld w)
    (a := a) _ row
  apply (LifecycleRetention.first_ok ..).2
  exact ⟨fun g hg => ((completed_ok ..).1 h).1 g (by simp [guards,hg]),rfl⟩

/-- A retired definition cannot be retired a second time. -/
theorem no_replay {a d w v} (h : (completed a d).run w = .ok ((),v)) (other : AccountId) :
    ∀ z, (completed other d).run v ≠ .ok ((),z) := by
  intro z run
  obtain ⟨_,_,rfl⟩ := (completed_ok ..).1 h
  have live := ((completed_ok ..).1 run).2.1.2.2.2.1
  have gone : (LifecycleRetirement.eraseImage (selected (LifecycleRetirement.after w d) d)
      (LifecycleRetirement.postClean (LifecycleRetirement.after w d) d)).ledger.spec d = none := by
    rw [LifecycleRetirement.erase_ledger]
    have keep : ∀ ks l, (Teardown.afterKeys ks l).spec = l.spec := by
      intro ks
      induction ks with
      | nil => intro l; rfl
      | cons k ks ih =>
        intro l
        refine (ih _).trans ?_
        unfold Teardown.afterOne
        split <;> rfl
    rw [keep]
    simp [LifecycleRetirement.postClean,LifecycleRetirement.after,LifecycleRetirement.retiredLedger,Metadata.put]
  rw [gone] at live
  cases live

/-- Totals equal balances in every state reachable by retirements. -/
inductive BackedStep (ks : List AssetKey) : World State → World State → Prop
  | retire (a d) (h : (completed a d).run w = .ok ((),v))
      (covers : ∀ k ∈ touchedKeys ((completed a d).trace w), k ∈ ks) : BackedStep ks w v

theorem reachable_backed {w v : World State} {ks : List AssetKey}
    (steps : Metadata.Reach (BackedStep ks) w v) (nd : ks.Nodup) (initial : w.ledger.Backed ks) :
    v.ledger.Backed ks := by
  induction steps with
  | refl => exact initial
  | next _ step ih =>
    cases step with
    | retire a d h covers => exact run_backed h nd covers ih

theorem backed {a d w v} {ks : List AssetKey} (h : (completed a d).run w = .ok ((),v))
    (covers : ∀ k ∈ touchedKeys ((completed a d).trace w), k ∈ ks) (nd : ks.Nodup)
    (initial : w.ledger.Backed ks) : v.ledger.Backed ks := run_backed h nd covers initial

isi "iroha.unregister" / "AssetDefinition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for Unregister<AssetDefinition> {",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn monetary_policy_cuts<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn ensure_asset_definition_not_retained_by_monetary_policy(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn remove_asset_definition_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn is_permission_asset_definition_associated(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn ensure_asset_definitions_not_retained_by_retail_daily_limit(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn remove_asset(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn retire_definition(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn remove_asset_with_quantity_candidate(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(crate) fn ensure_asset_definitions_not_retained_by_routes(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_unregister_asset_definition_initial("]
  model := completed
  characterization := [completed_ok]
  effects := [completed_within]
  authority := [authorized]
  conservation := [conservation]
  invariant := [backed, custody_released, bond_definitions_kept, sccp_route_assets_kept, no_replay]
  property := [permissions_exact]

end Iroha.Isi.Registry.LifecycleUnregisterDefinition
