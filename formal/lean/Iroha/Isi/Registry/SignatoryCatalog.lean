import Iroha.Isi.Registry.SignatorySafety

/-! Catalog entries for AddSignatory, RemoveSignatory and SetAccountQuorum. Controller keys, key
ordering, account derivation and canonical encodings are inputs; role and account events are
omitted. The authority reads project the alias tables that the identity change later writes. The
native record projects the policy of the account's controller record, its only stored copy, and the
TTL of its native state; the identity change also records the controller of the new identity. -/
namespace Iroha.Isi.Registry
open Iroha.Isi.Account.Rekey
open Iroha.Isi.Account.Rekey.Whole (Codec)
open Signatory (State Edit prepared wholeWorld authorityWorld edited signer)

namespace AddSignatory

def exec (c : Codec) (who target : AccountId) (key : Nat) : Prog State Unit :=
  Signatory.exec c (.add key) who target

theorem ok (c : Codec) (who target) (key : Nat) (w v : World State) :
    (exec c who target key).run w = .ok ((),v) ↔ Signatory.Done c (.add key) who target w v := Signatory.exec_ok ..

theorem within (c who target key) : (exec c who target key).Within Whole.bounds := Signatory.exec_within _ _ _ _

theorem authority {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v)) :
    Controller.Authorized (authorityWorld w) who target := Signatory.authority h

theorem foreign_needs_token {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v))
    (ng : Controller.genesis w.fam.authority = false) (live : w.ledger.account who = true) (ne : who ≠ target) :
    w.authz.holds who (Controller.token target) = true := Signatory.foreign_needs_token h ng live ne

theorem conservation {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := Signatory.conservation h

theorem balances {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v))
    (nd : w.fam.whole.assetKeys.Nodup)
    (complete : ∀ k, (w.ledger.bal k).isSome → k ∈ w.fam.whole.assetKeys) :
    ∃ r, prepared c (.add key) (wholeWorld w) target = .ok r ∧ (r.next.account = target ∨
      ∃ m x : World Whole.State, Collections w.ledger m.ledger ∧
      ∀ (p : Partition), (w.ledger.bal (p.key target)).isSome →
        w.ledger.bal (p.key r.next.account) = none ∧ m.ledger.bal (p.key r.next.account) = none ∧
        x.ledger.bal (p.key target) = none ∧
        x.ledger.bal (p.key r.next.account) = m.ledger.bal (p.key target)) := Signatory.balances h nd complete

/-- The signer joins with weight one; the threshold and the existing weights are unchanged. -/
theorem record {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v)) :
    ∃ r, prepared c (.add key) (wholeWorld w) target = .ok r ∧
      v.fam.whole.native.native r.next.account = some (some r.next) ∧
      r.next.spec.quorum = r.prior.spec.quorum ∧ r.next.spec.ttl = r.prior.spec.ttl ∧
      (∀ m ∈ r.prior.spec.signatories, m.1 ≠ signer c key) ∧
      (∀ m, m ∈ r.next.spec.signatories ↔ m = (signer c key,1) ∨ m ∈ r.prior.spec.signatories) ∧
      r.next.spec.quorum ≠ 0 ∧ r.next.spec.quorum.toNat ≤ Native.weight r.next.spec := by
  obtain ⟨r,hr,he,_,hn,q1,q2,_⟩ := Signatory.record h
  obtain ⟨a,b,d,e⟩ := Signatory.edited_add he
  exact ⟨r,hr,hn,b,d,a,e,q1,q2⟩

theorem referenda {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v)) :
    ∃ r, Signatory.prepared c (.add key) (Signatory.wholeWorld w) target = .ok r ∧
      ((r.next.account = target ∧ v.fam.whole.refs.referenda = w.fam.whole.refs.referenda) ∨
        (r.next.account ≠ target ∧
          w.fam.whole.refs.referenda.Follow target r.next.account v.fam.whole.refs.referenda)) :=
  Signatory.referenda h

theorem objects {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v))
    (exact : Ownership.Exact w.fam.whole.owners) : Ownership.Exact v.fam.whole.owners := Signatory.objects h exact

theorem records {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v))
    (good : Signatory.RecordsOk w.fam.whole) : Signatory.RecordsOk v.fam.whole := Signatory.records h good

theorem backed {c who target key} {w v : World State} {ks : List AssetKey}
    (h : (exec c who target key).run w = .ok ((),v))
    (covers : ∀ k ∈ touchedKeys ((exec c who target key).trace w), k ∈ ks) (nd : ks.Nodup)
    (initial : w.ledger.Backed ks) : v.ledger.Backed ks := run_backed h nd covers initial

theorem stranded_counterexample {c who target key} {w v : World State}
    (h : (exec c who target key).run w = .ok ((),v)) :
    v.fam.whole.owners.rwaOwner = w.fam.whole.owners.rwaOwner ∧ v.fam.whole.sellers = w.fam.whole.sellers ∧
      v.fam.whole.buyers = w.fam.whole.buyers ∧ v.fam.whole.retained = w.fam.whole.retained ∧
      v.fam.whole.reserves = w.fam.whole.reserves := Signatory.stranded h

isi "iroha.instruction.v1::transparent::AddSignatory" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/multisig.rs::impl Execute for AddSignatory {",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn rekey_multisig_account(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn rekey_account_id(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn remove_account_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn is_permission_account_associated(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn recorded_multisig_policy(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn policy_with_signatory(",
    "crates/iroha_data_model/src/account/controller.rs::pub fn new(threshold: u16, members: Vec<MultisigMember>)",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn validate_registration(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn write_rekeyed_controller_record(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn load_multisig_account_state_optional(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn persist_multisig_account_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn require_no_outstanding_proposals(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn materialize_missing_signatory_accounts(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn configure_roles(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_accounts_share_active_lineage(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_replace_account_controller_initial("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority, foreign_needs_token]
  conservation := [conservation, balances]
  invariant := [record, objects, records, referenda, backed]
  property := [stranded_counterexample]

end AddSignatory

namespace RemoveSignatory

def exec (c : Codec) (who target : AccountId) (key : Nat) : Prog State Unit :=
  Signatory.exec c (.remove key) who target

theorem ok (c : Codec) (who target) (key : Nat) (w v : World State) :
    (exec c who target key).run w = .ok ((),v) ↔ Signatory.Done c (.remove key) who target w v := Signatory.exec_ok ..

theorem within (c who target key) : (exec c who target key).Within Whole.bounds := Signatory.exec_within _ _ _ _

theorem authority {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v)) :
    Controller.Authorized (authorityWorld w) who target := Signatory.authority h

theorem foreign_needs_token {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v))
    (ng : Controller.genesis w.fam.authority = false) (live : w.ledger.account who = true) (ne : who ≠ target) :
    w.authz.holds who (Controller.token target) = true := Signatory.foreign_needs_token h ng live ne

theorem conservation {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := Signatory.conservation h

theorem balances {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v))
    (nd : w.fam.whole.assetKeys.Nodup)
    (complete : ∀ k, (w.ledger.bal k).isSome → k ∈ w.fam.whole.assetKeys) :
    ∃ r, prepared c (.remove key) (wholeWorld w) target = .ok r ∧ (r.next.account = target ∨
      ∃ m x : World Whole.State, Collections w.ledger m.ledger ∧
      ∀ (p : Partition), (w.ledger.bal (p.key target)).isSome →
        w.ledger.bal (p.key r.next.account) = none ∧ m.ledger.bal (p.key r.next.account) = none ∧
        x.ledger.bal (p.key target) = none ∧
        x.ledger.bal (p.key r.next.account) = m.ledger.bal (p.key target)) := Signatory.balances h nd complete

/-- Exactly the named signer leaves; the threshold never rises and stays reachable. -/
theorem record {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v)) :
    ∃ r, prepared c (.remove key) (wholeWorld w) target = .ok r ∧
      v.fam.whole.native.native r.next.account = some (some r.next) ∧
      (∃ m ∈ r.prior.spec.signatories, m.1 = signer c key) ∧ r.next.spec.ttl = r.prior.spec.ttl ∧
      r.next.spec.signatories = r.prior.spec.signatories.filter (·.1 != signer c key) ∧
      r.next.spec.quorum.toNat ≤ r.prior.spec.quorum.toNat ∧
      r.next.spec.quorum ≠ 0 ∧ r.next.spec.quorum.toNat ≤ Native.weight r.next.spec := by
  obtain ⟨r,hr,he,_,hn,q1,q2,_⟩ := Signatory.record h
  obtain ⟨a,b,d,e⟩ := Signatory.edited_remove he
  exact ⟨r,hr,hn,a,b,d,e,q1,q2⟩

theorem referenda {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v)) :
    ∃ r, Signatory.prepared c (.remove key) (Signatory.wholeWorld w) target = .ok r ∧
      ((r.next.account = target ∧ v.fam.whole.refs.referenda = w.fam.whole.refs.referenda) ∨
        (r.next.account ≠ target ∧
          w.fam.whole.refs.referenda.Follow target r.next.account v.fam.whole.refs.referenda)) :=
  Signatory.referenda h

theorem objects {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v))
    (exact : Ownership.Exact w.fam.whole.owners) : Ownership.Exact v.fam.whole.owners := Signatory.objects h exact

theorem records {c who target key} {w v : World State} (h : (exec c who target key).run w = .ok ((),v))
    (good : Signatory.RecordsOk w.fam.whole) : Signatory.RecordsOk v.fam.whole := Signatory.records h good

theorem backed {c who target key} {w v : World State} {ks : List AssetKey}
    (h : (exec c who target key).run w = .ok ((),v))
    (covers : ∀ k ∈ touchedKeys ((exec c who target key).trace w), k ∈ ks) (nd : ks.Nodup)
    (initial : w.ledger.Backed ks) : v.ledger.Backed ks := run_backed h nd covers initial

theorem stranded_counterexample {c who target key} {w v : World State}
    (h : (exec c who target key).run w = .ok ((),v)) :
    v.fam.whole.owners.rwaOwner = w.fam.whole.owners.rwaOwner ∧ v.fam.whole.sellers = w.fam.whole.sellers ∧
      v.fam.whole.buyers = w.fam.whole.buyers ∧ v.fam.whole.retained = w.fam.whole.retained ∧
      v.fam.whole.reserves = w.fam.whole.reserves := Signatory.stranded h

isi "iroha.instruction.v1::transparent::RemoveSignatory" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/multisig.rs::impl Execute for RemoveSignatory {",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn rekey_multisig_account(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn rekey_account_id(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn remove_account_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn is_permission_account_associated(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn recorded_multisig_policy(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn policy_without_signatory(",
    "crates/iroha_data_model/src/account/controller.rs::pub fn new(threshold: u16, members: Vec<MultisigMember>)",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn validate_registration(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn write_rekeyed_controller_record(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn load_multisig_account_state_optional(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn persist_multisig_account_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn require_no_outstanding_proposals(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn resolve_signatory_account(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_accounts_share_active_lineage(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_replace_account_controller_initial("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority, foreign_needs_token]
  conservation := [conservation, balances]
  invariant := [record, objects, records, referenda, backed]
  property := [stranded_counterexample]

end RemoveSignatory

namespace SetAccountQuorum

def exec (c : Codec) (who target : AccountId) (q : UInt16) (nz : q ≠ 0) : Prog State Unit :=
  Signatory.exec c (.quorum q nz) who target

theorem ok (c : Codec) (who target) (q : UInt16) (nz : q ≠ 0) (w v : World State) :
    (exec c who target q nz).run w = .ok ((),v) ↔ Signatory.Done c (.quorum q nz) who target w v := Signatory.exec_ok ..

theorem within (c who target q nz) : (exec c who target q nz).Within Whole.bounds := Signatory.exec_within _ _ _ _

theorem authority {c who target q nz} {w v : World State} (h : (exec c who target q nz).run w = .ok ((),v)) :
    Controller.Authorized (authorityWorld w) who target := Signatory.authority h

theorem foreign_needs_token {c who target q nz} {w v : World State} (h : (exec c who target q nz).run w = .ok ((),v))
    (ng : Controller.genesis w.fam.authority = false) (live : w.ledger.account who = true) (ne : who ≠ target) :
    w.authz.holds who (Controller.token target) = true := Signatory.foreign_needs_token h ng live ne

theorem conservation {c who target q nz} {w v : World State} (h : (exec c who target q nz).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := Signatory.conservation h

theorem balances {c who target q nz} {w v : World State} (h : (exec c who target q nz).run w = .ok ((),v))
    (nd : w.fam.whole.assetKeys.Nodup)
    (complete : ∀ k, (w.ledger.bal k).isSome → k ∈ w.fam.whole.assetKeys) :
    ∃ r, prepared c (.quorum q nz) (wholeWorld w) target = .ok r ∧ (r.next.account = target ∨
      ∃ m x : World Whole.State, Collections w.ledger m.ledger ∧
      ∀ (p : Partition), (w.ledger.bal (p.key target)).isSome →
        w.ledger.bal (p.key r.next.account) = none ∧ m.ledger.bal (p.key r.next.account) = none ∧
        x.ledger.bal (p.key target) = none ∧
        x.ledger.bal (p.key r.next.account) = m.ledger.bal (p.key target)) := Signatory.balances h nd complete

/-- Only the threshold changes, to a positive value that the members can reach. -/
theorem record {c who target q nz} {w v : World State} (h : (exec c who target q nz).run w = .ok ((),v)) :
    ∃ r, prepared c (.quorum q nz) (wholeWorld w) target = .ok r ∧
      v.fam.whole.native.native r.next.account = some (some r.next) ∧
      r.next.spec = {r.prior.spec with quorum := q} ∧ q.toNat ≤ Native.weight r.next.spec := by
  obtain ⟨r,hr,he,_,hn,_,q2,_⟩ := Signatory.record h
  have eq : r.next.spec = {r.prior.spec with quorum := q} := (Except.ok.inj he).symm
  have hq : r.next.spec.quorum = q := by rw [eq]
  exact ⟨r,hr,hn,eq,hq ▸ q2⟩

theorem referenda {c who target q nz} {w v : World State} (h : (exec c who target q nz).run w = .ok ((),v)) :
    ∃ r, Signatory.prepared c (.quorum q nz) (Signatory.wholeWorld w) target = .ok r ∧
      ((r.next.account = target ∧ v.fam.whole.refs.referenda = w.fam.whole.refs.referenda) ∨
        (r.next.account ≠ target ∧
          w.fam.whole.refs.referenda.Follow target r.next.account v.fam.whole.refs.referenda)) :=
  Signatory.referenda h

theorem objects {c who target q nz} {w v : World State} (h : (exec c who target q nz).run w = .ok ((),v))
    (exact : Ownership.Exact w.fam.whole.owners) : Ownership.Exact v.fam.whole.owners := Signatory.objects h exact

theorem records {c who target q nz} {w v : World State} (h : (exec c who target q nz).run w = .ok ((),v))
    (good : Signatory.RecordsOk w.fam.whole) : Signatory.RecordsOk v.fam.whole := Signatory.records h good

theorem backed {c who target q nz} {w v : World State} {ks : List AssetKey}
    (h : (exec c who target q nz).run w = .ok ((),v))
    (covers : ∀ k ∈ touchedKeys ((exec c who target q nz).trace w), k ∈ ks) (nd : ks.Nodup)
    (initial : w.ledger.Backed ks) : v.ledger.Backed ks := run_backed h nd covers initial

theorem stranded_counterexample {c who target q nz} {w v : World State}
    (h : (exec c who target q nz).run w = .ok ((),v)) :
    v.fam.whole.owners.rwaOwner = w.fam.whole.owners.rwaOwner ∧ v.fam.whole.sellers = w.fam.whole.sellers ∧
      v.fam.whole.buyers = w.fam.whole.buyers ∧ v.fam.whole.retained = w.fam.whole.retained ∧
      v.fam.whole.reserves = w.fam.whole.reserves := Signatory.stranded h

isi "iroha.instruction.v1::transparent::SetAccountQuorum" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/multisig.rs::impl Execute for SetAccountQuorum {",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn rekey_multisig_account(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn rekey_account_id(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn remove_account_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn is_permission_account_associated(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn recorded_multisig_policy(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn policy_with_threshold(",
    "crates/iroha_data_model/src/account/controller.rs::pub fn new(threshold: u16, members: Vec<MultisigMember>)",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn validate_registration(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn write_rekeyed_controller_record(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn load_multisig_account_state_optional(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn persist_multisig_account_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn require_no_outstanding_proposals(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_accounts_share_active_lineage(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_replace_account_controller_initial("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority, foreign_needs_token]
  conservation := [conservation, balances]
  invariant := [record, objects, records, referenda, backed]
  property := [stranded_counterexample]

end SetAccountQuorum

end Iroha.Isi.Registry
