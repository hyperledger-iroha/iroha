import Iroha.Isi.Asset.Checked
import Iroha.Isi.Registry.TriggerPolicy

/-! Typed native trigger tables and the persistent writes for repetition changes. The separate
lifecycle journal records consensus-visible execution output. Its finite work/output accounting,
original-source snapshots and deferred failure at transaction application are outside this
native-handler projection. Trigger events and metric increments are omitted. -/
namespace Iroha.Isi.Asset.Repetitions

inductive Kind where | data | pipeline | time | call deriving DecidableEq, BEq
inductive Timing where | exact | periodic | precommit deriving DecidableEq, BEq
inductive Flag where | missing | bool (v : Bool) | u64 (v : UInt64) | malformed
def Flag.enabled : Flag → Bool
  | .missing => true | .bool v => v | .u64 n => n != 0 | .malformed => false

structure Row where
  kind : Kind
  timing : Timing
  repeats : Option UInt32
  enabled : Flag
  authority : AccountId
  contractCall : Option (Nat × String)
  bytecode : Option Nat

def Row.mintable (r : Row) := r.kind != .time || r.timing != .exact
def Row.active (r : Row) := r.enabled.enabled && r.repeats != some 0

structure Binding where
  address : Nat
  pool : Nat
  treasury : AccountId
  entry : String

structure Proposal where
  enacted : Bool
  /-- Only ValidationFeePayoutLifecycle proposals carry this field. -/
  binding : Option Binding

structure State where
  height : Nat
  committedBlockHashes : List Nat
  /-- The committed list of accounts that may register triggers. -/
  registrars : Registry.TriggerPolicy.Registrars
  proposals : List Proposal
  c10 : Nat → Option Row
  ids : Nat → Option Kind
  typed : Kind × Nat → Option Row
  active : Kind × Nat → Bool
  c10Candidate : Nat → Option Nat
  dataIndex : Nat → Nat → Bool
  contractCount : Nat → Option Nat
  counter : Nat
  generation : Nat → Option Nat
  eligible : Nat → Option Nat
  c10Marked : Bool
  consentProfile : Option (Option Nat)
  consentClosure : Nat
  consent : Nat → Option Nat
  roleEpoch : RoleId → Perm → Option Nat
  cacheDirty : AccountId → Bool

def State.genesis (s : State) : Bool := s.height == 1 && s.committedBlockHashes.isEmpty

def triggerOwner (s : State) (id : Nat) : Option AccountId :=
  ((s.c10 id).orElse fun _ => (s.ids id).bind (fun kind => s.typed (kind,id))).map Row.authority

def modifyPermission (id : Nat) : Perm := ⟨"CanModifyTrigger",[id]⟩

/-- Admission by the initial executor of a boxed instruction, before native dispatch. -/
def admit (actor : AccountId) (id : Nat) : Prog State Unit := do
  let w ← view
  if !w.fam.genesis then
    let owner ← expect (triggerOwner w.fam id) .unauthorized
    if owner != actor then
      require (w.ledger.account actor) .notFound
      requirePerm actor (modifyPermission id)

def Authorized (w : World State) (actor : AccountId) (id : Nat) : Prop :=
  w.fam.genesis = true ∨ ∃ owner, triggerOwner w.fam id = some owner ∧
    (owner = actor ∨ w.ledger.account actor ∧ w.authz.holds actor (modifyPermission id))

theorem admit_ok (a id w v) {u : Unit} :
    (admit a id).run w = .ok (u,v) ↔ Authorized w a id ∧ v = w := by
  cases u
  cases hg : w.fam.genesis with
  | true => simp [admit,Authorized,hg]; exact eq_comm
  | false =>
    cases ho : triggerOwner w.fam id with
    | none => simp [admit,Authorized,hg,ho]
    | some owner =>
      by_cases eq : owner = a
      · simp [admit,Authorized,hg,ho,eq]; exact eq_comm
      · cases ha : w.ledger.account a <;> cases hp : w.authz.holds a (modifyPermission id) <;>
          simp [admit,Authorized,hg,ho,eq,ha,hp,run_requirePerm] <;> exact eq_comm

def pinned (s : State) (id : Nat) : Bool := Id.run do
  let some row := s.typed (.time,id) | return false
  let some (addr,ep) := row.contractCall | return false
  let b := s.proposals.findSome? fun p => if p.enacted then
      p.binding.filter (fun b => b.address == addr || b.pool == addr) else none
  return b.any (fun v => row.authority == v.treasury && ep == v.entry && row.enabled.enabled)

def associated (id : Nat) (p : Perm) : Bool := p.scope == [id] &&
  ["CanUnregisterTrigger","CanModifyTrigger","CanExecuteTrigger","CanModifyTriggerMetadata"].contains p.name

def cleanup (z : Authz) (id : Nat) : Authz :=
  {z with direct := fun a => (z.direct a).filter (fun p => !associated id p)
          rolePerms := fun r => (z.rolePerms r).map (·.filter (fun p => !associated id p))}

def onRemove (s : State) (z : Authz) (id : Nat) : State :=
  let grants := cleanup z id
  let affected (role : RoleId) := (z.rolePerms role).any (·.any (associated id))
  {s with
    generation := replace s.generation id none
    eligible := replace s.eligible id none
    consent := if s.consentProfile == some (some s.consentClosure) then replace s.consent id none else s.consent
    roleEpoch := fun r p => if affected r && !(grants.rolePerms r).any (·.contains p)
      then none else s.roleEpoch r p
    cacheDirty := fun a => s.cacheDirty a || (z.direct a).any (associated id) || (z.roles a).any affected}

def nextGeneration (s : State) (id : Nat) (before after : Row) : State :=
  if before.kind == .data && !before.active && after.active then
    {s with counter := s.counter + 1, eligible := replace s.eligible id (some (s.counter+1))}
  else s

def decreaseRef (s : State) (hash : Option Nat) : Nat → Option Nat :=
  match hash with
  | none => s.contractCount
  | some h =>
    replace s.contractCount h ((s.contractCount h).bind (fun n => if n ≤ 1 then none else some (n-1)))

def writeRow (s : State) (z : Authz) (id : Nat) (c10 : Bool) (r : Row) (n : UInt32)
    (deplete : Bool) : State := Id.run do
  let next := {r with repeats := some n}
  if c10 then
    let s := {s with c10Marked := true}
    if deplete then
      let s := {s with
        c10 := replace s.c10 id none
        c10Candidate := replace s.c10Candidate id none}
      return onRemove s z id
    return nextGeneration {s with c10 := replace s.c10 id (some next)} id r next
  let key := (r.kind,id)
  if deplete then
    let s := {s with
      ids := replace s.ids id none
      typed := replace s.typed key none
      active := replace s.active key false
      dataIndex := if r.kind == .data then (fun bucket => replace (s.dataIndex bucket) id false) else s.dataIndex
      contractCount := decreaseRef s r.bytecode}
    return onRemove s z id
  return nextGeneration {s with typed := replace s.typed key (some next), active := replace s.active key next.active} id r next

def select (s : State) (id : Nat) : Except Err (Bool × Row) := do
  check (!(pinned s id))
  if let some r := s.c10 id then return (true,r)
  let kind ← lookup (s.ids id)
  let row ← lookup (s.typed (kind,id))
  return (false,{row with kind})

theorem cleanup_no_associated (id : Nat) (z : Authz) (a : AccountId) (p : Perm)
    (belongs : associated id p) : (cleanup z id).holds a p = false := by
  simp [cleanup, Authz.holds, belongs]
  intro r _
  cases hr : z.rolePerms r <;> simp [belongs]

end Iroha.Isi.Asset.Repetitions
