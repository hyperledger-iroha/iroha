import Iroha.Isi.Registry.TriggerRegistrationBody
import Iroha.Isi.Registry.MetadataTrigger
import Iroha.Isi.Registry.TriggerCall
import Iroha.Isi.Registry.TriggerPolicy
import Std.Data.TreeMap

/-! Finite baseline stores and the separate C10 registry/candidate directory.
Row counts are computed from the actual typed tables, including disabled actions. -/
namespace Iroha.Isi.Registry.TriggerRegistration
open Metadata (put Guards)
abbrev Kind := Metadata.Trigger.Kind
abbrev Fields := Std.TreeMap String String

inductive Subject where
  | session | domain | account | definition | nft | rwa | trigger | bond
  deriving DecidableEq

inductive Unscoped where
  | peer | role | configuration | executor | proof | verifyingKey | runtimeUpgrade | soradns
  | sorafs | musubi | spaceDirectory | escrow | oracle | social | bridge | sccp | kagemusha | governance
  deriving DecidableEq

inductive DataFilter where
  | any | family (f : Unscoped)
  | subject (kind : Subject) (id : Option Nat)
  | asset (id : Option AssetKey) (definition source destination : Option Nat)
  deriving DecidableEq

inductive Key where
  | any | family (f : Unscoped) | subject (k : Subject) (id : Option Nat)
  | allAssets | asset (id : AssetKey) | definition (id : Nat) | source (a : Nat) | destination (a : Nat)
  deriving DecidableEq

def DataFilter.keys : DataFilter → List Key
  | .any => [.any]
  | .family f => [.family f]
  | .subject k i => [.subject k i]
  | .asset id d a b =>
    let ks := (id.map Key.asset).toList ++ (d.map Key.definition).toList ++
              (a.map Key.source).toList ++ (b.map Key.destination).toList
    if ks.isEmpty then [.allAssets] else ks

inductive Pipeline where
  | txApproved | txRejected | blockApproved | other
  deriving DecidableEq
inductive Filter where
  | data (f : DataFilter)
  | pipeline (p : Pipeline)
  | precommit | schedule (start : UInt64) (period : Option UInt64) | byCall
  deriving DecidableEq

def Filter.kind : Filter → Kind
  | .data _ => .data | .pipeline _ => .pipeline | .byCall => .byCall | _ => .time

def Filter.isSchedule : Filter → Bool | .schedule .. => true | _ => false

structure Action where
  id : Nat
  owner : AccountId
  repeats : Option UInt32
  metadata : Fields
  retryPolicy : Option Nat
  filter : Filter
  /-- Canonical filter including matcher fields unused at registration. -/
  filterEncoding : Nat
  body : Body

inductive Loaded where
  | instructions (f : Forest) | batch (f : Forest) | single (c : Call) | ivm (hash : Nat)
  deriving Inhabited

structure Row where
  owner : AccountId
  repeats : Option UInt32
  retryPolicy : Option Nat
  retryState : Option Nat
  filter : Filter
  filterEncoding : Nat
  metadata : Fields
  executable : Loaded
  inlineDigest : Option Nat

structure Codec where
  bool : String → Option Bool
  u64 : String → Option UInt64
  u32 : String → Option UInt32
  account : AccountId → String
  decodeAccount : String → Option AccountId
  blobHash : Nat → Nat
  codeHash : Nat → Nat
  inlineDigest : Loaded → Option Nat
  /-- Hash of tagged, canonical executable reference. None on canonical-encoding error. -/
  consentIdentity : Loaded → Option Nat
  terminalBytes : Option (Nat × Nat × Nat)

structure Consent where
  authority : AccountId
  executable : Nat
  expectation : DeferredCapture.Expectation

structure State where
  consentContext : DeferredCapture.Context
  createdMs : Nat
  depth : Nat
  metadataBound : Option UInt64
  cadence : UInt64
  cycleBound : UInt64
  output : OutputPolicy
  /-- The committed list of accounts that may register triggers. -/
  registrars : TriggerPolicy.Registrars
  ironwoodGroups : List (List (Nat × Bool))
  codec : Codec
  proposals : List Metadata.Trigger.Proposal
  instances : Nat → Option Nat
  /-- RWA, NFT, definition and domain owner fields; trigger owners are read from actual rows. -/
  domain : Nat → Option AccountId
  definition : Nat → Option AccountId
  nft : Nat → Option AccountId
  rwa : Nat → Option AccountId
  ids : Nat → Option Kind
  rows : Kind → Std.TreeMap Nat Row
  c10 : Nat → Option AccountId
  candidates : Std.TreeMap Nat Kind
  active : Kind → Nat → Bool
  postings : Key → Nat → Bool
  generation : UInt64
  generations : Nat → Option UInt64
  eligibility : Nat → Option UInt64
  blobs : Nat → Option (Nat × Nat × UInt64)
  consents : Nat → Option Consent
  permissions : Permissions.Tables

def owner (s : State) (k : Subject) (id : Nat) : Option AccountId :=
  match k with
  | .session => none
  | .account => some ⟨id⟩
  | .domain => s.domain id | .definition | .bond => s.definition id
  | .nft => s.nft id | .rwa => s.rwa id
  | .trigger => (s.c10 id).orElse (fun _ => (s.ids id).bind
      (fun kind => ((s.rows kind).get? id).map Row.owner))

def owns (s : State) (a : AccountId) : DataFilter → Bool
  | .any | .family _ => false
  | .subject k i => i.any (fun id => owner s k id == some a)
  | .asset id d src dst =>
    (id.isSome || d.isSome || src.isSome || dst.isSome) &&
      id.all (·.account == a) && d.all (fun i => s.definition i == some a) &&
      src.all (· == a.id) && dst.all (· == a.id)

def global (z : Authz) (who owner : AccountId) : Bool :=
  (z.direct who).contains ⟨"CanRegisterGlobalDataTrigger",[owner.id]⟩

def summary (w : World State) (a : AccountId) : Permissions.Summary :=
  TriggerCall.hydrated w.fam.permissions w.authz a

def authority (w : World State) (a owner : AccountId) : Bool :=
  w.fam.consentContext.height == 1 || a == owner || (summary w a).registerAuthorities.contains owner

/-- The admission check at the head of `registration_metadata`. -/
def admitted (s : State) (enacted : Bool) (a : AccountId) : Bool :=
  TriggerPolicy.admitted s.registrars (s.consentContext.height == 1) enacted a

def baselineCount (s : State) (kind : Kind) := (s.rows kind).size
def candidates (s : State) (kind : Kind) := s.candidates.toList.filter (fun item => item.2 == kind)
def total (s : State) (kind : Kind) := baselineCount s kind + (candidates s kind).length

def ownedData (s : State) (a : AccountId) :=
  ((s.rows .data).toList.filter (fun item => item.2.owner == a)).length

def combinedData (s : State) (a : AccountId) :=
  ownedData s a + ((candidates s .data).filter (fun p => s.c10 p.1 == some a)).length

def pinned (s : State) (call : Call) : Bool :=
  let binding := s.proposals.findSome? fun p => if p.enacted then
    p.payout.filter (fun b => b.contract == call.address || b.pool == call.address) else none
  binding.any (fun b => s.instances call.address == some call.expectedHash &&
    b.entry == call.entry && call.arguments.isNone)

def progress (s : State) (r : Action) : Option (Option UInt32) := do
  let some text := r.metadata.get? "native_progress_attempts" | return none
  let count ← s.codec.u32 text
  if 1 ≤ count && count ≤ 1024 then return some count else none

def metadata (s : State) (a : AccountId) (r : Action) : Fields := Id.run do
  let mut m := r.metadata.insert "__registered_block_height" (toString s.consentContext.height)
  m := m.insert "__registered_at_ms" (toString (min (2^64-1) s.createdMs))
  if let some (some n) := progress s r then m := m.insert "__native_progress_remaining" (toString n)
  if let .data f := r.filter then
    if owns s r.owner f then m := m.insert "__data_scope_authorization_v1" "0"
    else
      m := m.insert "__data_scope_authorization_v1" "1"
      m := m.insert "__data_scope_authorization_grantee_v1" (s.codec.account a)
  return m

def active (s : State) (r : Action) : Bool :=
  r.repeats != some 0 && match r.metadata.get? "__enabled" with
  | none => true
  | some json => (s.codec.bool json).getD ((s.codec.u64 json).any (· != 0))

def loaded (s : State) : Body → Option Loaded
  | .instructions f => some (.instructions f) | .batch f => some (.batch f)
  | .ivm p => some (.ivm (s.codec.blobHash p.bytes)) | .single c => some (.single c)
  | .proved _ => none

def prepare (s : State) (r : Action) : Option (Option Consent) := do
  let enabled ← DeferredCapture.enabled s.consentContext
  if !enabled then return none
  let ref ← loaded s r.body
  let identity ← s.codec.consentIdentity ref
  let exp ← DeferredCapture.prepare s.consentContext r.body.items.wires r.body.opaqueConsent
  return exp.map (fun e => ⟨r.owner, identity, e⟩)

end Iroha.Isi.Registry.TriggerRegistration
