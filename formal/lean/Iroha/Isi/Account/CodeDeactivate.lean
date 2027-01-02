import Iroha.Isi.Account.CodeBytes
import Iroha.Isi.Account.ContractBinding
import Iroha.Isi.Registry.TriggerRemoval
import Iroha.Isi.Registry.TriggerRegistrationState

/-! Direct instance deactivation. Trigger removal can revoke account and role permissions.
The lifecycle retains its code hash and pending hook through deactivation. Events, lifecycle
journals, and the trimmed reason are omitted from retained state. -/
namespace Iroha.Isi.Account.Instance

open Iroha.Isi.Registry

structure Descriptor where
  id : Nat
  entry : String
  callbackNamespace : Option String
  owner : Option AccountId
  metadata : TriggerRegistration.Fields
  repeats : Option UInt32
  /-- Missing on the TriggerCompleted filter, which cannot construct an action. -/
  filter : Option TriggerRegistration.Filter
  filterEncoding : Nat
  callFilterOwner : Option AccountId

structure State where
  binding : Contract.State
  artifacts : Code.State
  triggers : TriggerRegistration.State
  /-- The full C10 row includes filter, executable and metadata. -/
  c10Rows : Nat → Option TriggerRegistration.Row
  addressSpace : Nat → Option Nat
  /-- Trigger IDs in canonical manifest entrypoint/descriptor order. -/
  descriptors : Code.Content → List Descriptor

/-- Resolve the unique registered manifest family, including the exact C10 host binding. -/
def registered (s : Code.State) (k : Code.Artifact) : Option (Bool × Code.Manifest) :=
  match s.manifests k, s.c10Manifests k, s.c10Hosts k with
  | some m, none, none => some (false,m)
  | none, some m, some host => if host = s.runtime.c10HostId then some (true,m) else none
  | _,_,_ => none

/-- The manifest determines which physical owner to erase. Even an inconsistent duplicate
in the other family is not selected by this helper. -/
def pinned (s : State) (addr : Nat) : Bool :=
  s.triggers.proposals.any (fun p => p.enacted && p.payout.any (fun b => b.contract == addr || b.pool == addr))

def removeOne (c10 : Bool) (w : World State) (id : Nat) : World State := Id.run do
  let s := w.fam.triggers
  let dropped := {s with generations := Code.put s.generations id none,
                         eligibility := Code.put s.eligibility id none}
  let mut valid := false
  let mut out := s
  if c10 then
    if (s.c10 id).isSome then
      valid := true
      out := {dropped with c10 := Code.put s.c10 id none, candidates := s.candidates.erase id}
  else if let some k := s.ids id then
    valid := true
    let blobs := match ((s.rows k).get? id).map TriggerRegistration.Row.executable with
      | some (.ivm hash) => Code.put s.blobs hash ((s.blobs hash).bind fun (v,h,n) =>
          if n ≤ 1 then none else some (v,h,n-1))
      | _ => s.blobs
    out := {dropped with ids := Code.put s.ids id none, rows := Code.put s.rows k ((s.rows k).erase id),
                         active := Code.put s.active k (Code.put (s.active k) id false),
                         postings := if k = .data then fun key => Code.put (s.postings key) id false
                                     else s.postings, blobs := blobs}
  if !valid then return w
  let consent := DeferredCapture.enabled s.consentContext == some true
  let tables := {out with permissions := Trigger.cleanTables id w.authz s.permissions,
                          consents := if consent then Code.put s.consents id none else s.consents}
  let rows := if c10 then Code.put w.fam.c10Rows id none else w.fam.c10Rows
  return {w with authz := Trigger.cleaned id w.authz, fam := {w.fam with triggers := tables, c10Rows := rows}}

def removeTriggers (w : World State) (key : Code.Artifact) : World State :=
  match registered w.fam.artifacts key with
  | none => w
  | some (c10,m) => ((w.fam.descriptors m.content).map Descriptor.id).foldl (removeOne c10) w

/-- Removing manifest triggers touches neither the trigger registration list nor the height. -/
theorem removeOne_list (c10 : Bool) (w : World State) (id : Nat) :
    (removeOne c10 w id).fam.triggers.registrars = w.fam.triggers.registrars ∧
    (removeOne c10 w id).fam.triggers.consentContext = w.fam.triggers.consentContext := by
  simp only [removeOne,Id.run]
  repeat' split
  all_goals first | exact ⟨rfl,rfl⟩ | simp_all

theorem removeAll_list (c10 : Bool) (ids : List Nat) (w : World State) :
    (ids.foldl (removeOne c10) w).fam.triggers.registrars = w.fam.triggers.registrars ∧
    (ids.foldl (removeOne c10) w).fam.triggers.consentContext = w.fam.triggers.consentContext := by
  induction ids generalizing w with
  | nil => exact ⟨rfl,rfl⟩
  | cons id ids ih =>
    obtain ⟨l,c⟩ := removeOne_list c10 w id
    obtain ⟨l',c'⟩ := ih (removeOne c10 w id)
    exact ⟨l'.trans l,c'.trans c⟩

theorem removeTriggers_list (w : World State) (key : Code.Artifact) :
    (removeTriggers w key).fam.triggers.registrars = w.fam.triggers.registrars ∧
    (removeTriggers w key).fam.triggers.consentContext = w.fam.triggers.consentContext := by
  unfold removeTriggers
  split
  · exact ⟨rfl,rfl⟩
  · exact removeAll_list ..

def bindingChecks (w : World State) (addr rev : Nat) (b : Contract.Binding) : Code.Checks :=
  [(b.subject == w.fam.binding.subjectId addr, .policy), (b.lifecycle.valid, .policy),
   (w.ledger.account b.subject, .notFound), (b.lifecycle.active == w.fam.binding.instances addr, .policy),
   (b.lifecycle.revision == rev, .policy)]

namespace Deactivate

def guards (a : AccountId) (addr rev : Nat) (b : Contract.Binding) (w : World State) : Code.Checks :=
  bindingChecks w addr rev b ++
   [(b.lifecycle.owner == .account a, .unauthorized), (!pinned w.fam addr, .policy),
    ((w.fam.binding.instances addr).isSome, .notFound), (b.lifecycle.revision < Code.u64Max, .arithmetic),
    ((w.fam.addressSpace addr).isSome, .malformed)]

def after (addr : Nat) (b : Contract.Binding) (w : World State) : World State :=
  let life := {b.lifecycle with active := none, revision := b.lifecycle.revision + 1}
  let binding := Contract.write w.fam.binding addr {b with lifecycle := life}
  let key : Code.Artifact := ⟨(w.fam.addressSpace addr).getD 0, (w.fam.binding.instances addr).getD 0⟩
  let cleared := removeTriggers w key
  let artifacts := {w.fam.artifacts with instances := w.fam.artifacts.instances.erase (some key.space,key.hash)}
  let updated := {binding with instances := Code.put binding.instances addr none}
  let triggers := {cleared.fam.triggers with instances := updated.instances}
  {w with authz := cleared.authz, fam := {cleared.fam with artifacts := artifacts, binding := updated, triggers := triggers}}

def exec (a : AccountId) (addr rev : Nat) : Prog State Unit := do
  let w ← view
  let b ← expect (w.fam.binding.bindings addr) .notFound
  Code.checkAll (guards a addr rev b w)
  let out := after addr b w
  setFam out.fam
  setAuthz out.authz

theorem ok_iff (a addr rev w t) : (exec a addr rev).run w = .ok ((),t) ↔
    ∃ b, w.fam.binding.bindings addr = some b ∧ (guards a addr rev b w).all Prod.fst ∧
      t = after addr b w := by
  have unitCheck (cs : Code.Checks) (u : Unit) (x y : World State) :
      (Code.checkAll cs).run x = .ok (u,y) ↔ cs.all Prod.fst ∧ y = x := Code.checkAll_ok _ _ _
  isi_ok [exec, unitCheck]
  rfl

theorem within (a addr rev) : (exec a addr rev).Within {fam := true, authz := true} := by
  unfold exec
  effects [Code.checkAll_within]

theorem authority (a addr rev w t) (h : (exec a addr rev).run w = .ok ((),t)) :
    ∃ b, w.fam.binding.bindings addr = some b ∧ b.lifecycle.owner = .account a ∧
      b.lifecycle.revision = rev := by
  obtain ⟨b,hb,hg,_⟩ := (ok_iff ..).mp h
  simp [guards,bindingChecks] at hg
  exact ⟨b,hb,by grind,by grind⟩

theorem suspends (a addr rev w t) (h : (exec a addr rev).run w = .ok ((),t)) :
    t.fam.binding.instances addr = none ∧ ∃ old next,
      w.fam.binding.bindings addr = some old ∧ t.fam.binding.bindings addr = some next ∧
      next.lifecycle.retained = old.lifecycle.retained ∧ next.lifecycle.active = none ∧
      next.lifecycle.revision = old.lifecycle.revision + 1 := by
  obtain ⟨b,hb,_,rfl⟩ := (ok_iff ..).mp h
  let next : Contract.Binding := {b with lifecycle := {b.lifecycle with active := none, revision := b.lifecycle.revision + 1}}
  refine ⟨by simp [after,Code.put],b,next,hb,?_,rfl,rfl,rfl⟩
  simp [after,Contract.write,next]

isi "iroha.instruction.v1::smart_contract_code::DeactivateContractInstance" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::DeactivateContractInstance",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn checked_contract_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn deactivate_contract_instance_authorized(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn remove_registered_manifest_triggers(",
    "crates/iroha_core/src/smartcontracts/code/registered_manifest.rs::pub(crate) fn get(world:",
    "crates/iroha_core/src/validation_fee.rs::fn enacted_payout_binding_for_contract",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub fn remove(&mut self, id: &TriggerId)",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_c10_trigger(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_trigger_associated_permissions_for_ids(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn is_permission_trigger_associated_with_any(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn remove("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [suspends]

end Deactivate
end Iroha.Isi.Account.Instance
