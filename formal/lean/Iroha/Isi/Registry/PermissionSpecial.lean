import Iroha.Isi.Account.ContractBinding
import Iroha.Isi.Registry.LifecycleNamespace
import Iroha.Isi.Registry.MetadataTrigger

/-! The retained instance catalog and permission-specific data space read dispatch. We distinguish
baseline and C10 manifests and reject a partial/conflicting profile. Manifest selectors and
declarations have canonical numeric identities. Only ABI spelling, address derivation and content
digests are supplied by codecs. -/

namespace Iroha.Isi.Registry.Permissions
open Iroha.Isi.Registry.LifecycleNamespace (Directory someE ensureE)

inductive Mutation where
  | grant | revoke | register | unregister
  deriving DecidableEq

def exchange (give : Bool) : Mutation := if give then .grant else .revoke

structure Request where
  mode : Mutation
  destination : Option AccountId := none

inductive EntryPolicy where
  | lifecycle | named (id : Nat) | other (id : Nat)
  deriving DecidableEq

structure Entry where
  name : String
  kotoage : Bool
  policy : EntryPolicy

structure Payout where
  triggerBinding : Metadata.Trigger.Payout
  wrapperHash : Nat
  poolHash : Nat

structure Manifest where
  /-- Declaration name and whether its scope is Instance. -/
  declarations : List (Nat × Bool)
  entries : List Entry

structure Special where
  directory : Directory
  triggerTables : Metadata.Trigger.State
  /-- Governance proposal rows in key order. Only enacted payout lifecycle rows have payloads. -/
  payoutProposals : List (Bool × Option Payout)
  /-- Immutable committed artifact read scope. Absence includes a failed canonical scope decode. -/
  root : Option Scope
  /-- Norito payload and canonical re-encoding of an instance permission. -/
  encodeInstancePermission : Nat → Nat → Perm
  contracts : Iroha.Isi.Account.Contract.State
  addressSpace : Nat → Option Nat
  /-- Baseline and C10 manifest tables and their optional C10 profile binding. -/
  baseline : Nat × Nat → Option Manifest
  c10 : Nat × Nat → Option Manifest
  profile : Nat × Nat → Option Nat
  c10Profile : Nat
  text : Nat → String
  /-- Typed Norito decodes used even when deleting a role containing malformed old tokens. -/
  contractPayload : Perm → Option (Nat × Nat)
  codeManagerPayload : Perm → Bool
  /-- Exact round trip of the data space read payload. -/
  readPayload : Perm → Option Nat
  active : List Nat
  restrictions : List Nat
  contentDefinition : Nat
  /-- Definition ID of the single-service SoraCloud operation permission. -/
  serviceDefinition : Nat
  /-- A contract runtime context is present. Every role mutation is forbidden from it. -/
  contractContext : Option (Nat × AccountId)
  subjectAddresses : AccountId → Option Nat
  /-- Instruction bindings and release catalog's implementation-to-native-module table. -/
  binding : Mutation → Option Nat
  nativeModule : Nat → Option String

def Special.restricted (s : Special) (mode : Mutation) : Bool :=
  ((s.binding mode).bind s.nativeModule) == some "iroha.dataspace.restricted_read_delegation.v1"

def Special.contentSelected (s : Special) := s.active.contains s.contentDefinition

def Special.serviceScoped (s : Special) (p : Perm) : Bool :=
  p.name == "CanManageSoracloudService" && s.active.contains s.serviceDefinition

def Special.catalog (s : Special) (k : Nat × Nat) : Option Manifest :=
  match s.baseline k, s.c10 k, s.profile k with
  | some m, none, none => some m
  | none, some m, some id => if id == s.c10Profile then some m else none
  | _,_,_ => none

/-- The executor wraps failed retained-binding and declaration-catalog lookups, and typed
contract grant decoding, in ValidationFail::NotPermitted. -/
def Special.retained (s : Special) (l : Ledger) (addr : Nat) :
    Except Err (Manifest × Iroha.Isi.Account.Contract.Owner) := do
  let b ← someE (s.contracts.bindings addr) .unauthorized
  ensureE (b.subject == s.contracts.subjectId addr && b.lifecycle.valid) .unauthorized
  ensureE (l.account b.subject) .unauthorized
  ensureE (b.lifecycle.active == s.contracts.instances addr) .unauthorized
  let hash ← someE b.lifecycle.retained .unauthorized
  let space ← someE (s.addressSpace addr) .unauthorized
  let m ← someE (s.catalog (space, hash)) .unauthorized
  return (m, b.lifecycle.owner)

def contractAuthority (s : Special) (l : Ledger) (z : Authz) (genesis : Bool)
    (a : AccountId) (p : Perm) : Except Err Bool := do
  let (addr,key) ← someE (s.contractPayload p) .unauthorized
  if p.name == "CanInvokeContractEntrypoint" then
    let name := s.text key
    ensureE (["hajimari","始まり","kaizen","改善"].contains name) .unauthorized
    let (m,owner) ← s.retained l addr
    ensureE ((m.entries.find? (·.name == name)).any (·.policy == .lifecycle)) .unauthorized
    if genesis then return true
    ensureE (l.account a) .notFound
    return z.holds a p || z.holds a ⟨"CanManageSmartContractCode", []⟩ || owner == .account a
  let (m,owner) ← s.retained l addr
  ensureE (m.declarations.contains (key,true)) .unauthorized
  ensureE (l.account a) .notFound
  return z.holds a p || owner == .account a

def restrictedOwner (s : Special) (a : AccountId) (p : Perm) : Except Err Bool := do
  let id ← someE (s.readPayload p) .malformed
  return (← LifecycleNamespace.owner s.directory id) == some a

def Special.triggerState (s : Special) : Metadata.Trigger.State :=
  {s.triggerTables with proposals := s.payoutProposals.map (fun (enacted,p) => ⟨enacted,p.map Payout.triggerBinding⟩)}

def Special.triggerOwner (s : Special) (id : Nat) : Option AccountId :=
  (Metadata.Trigger.target s.triggerState id).map (fun x => x.2.owner)

def Special.scopeMatches (s : Special) (ds : Nat) : Bool :=
  s.root.any fun scope => match scope with | .global => true | .dataspace id => id.id == ds

def Special.liveSubject (s : Special) (l : Ledger) (addr : Nat) (subject : AccountId) : Bool :=
  (s.contracts.instances addr).any fun hash =>
    (s.addressSpace addr).any s.scopeMatches && (s.contracts.bindings addr).any (fun b =>
      b.subject == s.contracts.subjectId addr && b.lifecycle.valid && b.lifecycle.active == some hash &&
      l.account b.subject && b.subject == subject && s.subjectAddresses subject == some addr)

def Special.contractMutation (s : Special) (l : Ledger) (caller : AccountId) (p : Perm) : Bool := Id.run do
  let some (addr,subject) := s.contractContext | return true
  if caller != subject || s.contracts.subjectId addr != subject then return false
  if p.name == "CanUseContractPermission" then return (s.contractPayload p).any (·.1 == addr)
  if p.name == "CanTransferAsset" then
    return p.scope.head? == some subject.id && s.liveSubject l addr subject
  if ["CanModifyTriggerMetadata","CanExecuteTrigger"].contains p.name then
    return s.liveSubject l addr subject && (p.scope.head?.bind s.triggerOwner) == some subject
  return false

def dedicatedPermission (m : Manifest) (selector : String) : Option Nat := do
  let [entry] := m.entries.filter (·.name == selector) | none
  if !entry.kotoage then none else
    let .named name := entry.policy | none
    let [(_,isInstance)] := m.declarations.filter (·.1 == name) | none
    if isInstance && (m.entries.filter (·.policy == entry.policy)).length == 1 then some name else none

def Special.payoutOwner (s : Special) (p : Perm) : Except Err (Option AccountId) := do
  let (addr,_) ← someE (s.contractPayload p) .malformed
  for (enacted,maybePayout) in s.payoutProposals do
    if enacted then
      if let some payout := maybePayout then
        let b := payout.triggerBinding
        let selected := if addr == b.contract then some (payout.wrapperHash,b.entry)
          else if addr == b.pool then some (payout.poolHash,"swap_exact_in_quote_public") else none
        if let some (hash,name) := selected then
          let ds ← someE (s.addressSpace addr) .policy
          ensureE (s.scopeMatches ds) .policy
          let m ← someE (s.baseline (ds,hash)) .policy
          let permission ← someE (dedicatedPermission m name) .policy
          if s.encodeInstancePermission addr permission == p then return some b.treasury
  return none

end Iroha.Isi.Registry.Permissions
