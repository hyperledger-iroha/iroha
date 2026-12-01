import Iroha.Isi.SorafsMarket.Common

/-!
# SoraFS replication orders: records and stored-record validation

`validate_stored_replication_order`, `validate_stored_pin_approval_history` and
`validate_stored_automatic_replication_order` over decoded records. Syntax of identifiers, CIDs,
chunker handles, SLA text and metadata is one opaque Boolean on the canonical order payload.
-/

namespace Iroha.Isi.SorafsMarket.Replication

/-- `ProviderIngestCompletionSignerPolicyV1`. -/
structure Signer where
  id : Nat
  revision : Nat
  predecessor : Option Nat
  digest : Nat
  deriving DecidableEq, Repr

def Signer.valid (p : Signer) : Bool :=
  p.id != 0 && p.digest != 0 &&
  (match p.predecessor with
   | none => p.revision == 1
   | some d => decide (2 ≤ p.revision) && d != 0)

/-- `ProviderIngestCompletionAuthorityV1`. -/
structure Auth where
  owner : AccountId
  signer : AccountId
  policy : Signer
  deriving DecidableEq, Repr

structure Assign where
  provider : Nat
  slice : Nat
  lane : Option (List UInt8)
  deriving DecidableEq

/-- `ReplicationOrderV1`. -/
structure Order where
  id : Nat
  manifest : Nat
  cid : Nat
  profile : Nat
  target : Nat
  assigns : List Assign
  issued : Nat
  deadline : Nat
  ingestSecs : Nat
  availability : Nat
  porSuccess : Nat
  metadata : List (List UInt8 × List UInt8)
  deriving DecidableEq

/-- Strictly increasing provider identifiers. -/
def sortedAssigns : List Assign → Bool
  | a :: b :: t => decide (a.provider < b.provider) && sortedAssigns (b :: t)
  | _ => true

/-- `ReplicationOrderV1::validate`; `syntaxOk` covers the CID, profile, lane and metadata text. -/
def Order.valid (syntaxOk : Order → Bool) (o : Order) : Bool :=
  o.id != 0 && o.manifest != 0 && syntaxOk o && o.target != 0 && !o.assigns.isEmpty &&
  decide (o.target ≤ o.assigns.length) && decide (o.issued < o.deadline) &&
  o.assigns.all (fun a => a.provider != 0 && a.slice != 0) && sortedAssigns o.assigns &&
  decide (o.assigns.length ≤ 1024) && o.ingestSecs != 0 &&
  decide (o.ingestSecs ≤ o.deadline - o.issued) &&
  decide (1 ≤ o.availability ∧ o.availability ≤ 100000 ∧ 1 ≤ o.porSuccess ∧ o.porSuccess ≤ 100000)

structure Anchor where
  height : Nat
  hash : Nat
  deriving DecidableEq, Repr

def Anchor.valid (a : Anchor) : Bool := a.height != 0 && a.hash != 0

/-- `ReplicationOrderCompletionRecord`. -/
structure Completion where
  provider : Nat
  by_ : AccountId
  epoch : Nat
  revision : Nat
  auth : Auth
  anchor : Anchor
  deriving DecidableEq, Repr

inductive Status where
  | pending | completed (e : Nat) | expired (e : Nat) | cancelled (e : Nat)
  deriving DecidableEq, Repr

structure Rec where
  id : Nat
  manifest : Nat
  cid : Nat
  musubi : Option Nat
  by_ : AccountId
  issued : Nat
  deadline : Nat
  order : Order
  revision : Nat
  done : List Completion
  status : Status
  deriving DecidableEq

/-- One retained completion against the order it belongs to. -/
def Completion.ok (r : Rec) (c : Completion) : Bool :=
  r.order.assigns.any (·.provider == c.provider) &&
  decide (r.issued ≤ c.epoch ∧ c.epoch ≤ r.deadline) && c.revision == r.revision &&
  c.auth.policy.valid && c.auth.signer == c.by_ && c.anchor.valid

def ascending : List Completion → Bool
  | a :: b :: t => decide (a.epoch ≤ b.epoch) && ascending (b :: t)
  | _ => true

def Rec.lifecycle (r : Rec) : Bool :=
  match r.status with
  | .pending => decide (r.done.length < r.order.target)
  | .expired e => decide (r.deadline < e) && decide (r.done.length < r.order.target)
  | .cancelled e => decide (r.issued ≤ e ∧ e ≤ r.deadline) && decide (r.done.length < r.order.target)
  | .completed e => r.done.length == r.order.target && (r.done.getLast?.map (·.epoch)) == some e

/-- `validate_stored_replication_order`. -/
def Rec.valid (syntaxOk : Order → Bool) (r : Rec) : Bool :=
  r.order.valid syntaxOk && r.order.id == r.id && r.order.manifest == r.manifest &&
  r.order.cid == r.cid && r.order.issued == r.issued && r.order.deadline == r.deadline &&
  r.revision != 0 && r.musubi != some 0 && decide (r.done.length ≤ r.order.target) &&
  r.done.all (Completion.ok r) && decide (r.done.map (·.provider)).Nodup && ascending r.done &&
  r.lifecycle

inductive PinStatus where
  | pending | approved (e : Nat) | retired (e : Nat)
  deriving DecidableEq, Repr

/-- `PinManifestRecord`, the fields replication reads. -/
structure Pin where
  digest : Nat
  cid : Nat
  profile : Nat
  chunkDigest : Nat
  porRoot : Nat
  length : Nat
  minReplicas : Nat
  retention : Nat
  submitted : Nat
  approved : Option Nat
  envelope : Option Nat
  retirement : Option Nat
  status : PinStatus
  deriving DecidableEq, Repr

def Pin.active (p : Pin) : Bool := match p.status with | .approved _ => true | _ => false

/-- `validate_stored_pin_approval_history`. -/
def Pin.history (p : Pin) : Bool :=
  match p.status with
  | .pending => p.approved.isNone && p.envelope.isNone && p.retirement.isNone
  | .approved e => p.approved == some e && decide (p.submitted ≤ e ∧ e < p.retention) &&
    p.retirement.isNone
  | .retired e => decide (p.submitted ≤ e) &&
    p.approved.all (fun a => decide (p.submitted ≤ a ∧ a ≤ e ∧ a < p.retention)) &&
    (p.approved.isSome || p.envelope.isNone)

/-- Musubi archive commitment fields compared with the pin. -/
structure Archive where
  id : Nat
  valid : Bool
  cid : Nat
  profile : Nat
  chunkDigest : Nat
  porRoot : Nat
  length : Nat
  deriving DecidableEq, Repr

/-- `MusubiReplicationOrderLocationReferenceV1`. -/
structure MusubiRef where
  archive : Nat
  location : Option Nat
  deriving DecidableEq, Repr

structure State where
  /-- Syntax of the canonical order payload. -/
  syntaxOk : Order → Bool
  /-- `ReplicationOrderId::is_auto`. -/
  isAuto : Nat → Bool
  /-- `derive_sorafs_auto_replication_order_id_v1`. -/
  autoId : Nat → Nat
  /-- `automatic_replication_slice_gib`. -/
  autoSlice : Nat → Option Nat
  owners : Table Nat AccountId
  auths : Table Nat Auth
  pins : Table Nat Pin
  orders : Table Nat Rec
  archives : Table Nat Archive
  byOrder : Table Nat MusubiRef
  /-- The Musubi location and archive projections, owned by the Musubi family. -/
  musubi : Nat

/-- The Musubi family's lifecycle helpers over this state. -/
structure Musubi where
  /-- `ensure_locations_may_be_invalidated`. -/
  mayInvalidate : State → Nat → Bool
  /-- `refresh_musubi_locations`: the refreshed projections, or a refusal. -/
  refresh : State → Nat → Option Nat

/-- Committed block hashes by one-based height. -/
structure Ctx extends Block where
  hash : Nat → Option Nat

def issues : Perm := unit "CanIssueSorafsReplicationOrder"
def completes (pid : Nat) : Perm := ⟨"CanCompleteSorafsReplicationOrder", [pid]⟩

/-- Every assigned provider has a registered owner and a valid authority bound to that owner. -/
def State.assignable (s : State) (as : List Assign) : Bool :=
  as.all (fun a => match s.owners.get a.provider, s.auths.get a.provider with
    | some o, some c => c.policy.valid && c.owner == o
    | _, _ => false)

/-- Registry-issued automatic order invariants. -/
def State.autoOk (s : State) (p : Pin) (r : Rec) : Bool :=
  r.valid s.syntaxOk && p.history && s.isAuto r.id && r.id == s.autoId p.digest &&
  r.manifest == p.digest && r.cid == p.cid && r.musubi.isNone && r.revision == 1 &&
  p.approved == some r.issued &&
  (match p.status, r.status with
    | .approved _, .cancelled _ => false
    | .pending, _ => false
    | .retired _, .pending => false
    | .retired e, .cancelled c => e == c
    | .retired e, .completed c => decide (c ≤ e ∧ p.retention ≤ e)
    | .retired e, .expired x => decide (x ≤ e)
    | _, _ => true) &&
  r.deadline == r.issued + 86400 && decide (r.deadline ≤ u64Max) && decide (r.deadline < p.retention) &&
  r.order.profile == p.profile && r.order.target == p.minReplicas &&
  r.order.assigns.length == p.minReplicas &&
  r.order.assigns.all (fun a => some a.slice == s.autoSlice p.length && a.lane.isNone) &&
  r.order.ingestSecs == 86400 && r.order.availability == 99500 && r.order.porSuccess == 98000 &&
  r.order.metadata.isEmpty

end Iroha.Isi.SorafsMarket.Replication
