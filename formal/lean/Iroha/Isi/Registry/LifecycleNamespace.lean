import Iroha.Isi.Registry.MetadataCommon

/-! Data space namespace reads and private-root geometry shared by asset-definition registrations.
SNS rows are the ordered range at the data-space record prefix. A failed decode is distinguished
from absence. Values compared only by equality are represented by their canonical images. -/

namespace Iroha.Isi.Registry.LifecycleNamespace
open Iroha.Isi.Registry.Metadata (Context)

structure Space where
  id : Nat
  alias : String
  description : Option String
  faultTolerance : Nat
  deriving DecidableEq, Inhabited

structure Row where
  version : Nat
  suffixId : Nat
  label : String
  nameHash : Nat
  owner : AccountId
  generation : Nat
  tombstoned : Bool
  frozenUntil : Option Nat
  expires : Nat
  grace : Nat
  redemption : Nat
  /-- Absent key, undecodable u64, or the numeric data space ID. -/
  storedId : Option (Option Nat)

structure Directory where
  spaces : List Space
  rows : List (Nat × Option Row)
  now : Nat
  normalize : String → Option String
  selectorHash : Nat → Nat → String → Nat
  /-- First eight hash bytes interpreted by DataSpaceId::from_hash. -/
  idFromHash : Nat → Nat

def isActive (s : Directory) (r : Row) : Bool :=
  !r.tombstoned && r.frozenUntil.all (s.now ≥ ·) &&
    s.now < r.redemption && s.now < r.grace && s.now < r.expires

def ensureE (b : Bool) (e : Err) : Except Err Unit := if b then .ok () else .error e

def someE (x : Option α) (e : Err) : Except Err α :=
  match x with | some a => .ok a | none => .error e

def dynamicId (s : Directory) (r : Row) : Except Err Nat := do
  match r.storedId with
  | some id => someE id .malformed
  | none =>
    let a ← someE (s.normalize r.label) .malformed
    return if a == "universal" then 0 else s.idFromHash (s.selectorHash 1 0x1003 a)

def authoritativeRecord (s : Directory) (a : String) : Except Err (Option Row) := do
  let key := s.selectorHash 1 0x1003 a
  match s.rows.lookup key with
  | none => return none
  | some opt =>
    let r ← someE opt .malformed
    ensureE (r.version == 1 && r.suffixId == 0x1003 && r.label == a && r.nameHash == key) .malformed
    return some r

def reverse (s : Directory) (id : Nat) : Except Err (Option String) := do
  let initial := (s.spaces.find? (·.id == id)).map Space.alias
  ensureE (initial.all (·.utf8ByteSize ≤ 255)) .policy
  s.rows.foldlM (fun found (key, opt) => do
    let r ← someE opt .malformed
    ensureE (r.label.utf8ByteSize ≤ 255) .malformed
    ensureE (r.suffixId == 0x1003 && r.nameHash == s.selectorHash r.version r.suffixId r.label &&
      key == r.nameHash) .malformed
    if !isActive s r then return found
    let rid ← dynamicId s r
    let configured := (s.spaces.find? (·.alias == r.label)).map Space.id
    ensureE (configured.all (fun cid => cid == rid || (cid != id && rid != id))) .policy
    if rid != id then return found
    ensureE (found.all (· == r.label)) .policy
    return some r.label) initial

def byAlias (s : Directory) (name : String) : Except Err (Option Nat) := do
  let a ← someE (s.normalize name) .malformed
  let configured := (s.spaces.find? (·.alias == a)).map Space.id
  let record ← authoritativeRecord s a
  let dyn ← match record.filter (isActive s) with
    | some r => some <$> dynamicId s r
    | none => pure none
  ensureE (configured.all fun n => dyn.all (· == n)) .policy
  let some id := configured.orElse (fun _ => dyn) | return none
  let found ← reverse s id
  let some found := found | return none
  ensureE (found == a) .policy
  return some id

def owner (s : Directory) (id : Nat) : Except Err (Option AccountId) := do
  let alias ← reverse s id
  let some alias := alias | return none
  let a ← someE (s.normalize alias) .malformed
  let record ← authoritativeRecord s a
  return (record.filter (fun r => isActive s r && r.generation != 0)).map Row.owner

structure Availability where
  rowBytes : Nat
  dataShards : Nat
  parityShards : Nat
  maxPayload : Nat
  maxChunks : Nat

def availabilityValid (a : Availability) : Bool :=
  let cap := a.dataShards * a.rowBytes
  let stripes := (a.maxPayload + cap - 1) / cap
  let remaining := a.maxPayload - (stripes - 1) * cap
  let pairWidth := 2 * a.dataShards
  let terminal := 2 * ((remaining + pairWidth - 1) / pairWidth)
  let n := a.dataShards + a.parityShards
  2 ≤ a.rowBytes && a.rowBytes ≤ 262144 && a.rowBytes % 2 == 0 &&
    1 ≤ a.dataShards && a.dataShards ≤ 16 && 1 ≤ a.parityShards && a.parityShards ≤ 16 &&
    1 ≤ a.maxPayload && a.maxPayload ≤ 16777216 && 1 ≤ a.maxChunks && a.maxChunks ≤ 1024 &&
    stripes * n ≤ a.maxChunks && ((stripes - 1) * a.rowBytes + terminal) * n ≤ 33554432

structure Handshake where
  version : Nat
  child : Option Nat
  /-- Canonical hash bytes written as a big-endian integer (marker in the last byte). -/
  amxHash : Nat
  executionHash : Nat
  da : Availability

structure Source where
  header : Nat
  entrypoint : Nat
  index : Nat
  child : Option Nat

/-- The fields used by matches_metadata, with uninspected policies compared by canonical bytes. -/
structure Lane where
  id : Nat
  shard : Option Nat
  space : Nat
  isPublic : Bool
  fullReplica : Bool
  alias : String
  proof : Nat
  manifest : Nat
  confidential : Nat
  scheduler : Nat
  settlement : Nat
  metadata : List (String × String)
  otherFields : Nat
  deriving DecidableEq, Inhabited

structure LaneProjection where
  id : Nat
  shard : Nat
  space : Nat
  isPublic : Bool
  fullReplica : Bool
  alias : String
  proof : Nat
  manifest : Nat
  confidential : Nat
  scheduler : Nat
  settlement : Nat
  slug : String
  kuraSegment : String
  mergeSegment : String
  keyPrefix : Nat
  deriving DecidableEq

def slug (name : String) (id : Nat) : String :=
  let (out, _) := name.toList.foldl (fun (acc : String × Bool) c =>
    if c.isAlphanum then ((acc.1 ++ (if acc.2 then "_" else "")).push c.toLower, false)
    else (acc.1, !acc.1.isEmpty)) ("", false)
  if out.isEmpty then "lane" ++ toString id else out

def projection (l : Lane) : LaneProjection :=
  let s := slug l.alias l.id
  let num := toString l.id
  let segmentPrefix := "lane_" ++ String.ofList (List.replicate (3 - num.length) '0') ++ num ++ "_"
  ⟨l.id, l.shard.getD l.id, l.space, l.isPublic, l.fullReplica, l.alias, l.proof, l.manifest,
    l.confidential, l.scheduler, l.settlement, s, segmentPrefix ++ s, segmentPrefix ++ "merge", l.id⟩

structure Geometry where
  context : Context
  nowHeader : Nat
  entry : Option Nat
  index : Option Nat
  genesisSource : Option Source
  handshake : Option Handshake
  txRoute : Option Nat
  worldRoute : Option Nat
  lanes : List Lane
  configuredLanes : List Lane
  count : Nat
  configuredCount : Nat
  worldSpaces : List Space
  configuredSpaces : List Space
  projections : List LaneProjection
  byId : List (Nat × Nat)
  defaultLane : Nat
  defaultSpace : Nat
  rules : List (Nat × Option Nat)
  autoscale : Bool
  lastTransition : Nat

def rootChild (g : Geometry) : Option Nat := do
  if let some src := g.genesisSource then
    if g.nowHeader == src.header && g.context.committedHashes == 0 &&
       g.entry == some src.entrypoint && g.index == some src.index then
      return ← src.child
    else none
  else
    if g.context.genesis then none else
    let h ← g.handshake
    let id ← h.child
    if h.version == 1 && id != 0 && h.amxHash % 2 == 1 && h.executionHash % 2 == 1 &&
       availabilityValid h.da then some id else none

def restricted (g : Geometry) (id : Nat) : Bool :=
  id != 0 && ((g.lanes.find? (·.space == id)).map Lane.isPublic != some true)

def privateGeometry (g : Geometry) (spaces : List Space) (id : Nat) : Bool :=
  g.lanes == g.configuredLanes && g.count == g.configuredCount && spaces == g.configuredSpaces &&
  g.projections == g.lanes.map projection && g.byId.length == g.lanes.length &&
  g.lanes.zipIdx.all (fun (l, n) => g.byId.lookup l.id == some n) &&
  spaces.map Space.id == [id] && g.count == 1 && g.lanes.length == 1 &&
  g.lanes.all (fun l => l.id == 0 && l.space == id && !l.isPublic && l.fullReplica) &&
  g.defaultLane == 0 && g.defaultSpace == id &&
  g.rules.all (fun (l, d) => l == 0 && d.all (· == id)) &&
  !g.autoscale && g.lastTransition == 0 &&
  g.lanes.all (fun l => !l.metadata.any (fun (k, _) =>
    ["autoscale.managed", "autoscale.created_height", "autoscale.drain_state",
     "autoscale.committee_v1"].contains k))

def homeGuards (g : Geometry) (spaces : List Space) (partitioned : Bool) (id : Nat) :
    Iroha.Isi.Registry.Metadata.Guards :=
  if !restricted g id then [] else
  [(partitioned, .policy), (rootChild g == some id, .policy),
   (g.txRoute == some id && g.worldRoute == some id, .policy),
   (g.worldSpaces == spaces, .policy), (privateGeometry g spaces id, .policy)]

end Iroha.Isi.Registry.LifecycleNamespace
