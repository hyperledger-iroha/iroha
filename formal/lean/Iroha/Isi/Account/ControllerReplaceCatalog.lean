import Iroha.Isi.Account.ControllerReplaceFacts

/-! Catalog entry for ReplaceAccountController, its safety facts over every history, and the
accounts that the change strands. -/
namespace Iroha.Isi.Account.Rekey.Whole

theorem replace_replaced {c who old target} {w v : World State}
    (h : (replace c who old target).run w = .ok ((),v)) :
    ∃ m, Replaced c who old target w m ∧ v = {m with fam := {m.fam with dir := Directory.axt m.fam.dir}} :=
  ((replace_ok ..).1 h).2.2

theorem replace_authority {c who old target} {w v : World State}
    (h : (replace c who old target).run w = .ok ((),v)) :
    Authority w who old ∧ w.ledger.account old = true := ⟨((replace_ok ..).1 h).1,((replace_ok ..).1 h).2.1⟩

theorem replace_balances {c who old target} {w v : World State}
    (h : (replace c who old target).run w = .ok ((),v)) (nd : w.fam.assetKeys.Nodup)
    (complete : ∀ k, (w.ledger.bal k).isSome → k ∈ w.fam.assetKeys) :
    v.ledger.supply = w.ledger.supply ∧ ∃ m x : World State, Collections w.ledger m.ledger ∧
      (∀ (p : Partition), (w.ledger.bal (p.key old)).isSome →
        w.ledger.bal (p.key (c.members.account target)) = none ∧
        m.ledger.bal (p.key (c.members.account target)) = none ∧
        x.ledger.bal (p.key old) = none ∧
        x.ledger.bal (p.key (c.members.account target)) = m.ledger.bal (p.key old)) ∧
      (∀ k : AssetKey, k.account ≠ old → k.account ≠ c.members.account target → x.ledger.bal k = m.ledger.bal k) ∧
      (∀ k, target = .single k → v.ledger = x.ledger) := by
  obtain ⟨m,hm,rfl⟩ := replace_replaced h
  have b := replaced_balances hm nd complete
  exact b

theorem replace_objects {c who old target} {w v : World State}
    (h : (replace c who old target).run w = .ok ((),v)) (exact : Ownership.Exact w.fam.owners)
    (k : Ownership.Kind) (i : Nat) :
    (w.fam.owners.owner k i = some old → (Ownership.selected w.fam.owners k old).count i = 1 ∧
      v.fam.owners.owner k i = some (c.members.account target)) ∧
    (w.fam.owners.owner k i ≠ some old → v.fam.owners.owner k i = w.fam.owners.owner k i) ∧
    Ownership.Exact v.fam.owners := by
  obtain ⟨m,hm,rfl⟩ := replace_replaced h
  exact replaced_objects hm exact k i

/-- Approvals of the old policy cannot be carried over, the identity changes, the successor was
unregistered, and retained escrow or VPN custody and monetary policy accounts were refused. -/
theorem replace_guards {c who old target} {w v : World State}
    (h : (replace c who old target).run w = .ok ((),v)) :
    Iroha.Isi.Registry.Multisig.candidates c.multisig old w.fam.proposals = [] ∧
      c.members.account target ≠ old ∧ w.ledger.account (c.members.account target) = false ∧
      Retention.custody w.fam.custody old = .ok () ∧
      Retention.receiptsClear w.fam.receipts old = true ∧
      w.fam.retained.monetary.rekeyClear old = true := by
  obtain ⟨m,⟨ha,r,_,x,⟨rd,hp,_⟩,_⟩,_⟩ := replace_replaced h
  obtain ⟨_,_,_,hr,hc,hm,_⟩ := scan_ok hp.scan
  exact ⟨ha.quiet,ha.changes,ha.fresh,hc,hr,hm⟩

/-- A new key does not free its owner to open another citizen referendum: the open one follows, and
the replacement is refused if the new ID already has one. -/
theorem replace_keeps_open_referendum {c who old target} {w v : World State}
    (h : (replace c who old target).run w = .ok ((),v)) :
    w.fam.refs.referenda.Follow old (c.members.account target) v.fam.refs.referenda := by
  obtain ⟨m,hm,rfl⟩ := replace_replaced h
  have b := replaced_referenda hm
  exact b

/-- Successful controller replacement excludes a retained anonymous Parliament bond. -/
theorem replace_anonymous_clear {c who old target} {w v : World State}
    (h : (replace c who old target).run w = .ok ((),v)) :
    w.fam.parliament.anonymousRetained old ≠ true := by
  obtain ⟨_,⟨_,_,_,_,⟨_,hp,_⟩,_⟩,_⟩ := replace_replaced h
  have scan := hp.scan
  simp only [Preflight.scan] at scan
  obtain ⟨⟨⟩,_,next⟩ := bind_ok scan
  obtain ⟨_,guarded,_⟩ := bind_ok next
  have clear : Parliament.clear w.fam.parliament old = true := check_ok guarded
  intro retained
  rw [Parliament.anonymous_retained_member_blocks _ _ retained] at clear
  contradiction

/-- Successful replacement excludes economic duties, unexpired nominee holds
and recused or bonded members of an open economic attempt. -/
theorem replace_economic_clear {c who old target} {w v : World State}
    (h : (replace c who old target).run w = .ok ((),v)) :
    EconomicRetention.retained w.fam.parliament.economic old ≠ true := by
  obtain ⟨_,⟨_,_,_,_,⟨_,hp,_⟩,_⟩,_⟩ := replace_replaced h
  have scan := hp.scan
  simp only [Preflight.scan] at scan
  obtain ⟨⟨⟩,_,next⟩ := bind_ok scan
  obtain ⟨_,guarded,_⟩ := bind_ok next
  have clear : Parliament.clear w.fam.parliament old = true := check_ok guarded
  intro retained
  rw [Parliament.economic_obligation_blocks _ _ retained] at clear
  contradiction

theorem replace_backed {c who old target} {w v : World State} {ks : List AssetKey}
    (h : (replace c who old target).run w = .ok ((),v))
    (covers : ∀ k ∈ touchedKeys ((replace c who old target).trace w), k ∈ ks) (nd : ks.Nodup)
    (initial : w.ledger.Backed ks) : v.ledger.Backed ks := run_backed h nd covers initial

inductive Step (c : Codec) (ks : List AssetKey) : World State → World State → Prop
  | replace (who old target) (h : (replace c who old target).run w = .ok ((),v))
      (covers : ∀ k ∈ touchedKeys ((replace c who old target).trace w), k ∈ ks) : Step c ks w v

inductive Reach (c : Codec) (ks : List AssetKey) (w : World State) : World State → Prop
  | refl : Reach c ks w w
  | next : Reach c ks w m → Step c ks m v → Reach c ks w v

/-- Over every history of controller changes totals equal balances, no total changes and the
owner indexes of NFTs, domains and definitions stay exact. -/
theorem reach_invariant {c ks} {w v : World State} (steps : Reach c ks w v) (nd : ks.Nodup)
    (backed : w.ledger.Backed ks) (exact : Ownership.Exact w.fam.owners) :
    v.ledger.Backed ks ∧ v.ledger.supply = w.ledger.supply ∧ Ownership.Exact v.fam.owners := by
  induction steps with
  | refl => exact ⟨backed,rfl,exact⟩
  | next _ step ih =>
    cases step with
    | replace who old target h covers =>
      exact ⟨run_backed h nd covers ih.1,((replace_within ..).supply_eq rfl rfl rfl h).trans ih.2.1,
        (replace_objects h ih.2.2 .nft 0).2.2⟩

/-- Lots, escrow party indexes and reserve markers are neither checked nor moved, and neither is any
retained configuration except the fee and staking policies. After a change to a single key the account they name is gone. -/
theorem stranded_counterexample {c who old k} {w v : World State}
    (h : (replace c who old (.single k)).run w = .ok ((),v)) (nd : w.fam.assetKeys.Nodup) :
    v.ledger.account old = false ∧ v.fam.owners.rwaOwner = w.fam.owners.rwaOwner ∧
      v.fam.sellers = w.fam.sellers ∧ v.fam.buyers = w.fam.buyers ∧ v.fam.retained = w.fam.retained ∧
      v.fam.reserves = w.fam.reserves := by
  obtain ⟨m,hm,rfl⟩ := replace_replaced h
  obtain ⟨a,b,c',d,e,f⟩ := replaced_stranded hm nd
  exact ⟨f k rfl,a,b,c',d,e⟩

/-- A reserve bucket protected by its account identity leaves that protection: its balance
arrives at an identity that no reserve marker names. -/
theorem reserve_escape_counterexample {c who old k} {w v : World State}
    (h : (replace c who old (.single k)).run w = .ok ((),v)) (nd : w.fam.assetKeys.Nodup)
    (complete : ∀ j, (w.ledger.bal j).isSome → j ∈ w.fam.assetKeys) {p : Partition} {r : Nat}
    (held : (w.ledger.bal (p.key old)).isSome) (marked : w.fam.reserves old = some r)
    (unmarked : w.fam.reserves (c.members.account (.single k)) = none) :
    v.fam.reserves old = some r ∧ v.fam.reserves (c.members.account (.single k)) = none ∧
      v.ledger.account old = false ∧ v.ledger.bal (p.key old) = none ∧
      ∃ m : World State, Collections w.ledger m.ledger ∧
        v.ledger.bal (p.key (c.members.account (.single k))) = m.ledger.bal (p.key old) := by
  obtain ⟨gone,_,_,_,_,hr⟩ := stranded_counterexample h nd
  obtain ⟨_,m,x,hc,move,_,same⟩ := replace_balances h nd complete
  obtain ⟨_,_,a,b⟩ := move p held
  rw [← same k rfl] at a b
  exact ⟨hr ▸ marked,hr ▸ unmarked,gone,a,m,hc,b⟩

/-- No replacement retires a fee sink, sponsor vault, stake escrow or slash sink of the executing or
the pending policy. A due slash or fee would otherwise pay an account that no longer exists. -/
theorem replace_keeps_payees {c who old target} {w v : World State}
    (h : (replace c who old target).run w = .ok ((),v)) (cut : Iroha.Isi.Registry.AccountRemoval.Cut)
    (bound : cut = w.fam.retained.monetary.predecessor ∨ cut = w.fam.retained.monetary.pending) :
    (∀ f, cut.fees = some f → f.sink ≠ old ∧ f.sponsorVault ≠ old) ∧
      ∀ s, cut.stake = some s → s.escrow ≠ old ∧ s.slashSink ≠ old := by
  have clear := (replace_guards h).2.2.2.2.2
  have none : cut.pays old = false := by
    simp only [Iroha.Isi.Registry.AccountRemoval.Monetary.rekeyClear, Bool.and_eq_true,
      Bool.not_eq_true'] at clear
    rcases bound with rfl | rfl
    · exact clear.1
    · exact clear.2
  simp only [Iroha.Isi.Registry.AccountRemoval.Cut.pays, Bool.or_eq_false_iff] at none
  refine ⟨fun f e => ?_, fun s e => ?_⟩
  · simpa [e] using none.1
  · simpa [e, Iroha.Isi.Registry.AccountRemoval.StakeAccounts.names] using none.2

/-- A claim-fee exempt authority is not checked: the policy keeps naming the removed identity. -/
theorem exempt_authority_counterexample {c who old k} {w v : World State}
    {f : Iroha.Isi.Registry.AccountRemoval.FeeAccounts}
    (policy : w.fam.retained.monetary.pending.fees = some f) (listed : old ∈ f.exempt)
    (h : (replace c who old (.single k)).run w = .ok ((),v)) (nd : w.fam.assetKeys.Nodup) :
    v.fam.retained.monetary.pending.fees = some f ∧ old ∈ f.exempt ∧ v.ledger.account old = false := by
  obtain ⟨gone,_,_,_,hr,_⟩ := stranded_counterexample h nd
  exact ⟨by rw [hr]; exact policy,listed,gone⟩

/-- No movement can credit an identity that the change removed. -/
theorem removed_account_refuses_credit {c who old k} {w v : World State}
    (h : (replace c who old (.single k)).run w = .ok ((),v)) (nd : w.fam.assetKeys.Nodup)
    (src dst : AssetKey) (q : Nat) (to : dst.account = old) : ∀ l, v.ledger.move src dst q ≠ .ok l := by
  intro l ok
  have live := (Ledger.move_ok ok).2.2.2.1
  rw [to,(stranded_counterexample h nd).1] at live
  cases live

isi "iroha.account.controller.replace" where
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
    "crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for ReplaceAccountController {",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn replace_account_controller(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn rekey_account_id(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn remove_account_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn is_permission_account_associated(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn ensure_rekeyed_id_was_not_given_up(",
    "crates/iroha_core/src/smartcontracts/isi/staking.rs::pub(super) fn ensure_rekey_preserves_liability(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn ensure_account_rekey_preserves_monetary_policy(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn require_no_outstanding_proposals(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn reconcile_multisig_transition(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn multisig_state_from_policy(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn persist_multisig_account_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn configure_roles(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn replace_account_id_in_public_lane(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn ensure_rekey_keeps_one_open_referendum(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn replace_account_id_in_citizens(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn replace_account_id_in_citizen_referenda(",
    "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::pub fn open_referendum_of<'world>(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn replace_account_id_in_governance(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn replace_account_id_in_oracle(",
    "crates/iroha_core/src/smartcontracts/isi/multisig/parliament_rekey.rs::pub(super) fn ensure_account_rekey_preserves_bindings(",
    "crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn retains_citizenship_bond(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(crate) fn retains_citizenship_bond(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(crate) fn retains_bond_for_requests_through(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn any_bond_source(",
    "crates/iroha_core/src/sns.rs::fn prepare_all_account_alias_lease_rekeys(",
    "crates/iroha_core/src/smartcontracts/isi/bond.rs::pub(crate) fn rekey_bond_references(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn preflight_c10_rekey(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn apply_c10_rekey(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub(crate) fn global_data_trigger_permission_rekeys(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub fn replace_account_id(&mut self, old: &AccountId, new: &AccountId) -> Result<()> {",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn prepare_rekey(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn finish_rekey(",
    "crates/iroha_core/src/validation_fee_rewards/beneficiary.rs::pub fn rekey_beneficiary(",
    "crates/iroha_core/src/state/fastpq_governance_source.rs::pub(crate) fn validate_fastpq_governance_rekey(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_replace_account_controller_initial("]
  model := replace
  characterization := [replace_ok]
  effects := [replace_within]
  authority := [replace_authority]
  conservation := [replace_balances]
  invariant := [replace_objects, replace_guards, replace_keeps_payees, replace_keeps_open_referendum, replace_anonymous_clear,
    replace_economic_clear, replace_backed]
  property := [stranded_counterexample, reserve_escape_counterexample, exempt_authority_counterexample,
    removed_account_refuses_credit]

end Iroha.Isi.Account.Rekey.Whole
