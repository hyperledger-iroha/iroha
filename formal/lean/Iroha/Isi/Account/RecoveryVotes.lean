import Iroha.Isi.Account.RecoveryState

/-! Alias-local generations, replacement votes and cancellation votes. A proposal contributes
no automatic approval. The proposer can be a guardian or the current controller. -/
namespace Iroha.Isi.Account.Recovery
open Iroha.Isi.Account.Alias (readResult readResult_ok readResult_within put)

def Propose.exec (who : AccountId) (n : Name) (candidate : AccountId) (gen : Nat) : Prog State Unit := do
  let w ← view
  let owner ← readResult (active w n)
  let p ← expect (w.fam.policies n) .notFound
  require (who == owner || p.guardian who) .unauthorized
  let prior := w.fam.requests n
  require (!pending prior) .policy
  require (nextGen prior < 2^64) .arithmetic
  require (gen == nextGen prior) .policy
  require (candidate != owner) .policy
  require (!w.ledger.account candidate) .alreadyExists
  setFam (setRequest w.fam n (newRequest w.fam n gen owner candidate who p))

def Approve.exec (who : AccountId) (n : Name) (gen : Nat) : Prog State Unit := do
  let w ← view
  let owner ← readResult (active w n)
  let p ← expect (w.fam.policies n) .notFound
  require (p.guardian who) .unauthorized
  let r ← expect (w.fam.requests n) .notFound
  require (r.generation == gen) .policy
  require (r.status == .pending) .policy
  readResult (lineage w r owner)
  require (!r.cancellations who) .policy
  setFam (setRequest w.fam n (voted r who))

def Cancel.exec (who : AccountId) (n : Name) (gen : Nat) : Prog State Unit := do
  let w ← view
  let owner ← readResult (active w n)
  let p ← expect (w.fam.policies n) .notFound
  let r ← expect (w.fam.requests n) .notFound
  require (r.generation == gen) .policy
  require (r.status == .pending) .policy
  readResult (lineage w r owner)
  require (who == owner || p.guardian who) .unauthorized
  setFam (setRequest w.fam n (cancelled r p who owner))

theorem Propose.ok_iff (who : AccountId) (n : Name) (candidate : AccountId) (gen : Nat)
    (w z : World State) : (Propose.exec who n candidate gen).run w = .ok ((),z) ↔
      ∃ owner, active w n = .ok owner ∧ ∃ p, w.fam.policies n = some p ∧
      (who = owner ∨ p.guardian who = true) ∧ pending (w.fam.requests n) = false ∧
      nextGen (w.fam.requests n) < 2^64 ∧ gen = nextGen (w.fam.requests n) ∧
      candidate ≠ owner ∧ w.ledger.account candidate = false ∧
      z = {w with fam := setRequest w.fam n (newRequest w.fam n gen owner candidate who p)} := by
  isi_ok [Propose.exec,readResult_ok,bne_iff_ne]

theorem Approve.ok_iff (who : AccountId) (n : Name) (gen : Nat) (w z : World State) :
    (Approve.exec who n gen).run w = .ok ((),z) ↔ ∃ owner, active w n = .ok owner ∧
      ∃ p, w.fam.policies n = some p ∧ p.guardian who = true ∧
      ∃ r, w.fam.requests n = some r ∧ r.generation = gen ∧ r.status = .pending ∧
      lineage w r owner = .ok () ∧ r.cancellations who = false ∧
      z = {w with fam := setRequest w.fam n (voted r who)} := by
  isi_ok [Approve.exec,readResult_ok,exists_unit_ok]

theorem Cancel.ok_iff (who : AccountId) (n : Name) (gen : Nat) (w z : World State) :
    (Cancel.exec who n gen).run w = .ok ((),z) ↔ ∃ owner, active w n = .ok owner ∧
      ∃ p, w.fam.policies n = some p ∧ ∃ r, w.fam.requests n = some r ∧ r.generation = gen ∧
      r.status = .pending ∧ lineage w r owner = .ok () ∧ (who = owner ∨ p.guardian who = true) ∧
      z = {w with fam := setRequest w.fam n (cancelled r p who owner)} := by
  isi_ok [Cancel.exec,readResult_ok,exists_unit_ok]

theorem Propose.within (who : AccountId) (n : Name) (candidate : AccountId) (gen : Nat) :
    (Propose.exec who n candidate gen).Within Effects.tables := by
  unfold Propose.exec
  effects [readResult_within]

theorem Approve.within (who : AccountId) (n : Name) (gen : Nat) :
    (Approve.exec who n gen).Within Effects.tables := by
  unfold Approve.exec
  effects [readResult_within]

theorem Cancel.within (who : AccountId) (n : Name) (gen : Nat) :
    (Cancel.exec who n gen).Within Effects.tables := by
  unfold Cancel.exec
  effects [readResult_within]

theorem Propose.authority (h : (Propose.exec who n c gen).run w = .ok ((),z)) :
    ∃ owner p, active w n = .ok owner ∧ w.fam.policies n = some p ∧
      (who = owner ∨ p.guardian who = true) := by
  obtain ⟨o,ho,p,hp,hm,_⟩ := (ok_iff ..).1 h
  exact ⟨o,p,ho,hp,hm⟩

theorem Approve.authority (h : (Approve.exec who n gen).run w = .ok ((),z)) :
    ∃ p, w.fam.policies n = some p ∧ p.guardian who = true := by
  obtain ⟨_,_,p,hp,hm,_⟩ := (ok_iff ..).1 h
  exact ⟨p,hp,hm⟩

theorem Cancel.authority (h : (Cancel.exec who n gen).run w = .ok ((),z)) :
    ∃ owner p, active w n = .ok owner ∧ w.fam.policies n = some p ∧
      (who = owner ∨ p.guardian who = true) := by
  obtain ⟨o,ho,p,hp,_,_,_,_,_,hm,_⟩ := (ok_iff ..).1 h
  exact ⟨o,p,ho,hp,hm⟩

theorem Propose.fresh (h : (Propose.exec who n c gen).run w = .ok ((),z))
    (old : w.fam.requests n = some r) : gen = r.generation+1 := by
  obtain ⟨_,_,_,_,_,_,_,hgen,_⟩ := (ok_iff ..).1 h
  simpa [nextGen,old] using hgen

theorem Approve.same_generation (h : (Approve.exec who n gen).run w = .ok ((),z)) :
    ∃ r, w.fam.requests n = some r ∧ r.generation = gen ∧ r.status = .pending := by
  obtain ⟨_,_,_,_,_,r,hr,hg,hs,_⟩ := (ok_iff ..).1 h
  exact ⟨r,hr,hg,hs⟩

theorem Cancel.terminal_iff (h : (Cancel.exec who n gen).run w = .ok ((),z)) :
    ∃ owner p r t, active w n = .ok owner ∧ w.fam.policies n = some p ∧
      w.fam.requests n = some r ∧ z.fam.requests n = some t ∧ r.generation = gen ∧
      (t.status = .cancelled ↔ who = owner ∨ p.reached (put r.cancellations who true) = true) := by
  obtain ⟨o,ho,p,hp,r,hr,hg,hs,_,_,rfl⟩ := (ok_iff ..).1 h
  refine ⟨o,p,r,cancelled r p who o,ho,hp,hr,by simp [setRequest,put],hg,?_⟩
  by_cases hw : who = o <;> simp [cancelled,hw,hs] <;> split <;> simp_all

isi "iroha.account.recovery.propose" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for ProposeAccountRecovery",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn active_account_for_alias(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn current_account_is_recovery_guardian(",
    "crates/iroha_data_model/src/account/recovery.rs::pub fn contains_guardian(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn proposed_account_id(",
    "crates/iroha_data_model/src/account/recovery.rs::impl AccountRecoveryRequest {",
    "crates/iroha_core/src/sns.rs::fn resolve_active_account_alias(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_owner(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_selector(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_literal(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(",
    "crates/iroha_core/src/sns.rs::fn active_dataspace_record_id(",
    "crates/iroha_core/src/sns.rs::fn active_owner_by_selector(",
    "crates/iroha_core/src/sns.rs::fn record_by_selector(",
    "crates/iroha_core/src/sns.rs::fn decode_record_for_selector(",
    "crates/iroha_core/src/sns.rs::fn effective_status("]
  model := Propose.exec
  characterization := [Propose.ok_iff]
  effects := [Propose.within]
  authority := [Propose.authority]
  invariant := [Propose.fresh]

isi "iroha.account.recovery.approve" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for ApproveAccountRecovery",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn active_account_for_alias(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn current_account_is_recovery_guardian(",
    "crates/iroha_data_model/src/account/recovery.rs::pub fn contains_guardian(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn ensure_recovery_request_generation(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn ensure_recovery_request_targets_current_lineage(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_account_id_rekey_lineage_for_alias(",
    "crates/iroha_core/src/sns.rs::fn active_account_id_rekey_suffix_for_alias<'world>(",
    "crates/iroha_core/src/sns.rs::fn charge(&mut self, units: usize)",
    "crates/iroha_data_model/src/account/rekey.rs::pub fn active_account_id_rekey_predecessors(",
    "crates/iroha_data_model/src/account/rekey.rs::fn validate_transition_provenance(",
    "crates/iroha_data_model/src/account/recovery.rs::pub fn approve(&mut self,",
    "crates/iroha_core/src/sns.rs::fn resolve_active_account_alias(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_owner(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_selector(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_literal(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(",
    "crates/iroha_core/src/sns.rs::fn active_dataspace_record_id(",
    "crates/iroha_core/src/sns.rs::fn active_owner_by_selector(",
    "crates/iroha_core/src/sns.rs::fn record_by_selector(",
    "crates/iroha_core/src/sns.rs::fn decode_record_for_selector(",
    "crates/iroha_core/src/sns.rs::fn effective_status("]
  model := Approve.exec
  characterization := [Approve.ok_iff]
  effects := [Approve.within]
  authority := [Approve.authority]
  invariant := [Approve.same_generation]

isi "iroha.account.recovery.cancel" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for CancelAccountRecovery",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn active_account_for_alias(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn current_account_is_recovery_guardian(",
    "crates/iroha_data_model/src/account/recovery.rs::pub fn contains_guardian(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn ensure_recovery_request_generation(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn ensure_recovery_request_targets_current_lineage(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_account_id_rekey_lineage_for_alias(",
    "crates/iroha_core/src/sns.rs::fn active_account_id_rekey_suffix_for_alias<'world>(",
    "crates/iroha_core/src/sns.rs::fn charge(&mut self, units: usize)",
    "crates/iroha_data_model/src/account/rekey.rs::pub fn active_account_id_rekey_predecessors(",
    "crates/iroha_data_model/src/account/rekey.rs::fn validate_transition_provenance(",
    "crates/iroha_data_model/src/account/recovery.rs::pub fn approve_cancellation(",
    "crates/iroha_data_model/src/account/recovery.rs::pub fn cancel(&mut self)",
    "crates/iroha_data_model/src/account/recovery.rs::pub fn quorum_reached(",
    "crates/iroha_data_model/src/account/recovery.rs::pub fn approval_weight(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_account_alias(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_owner(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_selector(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_literal(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(",
    "crates/iroha_core/src/sns.rs::fn active_dataspace_record_id(",
    "crates/iroha_core/src/sns.rs::fn active_owner_by_selector(",
    "crates/iroha_core/src/sns.rs::fn record_by_selector(",
    "crates/iroha_core/src/sns.rs::fn decode_record_for_selector(",
    "crates/iroha_core/src/sns.rs::fn effective_status("]
  model := Cancel.exec
  characterization := [Cancel.ok_iff]
  effects := [Cancel.within]
  authority := [Cancel.authority]
  invariant := [Cancel.terminal_iff]

end Iroha.Isi.Account.Recovery
