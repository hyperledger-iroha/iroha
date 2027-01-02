import Iroha.Isi.Account.CodeDeployRotate

/-! Atomic direct deployment with a checked comparison on both the deployment nonce and the
prior live alias target. The marker is updated only after every nested operation succeeds. -/
namespace Iroha.Isi.Account.Deploy

def exec (e : Environment) (who : AccountId) (i : Input) : Prog State Unit := do
  let w ← view
  require (w.ledger.account who) .notFound
  Alias.readResult (guardedNamespace e w.fam i.addr)
  let n ← Alias.readResult (nonce e w.fam who)
  require (n == i.nonce) .malformed
  require (n < Code.u64Max) .arithmetic
  let p ← Alias.readResult (preflight e who i w)
  ensureSubject who i p
  rotate e who i p
  let t ← view
  require (t.ledger.account who) .notFound
  setFam (writeNonce t.fam who (n+1))

def Accepted (e : Environment) (who : AccountId) (i : Input) (w t : World State) : Prop :=
  w.ledger.account who ∧ guardedNamespace e w.fam i.addr = .ok () ∧ nonce e w.fam who = .ok i.nonce ∧
    i.nonce < Code.u64Max ∧ ∃ p, preflight e who i w = .ok p ∧ ∃ m r,
      HasSubject who i p w m ∧ Rotated e who i p m r ∧ r.ledger.account who ∧
      t = {r with fam := writeNonce r.fam who (i.nonce+1)}

theorem ok_iff (e who i w t) : (exec e who i).run w = .ok ((),t) ↔ Accepted e who i w t := by
  have hu (q : Alias.Check Unit) (u : Unit) (v z : World State) :
      (Alias.readResult q).run v = .ok (u,z) ↔ q = .ok () ∧ z = v := Alias.readResult_ok .. 
  have hs (a i p) (u : Unit) (v z : World State) :
      (ensureSubject a i p).run v = .ok (u,z) ↔ HasSubject a i p v z := ensure_iff ..
  have hr (env a i p) (u : Unit) (v z : World State) :
      (rotate env a i p).run v = .ok (u,z) ↔ Rotated env a i p v z := rotate_ok ..
  isi_ok [exec,Accepted,hu,Alias.readResult_ok,hs,hr]
  all_goals grind

theorem within (e who i) : (exec e who i).Within bounds := by
  unfold exec
  effects [Alias.readResult_within,ensure_within,rotate_within]

theorem authority (e who i w t) (h : (exec e who i).run w = .ok ((),t)) :
    w.ledger.account who ∧ ContractAlias.manage (aliasWorld w) who i.name = .ok () := by
  obtain ⟨ha,_,_,_,p,hp,_⟩ := (ok_iff ..).mp h
  refine ⟨ha,?_⟩
  unfold preflight at hp
  cases managed : ContractAlias.manage (aliasWorld w) who i.name with
  | ok _ => rfl
  | error err =>
    cases hr : priorTarget e who i w <;> simp [hr,managed,Bind.bind,Except.bind] at hp

theorem supply (e who i w t) (h : (exec e who i).run w = .ok ((),t)) :
    t.ledger.supply = w.ledger.supply := (within e who i).supply_eq rfl rfl rfl h

theorem balances (e who i w t) (run : (exec e who i).run w = .ok ((),t))
    (keys : List AssetKey) (nd : keys.Nodup)
    (allKeys : ∀ k ∈ touchedKeys ((exec e who i).trace w), k ∈ keys)
    (backed : w.ledger.Backed keys) (d : AssetDefId) :
    t.ledger.total d keys = w.ledger.total d keys :=
  (within e who i).total_eq rfl rfl rfl run nd allKeys backed d

theorem advances (e who i w t) (h : (exec e who i).run w = .ok ((),t)) :
    nonce e w.fam who = .ok i.nonce ∧ nonce e t.fam who = .ok (i.nonce+1) := by
  obtain ⟨_,_,hn,hmax,_,_,_,r,_,_,_,rfl⟩ := (ok_iff ..).mp h
  exact ⟨hn,read_written e r.fam who (i.nonce+1) (by omega)⟩

/-- A deployment cannot replace a retained binding, even after deactivation. -/
theorem fresh_lifecycle (e who i w t) (h : (exec e who i).run w = .ok ((),t)) :
    Activation.fetchSubject (project activationLens w) i.addr = .ok none := by
  obtain ⟨_,_,_,_,_,_,_,_,⟨b,hb,_⟩,_⟩ := (ok_iff ..).mp h
  exact setup_fresh _ _ _ b hb

theorem no_replay (e who i w t) (h : (exec e who i).run w = .ok ((),t)) (other : Input)
    (old : other.nonce = i.nonce) (u : World State) : (exec e who other).run t ≠ .ok ((),u) := by
  intro again
  have h₁ := (advances e who i w t h).2
  have h₂ := (advances e who other t u again).1
  rw [h₁, old] at h₂
  simp at h₂

/-- The list and the height, as the nested activation reads them. -/
def sameList (w t : State) : Prop :=
  t.activation.core.triggers.registrars = w.activation.core.triggers.registrars ∧
  t.activation.core.triggers.consentContext = w.activation.core.triggers.consentContext

theorem HasSubject.list {who i p} {w t : World State} (h : HasSubject who i p w t) : sameList w.fam t.fam := by
  obtain ⟨b,_,m,hm,rfl⟩ := h
  have same : m.fam.activation = w.fam.activation := by
    unfold Restored at hm
    dsimp only at hm
    split at hm
    · rw [hm]
    · obtain ⟨x,y,⟨_,_,rfl⟩,⟨_,_,rfl⟩,rfl⟩ := hm
      rfl
  simp only [sameList,pin,same,and_self]

theorem Cleared.list {who raw} {w t : World State} (h : Cleared who raw w t) : sameList w.fam t.fam := by
  cases raw with
  | none => cases h; exact ⟨rfl,rfl⟩
  | some old => obtain ⟨_,_,rfl⟩ := h; exact ⟨rfl,rfl⟩

theorem Stopped.list {who old} {w t : World State} (h : Stopped who old w t) : sameList w.fam t.fam := by
  cases old with
  | none => cases h; exact ⟨rfl,rfl⟩
  | some addr =>
    obtain ⟨_,_,_,⟨_,_,_,rfl⟩,rfl⟩ := h
    exact Instance.removeTriggers_list ..

/-- A deployment is never enacted. If the new contract's manifest declares triggers, the committed list
must let the deploying account through, or the block is genesis. -/
theorem triggers_admitted (e who i w t) (h : (exec e who i).run w = .ok ((),t)) :
    ∃ c p, Activation.plan c i.addr i.hash = .ok p ∧ (p.existing = some i.hash ∨
      (Activation.cleaned c i.addr p).fam.core.descriptors p.admission.manifest.content = [] ∨
      w.fam.activation.core.triggers.consentContext.height = 1 ∨
      w.fam.activation.core.triggers.registrars = .absent ∨
      ∃ l, w.fam.activation.core.triggers.registrars = .listed l ∧ who ∈ l) := by
  obtain ⟨_,_,_,_,_,_,_,_,hs,⟨clear,stop,_,hc,hp,⟨_,⟨p,plan,change⟩,_⟩,_⟩,_⟩ := (ok_iff ..).mp h
  refine ⟨_,p,plan,?_⟩
  split at change
  · rename_i same; exact Or.inl (by simpa using same)
  · refine Or.inr ?_
    by_cases none_ : (Activation.cleaned (project activationLens stop) i.addr p).fam.core.descriptors
        p.admission.manifest.content = []
    · exact Or.inl none_
    · have ok := Activation.changed_admitted plan change none_
      have l := hp.list.1.trans (hc.list.1.trans hs.list.1)
      have c := hp.list.2.trans (hc.list.2.trans hs.list.2)
      simp only [project,activationLens,Registry.TriggerRegistration.admitted,l,c,
        Registry.TriggerPolicy.admitted_iff,beq_iff_eq,Bool.false_eq_true,false_or] at ok
      exact Or.inr ok

isi "iroha.instruction.v1::smart_contract_code::CommitContractDeployment" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::CommitContractDeployment",
    "crates/iroha_core/src/smartcontracts/code.rs::pub fn protected_contract_namespaces(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn decode_protected_contract_namespaces(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn protected_contract_namespaces_cover(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub fn validate_protected_contract_namespaces(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_contract_subject_binding(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn fetch_contract_lifecycle_binding<",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn validate_for(&self, address: &ContractAddress)",
    "crates/iroha_data_model/src/smart_contract.rs::pub fn subject_id(&self)",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(in crate::smartcontracts::isi) fn create_contract_subject(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn precheck_account_bindings(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn ensure_not_rekeyed(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn ensure_account_id_is_not_retired_rekey_predecessor(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn is_fx_corridor_escrow_account(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub fn is_escrow(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn reopen_account(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn new_direct(address:",
    "crates/iroha_data_model/src/smart_contract.rs::pub fn direct(deployer:",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn activate_contract_instance_authorized(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn enable_registered_manifest_triggers(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn register_c10_manifest_triggers(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/registration_policy.rs::pub(super) fn ensure_admitted(",
    "crates/iroha_data_model/src/parameter/trigger_registration.rs::pub fn registrars(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn activation_manifest(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn verify_registered_contract_artifact_for_manifest<'a>(",
    "crates/iroha_core/src/smartcontracts/ivm.rs::pub(crate) fn validate_zk_trace_bound(",
    "crates/iroha_core/src/smartcontracts/code/registered_manifest.rs::pub(crate) fn agrees_with(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn contract_upgrade_added_scalars(",
    "crates/ivm_abi/src/upgrade.rs::pub fn validate_contract_upgrade<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::DeactivateContractInstance",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for SetContractAlias"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority, triggers_admitted]
  conservation := [supply,balances]
  invariant := [advances,no_replay,fresh_lifecycle]

end Iroha.Isi.Account.Deploy
