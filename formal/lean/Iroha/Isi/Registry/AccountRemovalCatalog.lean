import Iroha.Isi.Registry.AccountRemovalFacts
import Iroha.Isi.Registry.AccountFrame

/-! Authority, conservation and lifecycle of Unregister<Account>, with the records it leaves. -/
namespace Iroha.Isi.Registry.AccountRemoval
open Metadata (put)
open Iroha.Isi.Account

/-- Removal excludes economic duties, unexpired nominee holds and recused or
bonded members of an open economic attempt, even for the owner. -/
theorem economic_clear {who a} {w v : World State} (h : (exec who a).run w = .ok ((),v)) :
    EconomicRetention.retained w.fam.economic a ≠ true := by
  have guard := ((exec_ok ..).1 h).guards
    (!(EconomicRetention.retained w.fam.economic a),.policy) (by simp [beforeClose])
  simpa using guard

theorem closed_frame {w m : World State} {a : AccountId} (h : (closing w a).run w = .ok ((),m)) :
    m.ledger.supply = w.ledger.supply ∧ m.ledger.account = w.ledger.account ∧ m.authz = w.authz ∧
      m.fam = {w.fam with maintenance := m.fam.maintenance} := by
  obtain ⟨n,hn,rfl⟩ := (closing_ok ..).1 h
  have hc := close_within w.fam.fees a
  exact ⟨hc.supply_eq rfl rfl rfl hn,AccountFrame.accounts hc rfl hn,hc.authz_eq rfl hn,rfl⟩

theorem torn_ledger {a} {w v : World State} (h : Torn a w v) :
    v.ledger = withoutAccount (Teardown.afterKeys (partitions w a) w.ledger) a ∧
    Teardown.CanRemove (partitions w a) w.ledger ∧
    v.fam.details = put w.fam.details a none ∧
    v.fam.sequence a = none := by
  obtain ⟨g,_,rfl⟩ := h
  have q : (rightsRemoved w a).fam.quantity = w.fam.quantity := by
    unfold rightsRemoved
    exact (trigger_frame ..).2.2.1.trans (trigger_frame ..).2.2.1
  have ps : partitions (rights w a) a = partitions w a := by
    unfold partitions
    rw [show (rights w a).fam.quantity = w.fam.quantity from q]
    rfl
  have dt : (nftsRemoved (erased (rights w a) a) a).fam.details = w.fam.details := by
    have fold : ∀ (ns : List LifecycleDomainObjects.Nft) (x : World State),
        (ns.foldl dropNft x).fam.details = x.fam.details := by
      intro ns
      induction ns with
      | nil => intro x; rfl
      | cons n ns ih => intro x; exact ih _
    refine (fold _ _).trans ?_
    show (rightsRemoved w a).fam.details = _
    unfold rightsRemoved
    exact (trigger_frame ..).2.1.trans (trigger_frame ..).2.1
  refine ⟨?_,ps ▸ g,?_,?_⟩
  · show withoutAccount (erased (rights w a) a).ledger a = _
    have : (erased (rights w a) a).ledger = Teardown.afterKeys (partitions (rights w a) a) w.ledger :=
      LifecycleRetirement.erase_ledger ..
    rw [this,ps]
  · show put (nftsRemoved (erased (rights w a) a) a).fam.details a none = _
    rw [dt]
  · simp [final,identityRemoved,put]

theorem authority {who a} {w v : World State} (h : (exec who a).run w = .ok ((),v)) :
    w.fam.context.genesis = true ∨ who = a ∨
      w.ledger.account who = true ∧ w.authz.holds who (token a) = true := by
  have g := ((exec_ok ..).1 h).guards
  by_cases hg : w.fam.context.genesis = true
  · exact Or.inl hg
  by_cases hw : who = a
  · exact Or.inr (Or.inl hw)
  refine Or.inr (Or.inr ⟨?_,?_⟩)
  · exact g (w.ledger.account who,.notFound) (by simp [admission,hg,hw])
  · exact g (w.authz.holds who (token a),.unauthorized) (by simp [admission,hg,hw])

/-- Closing the wallet only moves value. Every definition then loses exactly what the account
still held, nobody else's balance is removed, and the account is gone. -/
theorem conservation {who a} {w v : World State} (h : (exec who a).run w = .ok ((),v)) :
    ∃ m : World State, m.ledger.supply = w.ledger.supply ∧
      (w.fam.quantity.keys.Nodup → ∀ d, v.ledger.supply d +
        m.ledger.total d (partitions m a) = w.ledger.supply d) ∧
      (∀ k, k.account ≠ a → v.ledger.bal k = m.ledger.bal k) ∧
      ((∀ k, (m.ledger.bal k).isSome → k ∈ w.fam.quantity.keys) →
        ∀ k, k.account = a → v.ledger.bal k = none) := by
  obtain ⟨_,m,hm,_,ht⟩ := (exec_ok ..).1 h
  obtain ⟨hs,_,_,hf⟩ := closed_frame hm
  obtain ⟨hl,hg,_,_⟩ := torn_ledger ht
  have keys : m.fam.quantity.keys = w.fam.quantity.keys := by rw [hf]
  refine ⟨m,hs,fun nd d => ?_,fun k hk => ?_,fun all k hk => ?_⟩
  · rw [hl,← hs]
    exact Teardown.exact_supply _ _ d ((keys ▸ nd).filter _) hg
  · rw [hl]
    show (Teardown.afterKeys (partitions m a) m.ledger).bal k = _
    rw [Teardown.exact_bal,if_neg]
    intro mem
    simp [partitions,hk] at mem
  · rw [hl]
    show (Teardown.afterKeys (partitions m a) m.ledger).bal k = _
    rw [Teardown.exact_bal]
    cases hb : m.ledger.bal k with
    | none => simp
    | some q =>
      rw [if_pos]
      simp [partitions,keys,all k (by simp [hb]),hk,hb]

theorem removed {who a} {w v : World State} (h : (exec who a).run w = .ok ((),v)) :
    v.ledger.account a = false ∧ (∀ b, b ≠ a → v.ledger.account b = w.ledger.account b) ∧
      w.ledger.account a = true ∧ v.fam.details a = none := by
  obtain ⟨_,m,hm,ha,ht⟩ := (exec_ok ..).1 h
  obtain ⟨_,hacc,_,_⟩ := closed_frame hm
  obtain ⟨hl,_,hd,_⟩ := torn_ledger ht
  have keep : ∀ ks (l : Ledger), (Teardown.afterKeys ks l).account = l.account := by
    intro ks
    induction ks with
    | nil => intro l; rfl
    | cons k ks ih =>
      intro l
      refine (ih _).trans ?_
      unfold Teardown.afterOne
      split <;> rfl
  refine ⟨by rw [hl]; simp [withoutAccount,put],fun b hb => ?_,?_,by rw [hd]; simp [put]⟩
  · rw [hl]
    simp [withoutAccount,put,hb,keep,hacc]
  · rw [← hacc]
    exact ha (m.ledger.account a,.notFound) (by simp [afterClose])

/-- A removed account cannot be removed again until it is registered again. -/
theorem no_replay {who a} {w v : World State} (h : (exec who a).run w = .ok ((),v)) (other) :
    ∀ z, (exec other a).run v ≠ .ok ((),z) := by
  intro z run
  have gone := (removed h).1
  rw [(removed run).2.2.1] at gone
  cases gone

theorem rights_exact {who a} {w v : World State} (h : (exec who a).run w = .ok ((),v))
    (b : AccountId) (p : Perm) (held : v.authz.holds b p = true) :
    b ≠ a ∧ w.authz.holds b p = true ∧ AccountRemovalRights.associated w.fam.rights a p = false := by
  obtain ⟨_,m,hm,_,ht⟩ := (exec_ok ..).1 h
  obtain ⟨_,_,hz,hf⟩ := closed_frame hm
  have r := ((rights_after ht b p).1 held).1
  refine ⟨r.1,hz ▸ r.2.1,?_⟩
  have := r.2.2.1
  rwa [hf] at this

/-- The escrow party indexes and the native multisig rows of the removed account survive:
no guard reads them and no write clears them, while the replay floor is cleared. An open
escrow can keep a seller or buyer that no longer exists, and outstanding approvals wait
for a later registration of the same identity. -/
theorem retained_rows_counterexample {who a} {w v : World State}
    (h : (exec who a).run w = .ok ((),v)) :
    v.ledger.account a = false ∧ v.fam.sellers a = w.fam.sellers a ∧
      v.fam.buyers a = w.fam.buyers a ∧ v.fam.multisig a = w.fam.multisig a ∧
      v.fam.proposals a = w.fam.proposals a ∧ v.fam.sequence a = none := by
  obtain ⟨_,m,hm,_,ht⟩ := (exec_ok ..).1 h
  obtain ⟨_,_,_,hf⟩ := closed_frame hm
  have seq := (torn_ledger ht).2.2.2
  obtain ⟨_,_,rfl⟩ := ht
  have base : (rightsRemoved m a).fam.sellers = m.fam.sellers ∧ (rightsRemoved m a).fam.buyers = m.fam.buyers ∧
      (rightsRemoved m a).fam.multisig = m.fam.multisig ∧ (rightsRemoved m a).fam.proposals = m.fam.proposals := by
    unfold rightsRemoved
    obtain ⟨_,_,_,a1,a2,a3,a4⟩ := trigger_frame dropC10 (c10Owned m.fam a)
      ((baselineOwned m.fam a).foldl (dropTrigger dropBaseline) (clean m (AccountRemovalRights.associated m.fam.rights a)))
    obtain ⟨_,_,_,b1,b2,b3,b4⟩ := trigger_frame dropBaseline (baselineOwned m.fam a)
      (clean m (AccountRemovalRights.associated m.fam.rights a))
    exact ⟨a1.trans b1,a2.trans b2,a3.trans b3,a4.trans b4⟩
  obtain ⟨_,n1,n2,n3,n4⟩ := nft_frame (nftOwned (erased (rights m a) a).fam.objects a) (erased (rights m a) a)
  have fs : m.fam.sellers = w.fam.sellers ∧ m.fam.buyers = w.fam.buyers ∧
      m.fam.multisig = w.fam.multisig ∧ m.fam.proposals = w.fam.proposals := by
    rw [hf]; exact ⟨rfl,rfl,rfl,rfl⟩
  exact ⟨(removed h).1,congrFun (n1.trans (base.1.trans fs.1)) a,
    congrFun (n2.trans (base.2.1.trans fs.2.1)) a,congrFun (n3.trans (base.2.2.1.trans fs.2.2.1)) a,
    congrFun (n4.trans (base.2.2.2.trans fs.2.2.2)) a,seq⟩

theorem backed {who a} {w v : World State} {ks : List AssetKey} (h : (exec who a).run w = .ok ((),v))
    (covers : ∀ k ∈ touchedKeys ((exec who a).trace w), k ∈ ks) (nd : ks.Nodup)
    (initial : w.ledger.Backed ks) : v.ledger.Backed ks := run_backed h nd covers initial

inductive Step (ks : List AssetKey) : World State → World State → Prop
  | remove (who a) (h : (exec who a).run w = .ok ((),v))
      (covers : ∀ k ∈ touchedKeys ((exec who a).trace w), k ∈ ks) : Step ks w v

/-- In every history of removals totals equal balances, accounts only disappear and no account
gains a permission. -/
theorem reachable_invariant {w v : World State} {ks : List AssetKey}
    (steps : Metadata.Reach (Step ks) w v) (nd : ks.Nodup) (initial : w.ledger.Backed ks) :
    v.ledger.Backed ks ∧ (∀ b, v.ledger.account b = true → w.ledger.account b = true) ∧
      ∀ b p, v.authz.holds b p = true → w.authz.holds b p = true := by
  induction steps with
  | refl => exact ⟨initial,fun _ h => h,fun _ _ h => h⟩
  | next _ step ih =>
    cases step with
    | remove who a h covers =>
      obtain ⟨r1,r2,_,_⟩ := removed h
      refine ⟨run_backed h nd covers ih.1,fun b hb => ih.2.1 b ?_,
        fun b p hp => ih.2.2 b p (rights_exact h b p hp).2.1⟩
      by_cases e : b = a
      · subst e; rw [r1] at hb; cases hb
      · exact r2 b e ▸ hb

isi "iroha.unregister" / "Account" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/producer_finance/bindings.rs::pub(in crate::smartcontracts::isi) fn retained_account(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/bindings.rs::pub(super) fn stage(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/bindings.rs::pub(in crate::smartcontracts::isi) fn kept_account(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/bindings.rs::fn transaction_key(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/bindings.rs::pub(super) fn account_row(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::pub(crate) fn nominees_until(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::pub(crate) fn keep_nominees(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::pub(super) fn keeps_nominee(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::pub(super) fn restore_nominees(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::pub(super) fn accept(",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance/office.rs::fn in_force(",
    "crates/iroha_core/src/governance/economic_authority/offices.rs::pub(super) fn check(",
    "crates/iroha_core/src/governance/economic_authority/offices.rs::pub(super) fn check_registered(",
    "crates/iroha_core/src/governance/economic_authority/offices.rs::pub(super) fn check_kept(",
    "crates/iroha_core/src/governance/economic_authority/offices.rs::pub(super) fn check_recusals(",
    "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn admit(",
    "crates/iroha_core/src/governance/economic_authority.rs::fn validate_attempt(",
    "crates/iroha_data_model/src/governance/economics/authority.rs::pub fn offices(",
    "crates/iroha_data_model/src/governance/economics/authority.rs::pub fn required_acceptances(",
    "crates/iroha_data_model/src/governance/economics/authority.rs::pub fn required_recusals(",
    "crates/iroha_data_model/src/governance/economics/roll.rs::pub const MOTION_WINDOW_MS_V1:",
    "crates/iroha_data_model/src/parameter/parliament_ballot.rs::pub const MAX_NONTERMINAL_ATTEMPTS:",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for Unregister<Account> {",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_account_not_retained_by_monetary_policy(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn ensure_alias_can_change_recovery_binding(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn remove_account_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn is_permission_account_associated(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn guard_account_removal(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::pub(crate) fn ensure_account_not_retained_by_bonds(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn ensure_kaigi_account_can_unregister(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn is_protocol_escrow_custody_account(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn ensure_account_not_retained_by_retail_daily_limit(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn remove_asset_with_quantity_candidate(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_c10_trigger(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_trigger_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_trigger_associated_permissions_for_ids(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn is_permission_trigger_associated_with_any(",
    "crates/iroha_core/src/smartcontracts/isi/nft.rs::pub(crate) fn remove_nft_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/nft.rs::fn is_permission_nft_associated(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn close_account(",
    "crates/iroha_core/src/state.rs::pub fn remove_account_roles(&mut self, account: &AccountId) {",
    "crates/iroha_core/src/state.rs::pub(crate) fn remove_account_alias_bindings_for_account(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_unregister_account_initial("]
  model := exec
  characterization := [exec_ok]
  effects := [exec_within]
  authority := [authority]
  conservation := [conservation]
  invariant := [removed, no_replay, backed, rights_exact, economic_clear]
  property := [retained_rows_counterexample]

end Iroha.Isi.Registry.AccountRemoval
