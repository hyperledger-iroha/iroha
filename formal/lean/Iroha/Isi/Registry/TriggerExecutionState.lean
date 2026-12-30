import Iroha.Isi.Registry.TriggerRegistrationState

/-! State projections used by the manual callback and by its depth-first traversal. Event
payloads retain their normalized matching fields. An event filter is represented by its
boolean expression over equality/absence of fields and tags; translation of each data-model
event variant into this representation is a separate refinement boundary. -/
namespace Iroha.Isi.Registry.TriggerExecution
open TriggerRegistration (Row Loaded)
open Metadata (put)
abbrev Kind := TriggerRegistration.Kind
abbrev Key := TriggerRegistration.Key

inductive Test where
  | yes | no | field (key : Nat) (v : Option Nat) | both (a b : Test) | either (a b : Test)

structure Event where
  bytes : Nat
  fields : Nat → Option Nat
  /-- Exact distinct keys emitted for this event by data_event_index_keys. -/
  keys : List Key

def Test.matches (e : Event) : Test → Bool
  | .yes => true | .no => false | .field k v => e.fields k == v
  | .both a b => a.matches e && b.matches e
  | .either a b => a.matches e || b.matches e

structure FilterDetail where
  id : Option Nat
  authority : Option AccountId
  predicate : Test

inductive Published where
  | called (id : Nat) (authority : AccountId) (args : String)
  | deleted (id : Nat)

structure State where
  reg : TriggerRegistration.State
  /-- Payload under the owner/presence projection reg.c10. -/
  c10Payload : Nat → Row
  c10Proved : Nat → Bool
  committedHashes : List Nat
  payloadLimit : Option UInt64
  detail : Nat → FilterDetail
  postings : Key → List Nat
  pending : List Event
  published : List Published
  /-- Canonical encoding and normalized event fields for TriggerEvent::Deleted. -/
  deletedBytes : Nat → Nat
  deletedFields : Nat → Nat → Option Nat
  txGas : UInt64
  previousGas : UInt64
  blockLimit : UInt64
  firings : Nat
  maxDepth : UInt8
  markedC10 : Bool
  lifecycleJournal : Bool
  lifecycleSealed : Bool
  /-- CurrentBindings is disjoint from a captured consent in reg.consents. -/
  currentConsents : Nat → Option (AccountId × Nat)

def c10 (s : State) (id : Nat) : Option Row :=
  (s.reg.c10 id).map (fun a => {s.c10Payload id with owner := a})

def row (s : State) (kind : Kind) (id : Nat) : Option Row :=
  match c10 s id with
  | some r => if r.filter.kind == kind then some r else none
  | none => (s.reg.rows kind).get? id

def directory (s : State) (id : Nat) : Option Row :=
  (c10 s id).orElse (fun _ => (s.reg.ids id).bind (fun k => (s.reg.rows k).get? id))

def enabled (s : State) (r : Row) : Bool :=
  match r.metadata.get? "__enabled" with
  | none => true
  | some json => (s.reg.codec.bool json).getD ((s.reg.codec.u64 json).any (· != 0))

def trKind : Kind → Trigger.Kind
  | .data => .data | .time => .time | .pipeline => .pipeline | .byCall => .byCall
def regKind : Trigger.Kind → Kind
  | .data => .data | .time => .time | .pipeline => .pipeline | .byCall => .byCall

def gateAction (s : State) (r : Row) : Trigger.Action :=
  ⟨r.owner, .instructions 0, .boolean (enabled s r), trKind r.filter.kind, r.filterEncoding⟩

/-- Only the columns used by the checked TriggerCall gate are projected. The gate reads the
action detail exclusively at the loaded by-call row. The other payloads never reach it. -/
def gateWorld (w : World State) (id : Nat) : World TriggerCall.State :=
  let s := w.fam
  let t : Trigger.State :=
    { height := s.reg.consentContext.height, committedHashes := s.committedHashes, proposals := []
      ids := fun i => (s.reg.ids i).map trKind
      rows := fun k i => ((s.reg.rows (regKind k)).get? i).map (gateAction s)
      active := fun _ _ => false, postings := fun _ => none, contracts := fun _ => none
      c10 := fun i => (c10 s i).map (gateAction s)
      candidates := fun _ => none, generation := s.reg.generations, eligibility := s.reg.eligibility
      c10Execution := s.markedC10, serviceProfile := none, consentClosure := 0
      consents := fun _ => none, permissions := s.reg.permissions }
  let detail := fun (p : Nat) =>
    let d := s.detail p
    (⟨d.id,d.authority, (row s .byCall id).bind (·.repeats), s.c10Proved id⟩ : TriggerCall.Detail)
  ⟨w.ledger,w.authz,⟨t,detail,s.payloadLimit⟩⟩

def admitted (w : World State) (a : AccountId) (id : Nat) : State :=
  let g := (TriggerCall.beforeBody a id (gateWorld w id)).triggers
  {w.fam with reg := {w.fam.reg with permissions := g.permissions}, markedC10 := g.c10Execution}

def generation (s : State) (id : Nat) : UInt64 := (s.reg.generations id).getD 0

def dataMatches (s : State) (r : Row) (ev : Event) : Bool :=
  r.filter.kind == .data && enabled s r && r.repeats != some 0 && (s.detail r.filterEncoding).predicate.matches ev

def authorized (w : World State) (r : Row) : Bool := Id.run do
  let .data filter := r.filter | return false
  let grantee := r.metadata.get? "__data_scope_authorization_grantee_v1"
  match (r.metadata.get? "__data_scope_authorization_v1").bind w.fam.reg.codec.u64 with
  | some 0 => return grantee.isNone && TriggerRegistration.owns w.fam.reg r.owner filter
  | some 1 => return (grantee.bind w.fam.reg.codec.decodeAccount).any (fun a =>
      TriggerRegistration.global w.authz a r.owner)
  | _ => return false

def compatible (ctx : DeferredCapture.Context) : Bool :=
  let hosts := fun (s : DeferredCapture.Selection) =>
    s.active.filter (fun id => DeferredCapture.typed ctx.published id .host)
  let c := ctx.canonical
  let e := ctx.executing
  c.kernel == e.kernel && c.commitment == e.commitment && c.services == e.services &&
    c.binds == e.binds && hosts c == hosts e

/-- Actual consenting owner/body identity and both selections immediately before firing. -/
def expectation (s : State) (id : Nat) (r : Row) : Option (Option DeferredCapture.Expectation) := do
  let ctx := s.reg.consentContext
  let selected ← DeferredCapture.enabled ctx
  if !selected then return none
  let digest ← s.reg.codec.consentIdentity r.executable
  if let some cap := s.reg.consents id then
    if cap.authority == r.owner && cap.executable == digest &&
        DeferredCapture.checkAt cap.expectation ctx.canonical ctx.height &&
        DeferredCapture.checkAt cap.expectation ctx.executing ctx.height then return some cap.expectation
    else none
  else
    if s.currentConsents id == some (r.owner,digest) && compatible ctx then return none else none

def ready (s : State) (id : Nat) : Bool :=
  DeferredCapture.enabled s.reg.consentContext == some false ||
    (directory s id).any (fun r => (!(s.reg.c10 id).isSome || !s.c10Proved id) && (expectation s id r).isSome)

def gasLimit (s : State) : Nat := if s.blockLimit == 0 then 50000000 else s.blockLimit.toNat
def charge (s : State) (amount : Nat) : Except Err State :=
  if amount == 0 then .ok s
  else if s.previousGas.toNat + s.txGas.toNat + amount ≤ gasLimit s then
    .ok {s with txGas := UInt64.ofNat (s.txGas.toNat + amount)}
  else .error .policy

end Iroha.Isi.Registry.TriggerExecution
