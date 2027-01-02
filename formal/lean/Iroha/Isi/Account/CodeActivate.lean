import Iroha.Isi.Account.CodeInstallTriggers

/-! Direct activation checks the retained owner's revision before artifact admission. Atomic
deployment uses the same activation body with its revision increment disabled. An enacted Parliament
proposal uses it too, and only then `enacted` holds. -/
namespace Iroha.Isi.Account.Activation

def coreWorld (w : World Context) : World Instance.State := ⟨w.ledger,w.authz,w.fam.core⟩

def cleaned (w : World Context) (addr : Nat) (p : Plan) : World Context :=
  match p.existing with
  | none => {w with fam := p.pinned}
  | some old =>
    let k := ⟨(p.pinned.core.addressSpace addr).getD 0,old⟩
    let t := Instance.removeTriggers ⟨w.ledger,w.authz,p.pinned.core⟩ k
    {w with authz := t.authz, fam := {p.pinned with core := t.fam}}

def activateAt (s : Context) (addr hash : Nat) (advance : Bool) (p : Plan) : Context :=
  let b := p.binding
  let life := {b.lifecycle with active := some hash, retained := some hash,
                                revision := b.lifecycle.revision + advance.toNat}
  let binding := Contract.write s.core.binding addr {b with lifecycle := life}
  let instances := Code.put binding.instances addr (some hash)
  let space := s.core.addressSpace addr
  let old := s.core.artifacts.instances
  let entries := (space,hash) :: (p.existing.elim old (fun h => old.erase (space,h)))
  let artifacts := {s.core.artifacts with instances := entries}
  let core := {s.core with binding := {binding with instances}, artifacts,
                           triggers := {s.core.triggers with instances}}
  {s with core, aliases := {s.aliases with instances},
          pending := Code.put s.pending addr (p.pending.map some), ordinal := p.ordinal}

def authorized (env : Environment) (who : AccountId) (addr hash : Nat) (advance enacted : Bool) :
    Prog Context Unit := do
  let w ← view
  let p ← Alias.readResult (plan w addr hash)
  if p.existing == some hash then setFam p.pinned else
    let c := cleaned w addr p
    let s ← Alias.readResult (install env c ⟨who,p.binding.subject,enacted⟩ addr p.admission)
    require (!advance || p.binding.lifecycle.revision < Code.u64Max) .arithmetic
    setFam (activateAt s addr hash advance p)
    setAuthz c.authz

def Changed (env : Environment) (who : AccountId) (addr hash : Nat) (advance enacted : Bool)
    (p : Plan) (w t : World Context) : Prop :=
  let c := cleaned w addr p
  ∃ s, install env c ⟨who,p.binding.subject,enacted⟩ addr p.admission = .ok s ∧
    (advance = true → p.binding.lifecycle.revision < Code.u64Max) ∧
    t = {w with fam := activateAt s addr hash advance p, authz := c.authz}

def Admitted (env : Environment) (who : AccountId) (addr hash : Nat) (advance enacted : Bool)
    (w t : World Context) : Prop :=
  ∃ p, plan w addr hash = .ok p ∧
    if p.existing == some hash then t = {w with fam := p.pinned}
    else Changed env who addr hash advance enacted p w t

theorem authorized_ok (env who addr hash adv enacted w t) :
    (authorized env who addr hash adv enacted).run w = .ok ((),t) ↔
      Admitted env who addr hash adv enacted w t := by
  simp only [authorized, Admitted, bind_ok_iff, view_ok_iff, Alias.readResult_ok,
    exists_and_left, exists_eq_left, and_assoc]
  apply exists_congr
  intro p
  apply and_congr_right
  intro _
  split
  · simp [eq_comm]
  · cases hi : install env (cleaned w addr p) ⟨who,p.binding.subject,enacted⟩ addr p.admission with
    | error e => simp [Changed,hi,Alias.readResult]
    | ok s =>
      by_cases hr : p.binding.lifecycle.revision < Code.u64Max <;>
        cases adv <;> simp [Changed,hi,hr,Alias.readResult,eq_comm]

theorem authorized_within (env who addr hash adv enacted) :
    (authorized env who addr hash adv enacted).Within {fam := true, authz := true} := by
  unfold authorized
  effects [Alias.readResult_within]

def directChecks (who : AccountId) (addr rev : Nat) (b : Contract.Binding) (w : World Context) :=
  Instance.bindingChecks (coreWorld w) addr rev b ++ [(b.lifecycle.owner == .account who,.unauthorized)]

def exec (env : Environment) (who : AccountId) (addr rev hash : Nat) : Prog Context Unit := do
  let w ← view
  let b ← expect (w.fam.core.binding.bindings addr) .notFound
  Code.checkAll (directChecks who addr rev b w)
  authorized env who addr hash true false

theorem ok_iff (env who addr rev hash w t) :
    (exec env who addr rev hash).run w = .ok ((),t) ↔
    ∃ b, w.fam.core.binding.bindings addr = some b ∧
         (directChecks who addr rev b w).all Prod.fst ∧ Admitted env who addr hash true false w t := by
  have hu (cs : Code.Checks) (u : Unit) (x y : World Context) :
      (Code.checkAll cs).run x = .ok (u,y) ↔ cs.all Prod.fst ∧ y = x := Code.checkAll_ok _ _ _
  isi_ok [exec,hu,authorized_ok]

theorem within (env who addr rev hash) :
    (exec env who addr rev hash).Within {fam := true,authz := true} := by
  unfold exec
  effects [Code.checkAll_within,authorized_within]

theorem owner_revision (env who addr rev hash w t) (h : (exec env who addr rev hash).run w = .ok ((),t)) :
    ∃ b, w.fam.core.binding.bindings addr = some b ∧ b.lifecycle.owner = .account who ∧
      b.lifecycle.revision = rev := by
  obtain ⟨b,hb,hg,_⟩ := (ok_iff ..).mp h
  simp [directChecks,Instance.bindingChecks] at hg
  exact ⟨b,hb,by grind,by grind⟩

theorem changed_lifecycle {env who addr hash adv enacted p w t}
    (h : Changed env who addr hash adv enacted p w t) :
    t.fam.core.binding.instances addr = some hash ∧ ∃ b,
    t.fam.core.binding.bindings addr = some b ∧ b.lifecycle.active = some hash ∧
    b.lifecycle.retained = some hash ∧ b.lifecycle.revision = p.binding.lifecycle.revision + adv.toNat := by
  obtain ⟨s,_,_,rfl⟩ := h
  simp [activateAt,Code.put,Contract.write]

theorem same_or_activated (env who addr rev hash w t) (h : (exec env who addr rev hash).run w = .ok ((),t)) :
    (∃ p, plan w addr hash = .ok p ∧ p.existing = some hash ∧ t.fam = p.pinned) ∨
    (t.fam.core.binding.instances addr = some hash ∧ ∃ b,
      t.fam.core.binding.bindings addr = some b ∧ b.lifecycle.active = some hash ∧
      b.lifecycle.retained = some hash) := by
  obtain ⟨_,_,_,p,hp,hs⟩ := (ok_iff ..).mp h
  split at hs
  · rename_i hex
    exact Or.inl ⟨p,hp,by simpa using hex,congrArg World.fam hs⟩
  · obtain ⟨ha,b,hb,hact,hret,_⟩ := changed_lifecycle hs
    exact Or.inr ⟨ha,b,hb,hact,hret⟩

/-- Planning an activation and removing the triggers of the previous version touch neither the list nor the
height. -/
theorem plan_triggers {w : World Context} {addr hash : Nat} {p : Plan} (h : plan w addr hash = .ok p) :
    p.pinned.core.triggers = w.fam.core.triggers := by
  have pin {r} (hs : pinSubject w addr = .ok r) : r.2.core.triggers = w.fam.core.triggers := by
    unfold pinSubject at hs
    simp only [Bind.bind,Except.bind,Pure.pure,Except.pure] at hs
    repeat' split at hs
    all_goals first | (cases hs; done) | (cases hs; rfl)
  unfold plan at h
  simp only [Bind.bind,Except.bind,Pure.pure,Except.pure] at h
  repeat' split at h
  all_goals first | (cases h; done) | (cases h; exact pin (by assumption))

theorem cleaned_list (w : World Context) (addr : Nat) (p : Plan) :
    (cleaned w addr p).fam.core.triggers.registrars = p.pinned.core.triggers.registrars ∧
    (cleaned w addr p).fam.core.triggers.consentContext = p.pinned.core.triggers.consentContext := by
  unfold cleaned
  split
  · exact ⟨rfl,rfl⟩
  · exact Instance.removeTriggers_list ..

/-- A new active version whose manifest declares triggers needs an activating account that the committed
list lets through, or an enacted Parliament proposal. Without manifest triggers the list is not asked. -/
theorem changed_admitted {env who addr hash adv enacted p w t} (planned : plan w addr hash = .ok p)
    (h : Changed env who addr hash adv enacted p w t)
    (declares : (cleaned w addr p).fam.core.descriptors p.admission.manifest.content ≠ []) :
    Registry.TriggerRegistration.admitted w.fam.core.triggers enacted who = true := by
  obtain ⟨s,hs,_⟩ := h
  have ok := install_admitted hs declares
  obtain ⟨l,c⟩ := cleaned_list w addr p
  simpa only [Registry.TriggerRegistration.admitted,l,c,plan_triggers planned] using ok

/-- The direct instruction is never enacted. If the activated manifest declares triggers, the committed
list must let the submitting account through, or the block is genesis. -/
theorem triggers_admitted (env who addr rev hash w t) (h : (exec env who addr rev hash).run w = .ok ((),t)) :
    ∃ p, plan w addr hash = .ok p ∧ (p.existing = some hash ∨
      (cleaned w addr p).fam.core.descriptors p.admission.manifest.content = [] ∨
      w.fam.core.triggers.consentContext.height = 1 ∨ w.fam.core.triggers.registrars = .absent ∨
      ∃ l, w.fam.core.triggers.registrars = .listed l ∧ who ∈ l) := by
  obtain ⟨_,_,_,p,hp,hs⟩ := (ok_iff ..).mp h
  refine ⟨p,hp,?_⟩
  split at hs
  · rename_i same; exact Or.inl (by simpa using same)
  · refine Or.inr ?_
    by_cases none_ : (cleaned w addr p).fam.core.descriptors p.admission.manifest.content = []
    · exact Or.inl none_
    · have ok := changed_admitted hp hs none_
      simp only [Registry.TriggerRegistration.admitted,Registry.TriggerPolicy.admitted_iff,beq_iff_eq,
        Bool.false_eq_true,false_or] at ok
      exact Or.inr ok

isi "iroha.instruction.v1::smart_contract_code::ActivateContractInstance" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::ActivateContractInstance",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn checked_contract_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn activate_contract_instance_authorized(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn contract_upgrade_added_scalars(",
    "crates/ivm_abi/src/upgrade.rs::pub fn validate_contract_upgrade<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn activation_manifest(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn verify_registered_contract_artifact_for_manifest<'a>(",
    "crates/iroha_core/src/smartcontracts/ivm.rs::pub(crate) fn validate_zk_trace_bound(",
    "crates/iroha_core/src/smartcontracts/code/registered_manifest.rs::pub(crate) fn agrees_with(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn c10_registration_binding<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn ensure_new_c10_registration(",
    "crates/iroha_core/src/runtime.rs::pub(crate) fn blocking_restriction(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_contract_subject_binding(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn fetch_contract_lifecycle_binding<",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn validate_for(&self, address: &ContractAddress)",
    "crates/iroha_data_model/src/smart_contract.rs::pub fn subject_id(&self)",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn enable_registered_manifest_triggers(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn register_c10_manifest_triggers(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/registration_policy.rs::pub(super) fn ensure_admitted(",
    "crates/iroha_data_model/src/parameter/trigger_registration.rs::pub fn registrars(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn remove_registered_manifest_triggers(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_c10_trigger(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_trigger_associated_permissions_for_ids(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn is_permission_trigger_associated_with_any(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn new_pending_contract_lifecycle(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn set_pending_contract_lifecycle("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [owner_revision, triggers_admitted]
  invariant := [same_or_activated]

end Iroha.Isi.Account.Activation
