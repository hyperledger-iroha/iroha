import Iroha.Isi.Registry.LifecycleUnregisterDomain

/-! Catalog entry for Unregister<Domain>, with its effect on every definition, balance, total and
permission, and the alias rows its per-definition loop leaves behind. Deletion events and the
quantity capture, which only observes the operation, are omitted. -/
namespace Iroha.Isi.Registry.LifecycleUnregisterDomain
open LifecycleDomainMutation (plan objectImage erased retired numeric)
open LifecycleDomainLabels (Domain)
open LifecycleRetirement (eraseImage eraseIndexes retiredLedger)
open Metadata (put)

theorem after_supply (ks : List AssetKey) (l : Ledger) (e : AssetDefId)
    (h : ∀ k ∈ ks, k.definition ≠ e) : (Teardown.afterKeys ks l).supply e = l.supply e := by
  induction ks generalizing l with
  | nil => rfl
  | cons k ks ih =>
    have hk := h k List.mem_cons_self
    refine (ih _ (fun j hj => h j (List.mem_cons_of_mem _ hj))).trans ?_
    cases held : l.bal k <;> simp [Teardown.afterOne,held,Teardown.eraseBalance,
      Ledger.setSupply,Ledger.setBal,Ne.symm hk]

theorem erase_keeps_aliases (ks : List AssetKey) (w : World LifecycleRetirement.State) :
    (eraseImage ks w).fam.aliases = w.fam.aliases ∧ (eraseImage ks w).fam.bindings = w.fam.bindings := by
  have one (s : LifecycleRetirement.State) (l : Ledger) (k : AssetKey) :
      (eraseIndexes s l k).aliases = s.aliases ∧ (eraseIndexes s l k).bindings = s.bindings := by
    unfold eraseIndexes
    dsimp only
    split <;> exact ⟨rfl,rfl⟩
  induction ks generalizing w with
  | nil => exact ⟨rfl,rfl⟩
  | cons k ks ih =>
    obtain ⟨a,b⟩ := ih {w with ledger := Teardown.afterOne w.ledger k, fam := eraseIndexes w.fam w.ledger k}
    exact ⟨a.trans (one ..).1,b.trans (one ..).2⟩

/-- Ledger after the definition loop. -/
def retireAll (ds : List AssetDefId) (l : Ledger) : Ledger := ds.foldl retiredLedger l

theorem retire_ledger (ds : List AssetDefId) (w : World LifecycleRetirement.State) :
    (ds.foldl LifecycleDomainRetirement.image w).ledger = retireAll ds w.ledger ∧
      (ds.foldl LifecycleDomainRetirement.image w).authz = w.authz := by
  induction ds generalizing w with
  | nil => exact ⟨rfl,rfl⟩
  | cons d ds ih => exact ih _

theorem retire_all (ds : List AssetDefId) (l : Ledger) :
    (∀ e, (retireAll ds l).spec e = if e ∈ ds then none else l.spec e) ∧
    (∀ e, (retireAll ds l).supply e = if e ∈ ds then 0 else l.supply e) ∧
    (∀ k, (retireAll ds l).bal k = if k.definition ∈ ds then none else l.bal k) := by
  induction ds generalizing l with
  | nil => simp [retireAll]
  | cons d ds ih =>
    obtain ⟨a,b,c⟩ := ih (retiredLedger l d)
    refine ⟨fun e => ?_,fun e => ?_,fun k => ?_⟩
    · refine (a e).trans ?_
      by_cases h1 : e = d <;> by_cases h2 : e ∈ ds <;> simp [retiredLedger,put,h1,h2]
    · refine (b e).trans ?_
      by_cases h1 : e = d <;> by_cases h2 : e ∈ ds <;> simp [retiredLedger,put,h1,h2]
    · refine (c k).trans ?_
      by_cases h1 : k.definition = d <;> by_cases h2 : k.definition ∈ ds <;> simp [retiredLedger,h1,h2]

/-- Every phase of the successor, in terms of the state the instruction read. -/
theorem final_state {a d w v} (h : (completed a d).run w = .ok ((),v)) :
    let (ds,ks) := plan w.fam.world d
    v.ledger = retireAll ds (Teardown.afterKeys ks w.ledger) ∧
    v.authz = (objectImage (tables.project w) d ds).authz ∧
    v.fam.world.quantity.aliases = w.fam.world.quantity.aliases ∧
    v.fam.world.quantity.bindings = w.fam.world.quantity.bindings := by
  obtain ⟨_,m,⟨_,_,_,_,labels,_,rfl⟩,rfl⟩ := (completed_ok ..).1 h
  dsimp only [LifecycleProjection.Slice.inject,tables]
  let ds := (plan w.fam.world d).1
  let ks := (plan w.fam.world d).2
  let o := objectImage (tables.project w) d ds
  obtain ⟨p,q⟩ := retire_ledger ds (numeric.project (erased o ks))
  obtain ⟨x,y⟩ := LifecycleDomainRetirement.alias_frame ds (numeric.project (erased o ks))
  obtain ⟨z,t⟩ := erase_keeps_aliases ks (numeric.project o)
  refine ⟨?_,?_,?_,?_⟩
  · refine p.trans (congrArg (retireAll ds) ?_)
    exact LifecycleRetirement.erase_ledger ks (numeric.project o)
  · refine q.trans ?_
    exact LifecycleRetirement.erase_authz ks (numeric.project o)
  · exact x.trans z
  · exact y.trans t

theorem indexed {a d w v} (h : (completed a d).run w = .ok ((),v)) {k}
    (hk : k ∈ (plan w.fam.world d).2) : k.definition ∈ (plan w.fam.world d).1 := by
  have gs := ((completed_ok ..).1 h).1
  have pre : (DomainBalanceIndex.preflight 0).run
      ⟨(tables.project w).ledger,(tables.project w).authz,LifecycleDomainMutation.index w.fam.world d⟩ =
      .ok ((),⟨(tables.project w).ledger,(tables.project w).authz,LifecycleDomainMutation.index w.fam.world d⟩) := by
    apply (DomainBalanceIndex.preflight_ok ..).2
    refine ⟨fun g hg => gs g ?_,rfl⟩
    simp only [guards,List.mem_append]
    exact Or.inl (Or.inr hg)
  exact (DomainBalanceIndex.indexed_balance pre hk).1

/-- Exactly the domain's definitions disappear, with all their balances and totals. -/
theorem conservation {a d w v} (h : (completed a d).run w = .ok ((),v)) :
    (∀ e ∈ (plan w.fam.world d).1, v.ledger.spec e = none ∧ v.ledger.supply e = 0 ∧
      ∀ k, k.definition = e → v.ledger.bal k = none) ∧
    (∀ e, e ∉ (plan w.fam.world d).1 → v.ledger.spec e = w.ledger.spec e ∧
      v.ledger.supply e = w.ledger.supply e ∧
      ∀ k, k.definition = e → v.ledger.bal k = w.ledger.bal k) := by
  have fin := final_state h
  dsimp only at fin
  obtain ⟨s,t,b⟩ := retire_all (plan w.fam.world d).1
    (Teardown.afterKeys (plan w.fam.world d).2 w.ledger)
  have specs : ∀ ks (l : Ledger), (Teardown.afterKeys ks l).spec = l.spec := by
    intro ks
    induction ks with
    | nil => intro l; rfl
    | cons k ks ih =>
      intro l
      refine (ih _).trans ?_
      unfold Teardown.afterOne
      split <;> rfl
  constructor
  · intro e he
    rw [fin.1]
    refine ⟨by rw [s e,if_pos he],by rw [t e,if_pos he],fun k hk => ?_⟩
    rw [b k,if_pos (hk ▸ he)]
  · intro e he
    rw [fin.1]
    refine ⟨by rw [s e,if_neg he,specs],?_,fun k hk => ?_⟩
    · rw [t e,if_neg he]
      exact after_supply _ _ _ (fun k hk eq => he (eq ▸ indexed h hk))
    · rw [b k,if_neg (hk ▸ he),Teardown.exact_bal,if_neg]
      intro mem
      exact he (hk ▸ indexed h mem)

/-- The asset of an SCCP route with a registered revision backs its escrow, so no teardown removes it. -/
theorem sccp_route_assets_kept {a d w v} (h : (completed a d).run w = .ok ((),v))
    {asset} (row : asset ∈ w.fam.world.quantity.first.sccpRoutes) :
    asset ∉ (plan w.fam.world d).1 := by
  have closed := ((completed_ok ..).1 h).1
    (!(w.fam.world.quantity.first.sccpRoutes.any fun asset =>
      (plan w.fam.world d).1.contains asset),Err.policy)
    (by simp only [guards,definitions,List.mem_append,List.mem_cons,true_or,or_true])
  simp only [Bool.not_eq_true', List.any_eq_false] at closed
  simpa using closed asset row

/-- The object-phase projection the permission and NFT cleanup starts from. -/
def objectsView (w : World State) : World LifecycleDomainObjects.State :=
  ⟨w.ledger,w.authz,{w.fam.world.objects with
    perms := w.fam.world.quantity.perm, space := w.fam.world.labels.spaceId}⟩

/-- Exactly the permissions scoped to the domain, its definitions or its NFTs are removed. -/
theorem permissions_exact {a d w v} (h : (completed a d).run w = .ok ((),v)) (b : AccountId) (p : Perm) :
    v.authz.holds b p = true ↔
    (w.authz.holds b p = true ∧ LifecycleDomainObjects.associated w.fam.world.objects.decode d
      (w.fam.world.labels.spaceId d.2) (plan w.fam.world d).1 p = false) ∧
    ∀ n ∈ w.fam.world.objects.nftKeys, n.domain = d → (w.fam.world.objects.nfts n).isSome = true →
      LifecycleDomainObjects.nftAssociated w.fam.world.objects.decode n p = false := by
  have fin := final_state h
  dsimp only at fin
  rw [fin.2.1]
  exact LifecycleDomainObjects.exact_permissions
    (w := objectsView w) (v := LifecycleDomainObjects.after (objectsView w) d (plan w.fam.world d).1)
    ((LifecycleDomainObjects.phase_ok ..).2 rfl) b p

theorem no_new_permission {a d w v} (h : (completed a d).run w = .ok ((),v)) (b : AccountId) (p : Perm)
    (held : v.authz.holds b p = true) : w.authz.holds b p = true :=
  ((permissions_exact h b p).1 held).1.1

/-- The instruction deletes a definition and keeps both directions of its alias. A resolver
that reads only the binding still returns the deleted definition. -/
theorem dangling_alias_counterexample {a d w v} (h : (completed a d).run w = .ok ((),v))
    {e : AssetDefId} (he : e ∈ (plan w.fam.world d).1) {name : LifecycleDefinition.Alias}
    {b : LifecycleDefinition.Binding}
    (fwd : w.fam.world.quantity.aliases name = some e)
    (rev : w.fam.world.quantity.bindings e = some b) :
    v.ledger.spec e = none ∧ v.fam.world.quantity.aliases name = some e ∧
      v.fam.world.quantity.bindings e = some b := by
  have fin := final_state h
  dsimp only at fin
  exact ⟨((conservation h).1 e he).1,by rw [fin.2.2.1]; exact fwd,by rw [fin.2.2.2]; exact rev⟩

/-- Accounts are universal: no account is created or removed by a domain teardown. -/
theorem accounts_kept {a d w v} (h : (completed a d).run w = .ok ((),v)) :
    v.ledger.account = w.ledger.account := by
  have fin := final_state h
  dsimp only at fin
  rw [fin.1]
  have keys : ∀ ks (l : Ledger), (Teardown.afterKeys ks l).account = l.account := by
    intro ks
    induction ks with
    | nil => intro l; rfl
    | cons k ks ih =>
      intro l
      refine (ih _).trans ?_
      unfold Teardown.afterOne
      split <;> rfl
  have retire : ∀ ds (l : Ledger), (retireAll ds l).account = l.account := by
    intro ds
    induction ds with
    | nil => intro l; rfl
    | cons x ds ih => intro l; exact ih _
  rw [retire,keys]

theorem backed {a d w v} {ks : List AssetKey} (h : (completed a d).run w = .ok ((),v))
    (covers : ∀ k ∈ touchedKeys ((completed a d).trace w), k ∈ ks) (nd : ks.Nodup)
    (initial : w.ledger.Backed ks) : v.ledger.Backed ks := run_backed h nd covers initial

inductive Step (ks : List AssetKey) : World State → World State → Prop
  | retire (a d) (h : (completed a d).run w = .ok ((),v))
      (covers : ∀ k ∈ touchedKeys ((completed a d).trace w), k ∈ ks) : Step ks w v

/-- Over every history of domain teardowns totals equal balances, no account disappears and no
permission appears. -/
theorem reachable_invariant {w v : World State} {ks : List AssetKey}
    (steps : Metadata.Reach (Step ks) w v) (nd : ks.Nodup) (initial : w.ledger.Backed ks) :
    v.ledger.Backed ks ∧ v.ledger.account = w.ledger.account ∧
      ∀ b p, v.authz.holds b p = true → w.authz.holds b p = true := by
  induction steps with
  | refl => exact ⟨initial,rfl,fun _ _ h => h⟩
  | next _ step ih =>
    cases step with
    | retire a d h covers =>
      exact ⟨run_backed h nd covers ih.1,(accounts_kept h).trans ih.2.1,
        fun b p hp => ih.2.2 b p (no_new_permission h b p hp)⟩

isi "iroha.unregister" / "Domain" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for Unregister<Domain> {",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn ensure_kaigi_domain_can_unregister(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn first_call_in_domain",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::pub(crate) fn ensure_nft_domain_unreserved(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn remove_domain_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn is_permission_domain_associated(",
    "crates/iroha_core/src/smartcontracts/isi/nft.rs::pub(crate) fn remove_nft_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/nft.rs::fn is_permission_nft_associated(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn ensure_account_not_retained_by_retail_daily_limit(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn ensure_asset_definitions_not_retained_by_retail_daily_limit(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn remove_asset(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn retire_definition(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(crate) fn ensure_asset_definitions_not_retained_by_routes(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_unregister_domain_initial("]
  model := completed
  characterization := [completed_ok]
  effects := [completed_within]
  authority := [authorized]
  conservation := [conservation]
  invariant := [backed, accounts_kept, sccp_route_assets_kept, no_new_permission]
  property := [permissions_exact, dangling_alias_counterexample]

end Iroha.Isi.Registry.LifecycleUnregisterDomain
