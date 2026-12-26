import Iroha.Isi.SorafsPin.Pricing

/-!
# SoraFS pin registry: tables

Pins, aliases, replication orders, provider capacity rows read by automatic placement, and the pin
accounting summaries kept in `smart_contract_state`. A content digest identifies one manifest;
`ReplicationOrderId` carries its automatic-namespace bit explicitly. The Musubi projection is one
opaque snapshot owned by the Musubi family (`Env.mayInvalidate`, `Env.refresh`).
-/

namespace Iroha.Isi.SorafsPin.Pin
open Pricing

inductive Status where
  | pending
  | approved (epoch : Nat)
  | retired (epoch : Nat)
  deriving DecidableEq, Repr

inductive Label where
  | pending | approved | retired
  deriving DecidableEq, Repr

def Status.label : Status → Label
  | .pending => .pending
  | .approved _ => .approved
  | .retired _ => .retired

/-- `AliasBindingV1` inside a decoded alias proof bundle. -/
structure Proof where
  alias : Nat
  cid : Nat
  boundAt : Nat
  expiry : Nat
  deriving DecidableEq

/-- `ManifestAliasBinding`; `name` identifies the canonical `namespace/name`. -/
structure Binding where
  name : Nat
  /-- `validate_alias_segment` accepts both segments. -/
  segments : Bool
  /-- The proof is nonempty, bounded and decodes with a valid Merkle commitment. -/
  proof : Option Proof
  deriving DecidableEq

structure AliasRecord where
  binding : Binding
  manifest : Nat
  boundBy : AccountId
  boundEpoch : Nat
  expiryEpoch : Nat
  deriving DecidableEq

structure Fee where
  paidBy : AccountId
  asset : AssetDefId
  treasury : AccountId
  amount : Nat
  deriving DecidableEq

structure Pin where
  cid : Nat
  profile : Nat
  chunkDigest : Nat
  bytes : Nat
  replicas : Nat
  cls : Cls
  retention : Nat
  submitter : AccountId
  submitted : Nat
  alias : Option Binding
  successorOf : Option Nat
  status : Status
  approved : Option Nat
  envelope : Option Nat
  reason : Option Nat
  fee : Option Fee
  deriving DecidableEq

inductive OrderStatus where
  | pending
  | completed (epoch : Nat)
  | expired (epoch : Nat)
  | cancelled (epoch : Nat)
  deriving DecidableEq, Repr

structure OrderId where
  auto : Bool
  id : Nat
  deriving DecidableEq

/-- `derive_sorafs_auto_replication_order_id_v1`. -/
def autoId (digest : Nat) : OrderId := ⟨true, digest⟩

structure Order where
  manifest : Nat
  cid : Nat
  archive : Bool
  issuedBy : AccountId
  issued : Nat
  deadline : Nat
  revision : Nat
  profile : Nat
  target : Nat
  /-- `(provider, slice_gib)`; `None` lane. -/
  assignments : List (Nat × Nat)
  /-- The canonical payload decodes, validates and carries the automatic SLA and no metadata. -/
  payloadOk : Bool
  /-- `blake3(canonical_order)`. -/
  digest : Nat
  completions : Nat
  status : OrderStatus
  deriving DecidableEq

structure Usage where
  count : Nat
  bytes : Nat
  deriving DecidableEq

structure Lineage where
  depth : Nat
  successors : Nat
  deriving DecidableEq

/-- Capacity declaration row as automatic placement reads it. -/
structure Capacity where
  provider : Nat
  committed : Nat
  validFrom : Nat
  validUntil : Nat
  /-- Retained storage-class metadata. -/
  cls : Option Cls
  /-- `(profile, committed_gib)`. -/
  profiles : List (Nat × Nat)
  /-- `validate_stored_capacity_declaration`. -/
  stored : Bool
  deriving DecidableEq

structure Completion where
  owner : AccountId
  valid : Bool
  deriving DecidableEq

/-- One governed approval signer. -/
structure Signer where
  id : Nat
  idOk : Bool
  key : Nat
  ed25519 : Bool
  validFrom : Nat
  revokedAt : Option Nat
  deriving DecidableEq

structure Config where
  minReplicas : Nat
  maxReplicas : Option Nat
  maxRetention : Option Nat
  classes : Option (List Cls)
  maxManifests : Nat
  maxBytes : Nat
  maxManifestsPer : Nat
  maxBytesPer : Nat
  maxDepth : Nat
  maxFanout : Nat
  requireCouncil : Bool
  quorum : Nat
  roster : List Signer
  feeAsset : AssetDefId
  treasury : AccountId

structure State where
  cfg : Config
  nowMs : Nat
  height : Nat
  /-- `block_hashes()` of the committed prefix. -/
  blockHashes : Nat → Option Nat
  schedule : Schedule
  pins : Table Nat Pin
  aliases : Table Nat AliasRecord
  orders : Table OrderId Order
  capacity : Table Nat Capacity
  owners : Nat → Option AccountId
  completion : Nat → Option Completion
  globalUsage : Option Usage
  usage : AccountId → Option Usage
  lineage : Nat → Option Lineage
  /-- `(retention_epoch, digest)` expiry markers. -/
  expiry : Nat → Nat → Bool
  /-- Status index markers; the value says whether the stored marker is empty. -/
  marker : Label → Nat → Option Bool
  /-- `musubi_locations_by_pin`: `(location, active)`. -/
  musubiByPin : Nat → Option (Nat × Bool)
  /-- The Musubi location, archive, availability and resolver projections. -/
  musubi : Nat

/-- `pin_consensus_epoch`. -/
def State.epoch (s : State) : Nat := s.nowMs / 1000

/-- Opaque checks owned by other families or by pure decoding. -/
structure Env where
  /-- `ensure_locations_may_be_invalidated`. -/
  mayInvalidate : State → Nat → Bool
  /-- `refresh_musubi_locations`: the refreshed projection, or its refusal. -/
  refresh : State → Nat → Option Nat
  /-- Asset-family admission of the authority's own fee transfer. -/
  feeAllowed : State → AccountId → Nat → Bool

def upd {κ α : Type} [DecidableEq κ] (f : κ → α) (k : κ) (v : α) : κ → α :=
  fun k' => if k' = k then v else f k'

@[simp] theorem upd_apply {κ α : Type} [DecidableEq κ] (f : κ → α) (k j : κ) (v : α) :
    upd f k v j = if j = k then v else f j := rfl

/-- `PinResourceUsage::checked_charge`. -/
def Usage.charge (u : Usage) (b : Nat) : Option Usage :=
  if u.count + 1 ≤ u64Max ∧ u.bytes + b ≤ u64Max then some ⟨u.count + 1, u.bytes + b⟩ else none

/-- `PinResourceUsage::checked_release_content`. -/
def Usage.release (u : Usage) (b : Nat) : Option Usage :=
  if u.count ≠ 0 ∧ b ≤ u.bytes then some ⟨u.count, u.bytes - b⟩ else none

def Lineage.child (l : Lineage) : Option Lineage :=
  if l.depth + 1 ≤ u32Max then some ⟨l.depth + 1, 0⟩ else none

def Lineage.addSuccessor (l : Lineage) : Option Lineage :=
  if l.successors + 1 ≤ u32Max then some ⟨l.depth, l.successors + 1⟩ else none

theorem Usage.charge_some {u v : Usage} {b : Nat} (h : u.charge b = some v) :
    v = ⟨u.count + 1, u.bytes + b⟩ := by
  unfold charge at h; split at h <;> simp at h; exact h.symm

theorem Usage.release_some {u v : Usage} {b : Nat} (h : u.release b = some v) :
    v = ⟨u.count, u.bytes - b⟩ ∧ b ≤ u.bytes := by
  unfold release at h; split at h <;> simp at h
  rename_i hc; exact ⟨h.symm, hc.2⟩

/-- `ensure_alias_unique`. -/
def aliasUnique (s : State) (name : Nat) (current : Option Nat) : Bool :=
  s.pins.all (fun e => !(e.2.alias.any (fun b => b.name == name)) || current == some e.1) &&
  (match s.aliases.get name with
    | some r => current.any (fun c => r.manifest == c)
    | none => true)

/-- `drop_alias_binding_if_matches`. -/
def dropAlias (t : Table Nat AliasRecord) (name digest : Nat) : Table Nat AliasRecord :=
  match t.get name with
  | some r => if r.manifest = digest then t.del name else t
  | none => t

/-- `bind_alias_record`. -/
def bindAlias (t : Table Nat AliasRecord) (b : Binding) (digest : Nat) (a : AccountId)
    (bound expiry : Nat) : Table Nat AliasRecord :=
  (dropAlias t b.name digest).put b.name ⟨b, digest, a, bound, expiry⟩

/-- `validate_manifest_alias_binding` with epoch bounds. -/
def Binding.ok (b : Binding) (cid bound expiry : Nat) : Bool :=
  b.segments && b.proof.any (fun p =>
    p.alias == b.name && p.cid == cid && p.boundAt == bound && p.expiry == expiry)

/-- `prepare_pin_status_transition`: admissible and the marker writes. -/
def transitionOk (s : State) (digest : Nat) (old new : Status) : Bool :=
  decide (old.label = new.label) ||
    (s.marker old.label digest == some true && s.marker new.label digest == none)

def transitionMarkers (s : State) (digest : Nat) (old new : Status) :
    Label → Nat → Option Bool :=
  if old.label = new.label then s.marker else
    fun l d => if l = old.label ∧ d = digest then none
      else if l = new.label ∧ d = digest then some true else s.marker l d

end Iroha.Isi.SorafsPin.Pin
