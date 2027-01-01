import Iroha.Isi.Account.RecoveryFinalizeExec
import Iroha.Isi.Account.ControllerReplaceCatalog

/-! Catalog entry for FinalizeAccountRecovery. -/
namespace Iroha.Isi.Account.Recovery.Finalize
open Iroha.Isi.Account.Alias (put)
open Iroha.Isi.Account.Rekey (Whole.Replaced Partition Collections Ownership.Exact)

/-- Whoever submits it, a finalization needs the pending request of that generation, the
guardian quorum, the elapsed timelock, a live lease, and an unbroken identity lineage. -/
theorem quorum {c who n gen} {w v : World Full} (h : (exec c who n gen).run w = .ok ((),v)) :
    ∃ r : Ready, w.fam.policies n = some r.policy ∧ w.fam.requests n = some r.request ∧
      r.request.generation = gen ∧ r.request.status = .pending ∧
      r.policy.quorum.toNat ≤ r.policy.weight r.request.approvals ∧
      r.request.executeAfter ≤ w.fam.whole.dir.bindings.directory.now ∧
      active (recoveryView w) n = .ok r.owner ∧ lineage (recoveryView w) r.request r.owner = .ok () := by
  obtain ⟨r,⟨ha,hp,hr,hg,hs,hq,ht,hl⟩,_⟩ := (exec_ok ..).1 h
  exact ⟨r,hp,hr,hg,hs,by simpa [Policy.reached] using hq,ht,ha,hl⟩

theorem finalized_request {c who n gen} {w v : World Full} (h : (exec c who n gen).run w = .ok ((),v)) :
    ∃ r ids, w.fam.requests n = some r ∧ v.fam.requests n = some (terminal r ids) ∧
      v.fam.policies = w.fam.policies ∧ ∀ k, k ≠ n → v.fam.requests k = w.fam.requests k := by
  obtain ⟨r,he,ids,m,hm,x,hx,rfl⟩ := (exec_ok ..).1 h
  have fam := hm.next
  refine ⟨r.request,ids,he.2.2.1,by simp [record,put],?_,fun k hk => ?_⟩
  · show m.fam.policies = _
    rw [fam]
  · show put m.fam.requests n _ k = _
    rw [fam]
    simp [put,hk]

/-- A request is finalized once: no signer, generation or later state revives it. -/
theorem no_replay {c who n gen} {w v : World Full} (h : (exec c who n gen).run w = .ok ((),v))
    (other : AccountId) (g : Nat) : ∀ z, (exec c other n g).run v ≠ .ok ((),z) := by
  intro z run
  obtain ⟨r,ids,_,hv,_⟩ := finalized_request h
  obtain ⟨t,_,ht,_,hs,_⟩ := quorum run
  rw [hv] at ht
  have : (terminal r ids).status = t.request.status := by rw [Option.some.inj ht]
  rw [hs] at this
  cases this

/-- Every proposal of the recovered account is closed, and recorded in the request, before its
identity changes: no approval granted to the old controller can act for the new one. -/
theorem approvals_closed {c who n gen} {w v : World Full} (h : (exec c who n gen).run w = .ok ((),v)) :
    ∃ r : Ready, ∃ m : World Full, active (recoveryView w) n = .ok r.owner ∧
      Iroha.Isi.Registry.Multisig.candidates c.rekey.multisig r.owner m.fam.whole.proposals = [] ∧
      v.fam.requests n = some (terminal r.request
        ((Iroha.Isi.Registry.Multisig.proposals c.rekey.multisig r.owner w.fam.whole.proposals).map (·.id))) ∧
      v.fam.whole.proposals = m.fam.whole.proposals := by
  obtain ⟨r,he,ids,m,hm,x,hx,rfl⟩ := (exec_ok ..).1 h
  have hp : x.fam.proposals = m.fam.whole.proposals := by
    obtain ⟨_,pr,_,y,hy,hs⟩ := hx
    exact (Rekey.Whole.settled_kept hs).proposals.trans (Rekey.Whole.rekey_frame hy).proposals
  refine ⟨r,m,he.1,hx.1.quiet,?_,hp⟩
  simp [record,put,hm.ids_eq]

/-- The recovered account keeps every total; each stored balance of the old identity arrives at
an empty key of the proposed identity, and nothing is overwritten. -/
theorem balances {c who n gen} {w v : World Full} (h : (exec c who n gen).run w = .ok ((),v))
    (nd : w.fam.whole.assetKeys.Nodup)
    (complete : ∀ k, (w.ledger.bal k).isSome → k ∈ w.fam.whole.assetKeys) :
    v.ledger.supply = w.ledger.supply ∧ ∃ r : Ready, w.fam.requests n = some r.request ∧
      ∃ m x : World Rekey.Whole.State, Collections w.ledger m.ledger ∧
      (∀ (p : Partition), (w.ledger.bal (p.key r.owner)).isSome →
        w.ledger.bal (p.key (c.rekey.members.account (c.controller r.request.candidate))) = none ∧
        m.ledger.bal (p.key (c.rekey.members.account (c.controller r.request.candidate))) = none ∧
        x.ledger.bal (p.key r.owner) = none ∧
        x.ledger.bal (p.key (c.rekey.members.account (c.controller r.request.candidate))) =
          m.ledger.bal (p.key r.owner)) := by
  obtain ⟨r,he,ids,m,hm,x,hx,rfl⟩ := (exec_ok ..).1 h
  have hl : m.ledger = w.ledger := by rw [hm.next]
  have hk : m.fam.whole.assetKeys = w.fam.whole.assetKeys := by rw [hm.next]
  obtain ⟨a,y,z,b,d,_,_⟩ := Rekey.Whole.replaced_balances hx (by show m.fam.whole.assetKeys.Nodup; rw [hk]; exact nd)
    (fun k hb => by
      show k ∈ m.fam.whole.assetKeys
      rw [hk]
      exact complete k (by rw [← hl]; exact hb))
  have a' : x.ledger.supply = m.ledger.supply := a
  have b' : Collections m.ledger y.ledger := b
  rw [hl] at a' b'
  refine ⟨a',r,he.2.2.1,y,z,b',fun p held => ?_⟩
  have := d p (by show (m.ledger.bal _).isSome; rw [hl]; exact held)
  have q : (Rekey.Whole.sub wholeLens m).ledger = w.ledger := hl
  rw [q] at this
  exact this

theorem objects {c who n gen} {w v : World Full} (h : (exec c who n gen).run w = .ok ((),v))
    (exact : Rekey.Ownership.Exact w.fam.whole.owners) : Rekey.Ownership.Exact v.fam.whole.owners := by
  obtain ⟨r,he,ids,m,hm,x,hx,rfl⟩ := (exec_ok ..).1 h
  have hk : m.fam.whole.owners = w.fam.whole.owners := by rw [hm.next]
  exact (Rekey.Whole.replaced_objects hx (by show Rekey.Ownership.Exact m.fam.whole.owners; rw [hk]; exact exact)
    .nft 0).2.2

/-- Recovery gives the new identity the open citizen referendum of the recovered one, and is refused
if the new identity already has one. -/
theorem referenda {c who n gen} {w v : World Full} (h : (exec c who n gen).run w = .ok ((),v)) :
    ∃ r : Ready, w.fam.requests n = some r.request ∧
      w.fam.whole.refs.referenda.Follow r.owner
        (c.rekey.members.account (c.controller r.request.candidate)) v.fam.whole.refs.referenda := by
  obtain ⟨r,he,ids,m,hm,x,hx,rfl⟩ := (exec_ok ..).1 h
  have hk : m.fam.whole.refs = w.fam.whole.refs := by rw [hm.next]
  have b := Rekey.Whole.replaced_referenda hx
  refine ⟨r,he.2.2.1,?_⟩
  rw [← hk]
  exact b

inductive Step (c : Codec) : World Full → World Full → Prop
  | finalize (who n gen) (h : (exec c who n gen).run w = .ok ((),v)) : Step c w v

inductive Reach (c : Codec) (w : World Full) : World Full → Prop
  | refl : Reach c w w
  | next : Reach c w m → Step c m v → Reach c w v

/-- A closed request never changes again, and totals never change, in any history. -/
theorem reach_final {c} {w v : World Full} (steps : Reach c w v) {n r}
    (row : w.fam.requests n = some r) (closed : r.status ≠ .pending) :
    v.fam.requests n = some r ∧ v.ledger.supply = w.ledger.supply := by
  induction steps with
  | refl => exact ⟨row,rfl⟩
  | next _ s ih =>
    cases s with
    | finalize who k gen h =>
      refine ⟨?_,((exec_within ..).supply_eq rfl rfl rfl h).trans ih.2⟩
      obtain ⟨t,ids,ht,_,_,other⟩ := finalized_request h
      by_cases e : n = k
      · subst e
        obtain ⟨q,_,hq,_,hs,_⟩ := quorum h
        rw [ih.1] at hq
        exact absurd (Option.some.inj hq ▸ hs) closed
      · rw [other n e,ih.1]

isi "iroha.account.recovery.finalize" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for FinalizeAccountRecovery {",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn active_account_for_alias(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn ensure_recovery_request_generation(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn ensure_recovery_request_targets_current_lineage(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn invalidate_outstanding_proposals(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn replace_account_controller(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn rekey_account_id(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn remove_account_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn is_permission_account_associated(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn reconcile_multisig_transition("]
  model := exec
  characterization := [exec_ok]
  effects := [exec_within]
  authority := [quorum]
  conservation := [balances]
  invariant := [finalized_request, no_replay, approvals_closed, objects, referenda]

end Iroha.Isi.Account.Recovery.Finalize
