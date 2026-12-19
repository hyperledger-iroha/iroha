import Iroha.Isi.Account.CodeCallbacks

/-! Nested baseline and C10 manifest-trigger installation. The two instructions share the ordinary
registration checks and deferred-consent capture. The derived contract subject is additionally
preauthorized exactly when it is the actual action owner and exists. -/
namespace Iroha.Isi.Account.Activation
open Alias (Check check)
open Iroha.Isi.Registry
open TriggerRegistration (Action)

def testAll : Code.Checks → Check Unit
  | [] => .ok ()
  | (ok,err)::xs => if ok then testAll xs else .error err

theorem testAll_iff (cs : Code.Checks) : testAll cs = .ok () ↔ cs.all Prod.fst := by
  induction cs with
  | nil => simp [testAll]
  | cons g gs ih => obtain ⟨b,e⟩ := g; cases b <;> simp [testAll,ih]

def installChecks (w : World TriggerRegistration.State) (who subject : AccountId) (c10 : Bool)
    (r : Action) : Code.Checks :=
  let s := w.fam
  let authorized := r.owner == subject
  -- Every prepared manifest action is a ContractCall with no fixed arguments, contains no
  -- instruction wires, and cannot require Ironwood or embed an outbound SCCP instruction.
  TriggerRegistration.outputGuards s r ++ [(r.repeats != some 0,.policy)] ++
    r.body.policy r.metadata.toList s.cycleBound ++ TriggerRegistration.scopeGuards w who r ++
    [(!authorized || w.ledger.account r.owner,.notFound),
     (authorized || TriggerRegistration.authority w who r.owner,.unauthorized)] ++
    TriggerRegistration.actionGuards s r ++
    if c10 then
      [((s.ids r.id).isNone && (s.c10 r.id).isNone,.alreadyExists),
       ((TriggerRegistration.prepare s r).isSome,.policy), (s.generation.toNat < Code.u64Max,.arithmetic)]
    else
      [((s.c10 r.id).isNone,.alreadyExists), ((TriggerRegistration.prepare s r).isSome,.policy)] ++
        TriggerRegistration.storeGuards s who r

def insertC10 (s : Instance.State) (z : Authz) (l : Ledger) (who : AccountId)
    (r : Action) : Instance.State :=
  let t := s.triggers
  let next := t.generation+1
  let k := r.filter.kind
  let ref := (TriggerRegistration.loaded t r.body).getD default
  let row : TriggerRegistration.Row := ⟨r.owner,r.repeats,r.retryPolicy,none,r.filter,r.filterEncoding,
    TriggerRegistration.metadata t who r,ref,none⟩
  let permissions := if t.consentContext.height == 1 then t.permissions else
    {t.permissions with cache := Code.put t.permissions.cache who (some (TriggerRegistration.summary ⟨l,z,t⟩ who))}
  let triggers := {t with
    c10 := Code.put t.c10 r.id (some r.owner)
    candidates := if k == .byCall then t.candidates else t.candidates.insert r.id k
    generation := next
    generations := Code.put t.generations r.id (some next)
    consents := match (TriggerRegistration.prepare t r).join with
      | none => t.consents
      | some record => Code.put t.consents r.id (some record)
    permissions := permissions }
  {s with triggers, c10Rows := Code.put s.c10Rows r.id (some row)}

def installOne (e : Environment) (l : Ledger) (z : Authz) (who subject : AccountId)
    (addr hash : Nat) (m : Admission) (s : Context) (d : Descriptor) : Check Context := do
  let r ← action e ⟨l,z,s⟩ addr hash m.bytes subject d
  let t : World TriggerRegistration.State := ⟨l,z,s.core.triggers⟩
  testAll (installChecks t who subject m.c10 r)
  let out := if m.c10 then insertC10 s.core z l who r else
    {s.core with triggers := TriggerRegistration.after t who r}
  return {s with core := out}

def install (env : Environment) (w : World Context) (who subject : AccountId) (addr : Nat)
    (m : Admission) : Check Context := do
  let list := w.fam.core.descriptors m.manifest.content
  if list.isEmpty then return w.fam
  if m.c10 then
    check (w.fam.core.artifacts.runtime.newC10Registration Code.triggerWire
      w.fam.core.triggers.consentContext.height) .closed
  let actual ← Alias.need m.manifest.content.codeHash .malformed
  list.foldlM (installOne env w.ledger w.authz who subject addr actual m) w.fam

end Iroha.Isi.Account.Activation
