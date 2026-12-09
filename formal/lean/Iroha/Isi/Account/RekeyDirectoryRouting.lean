import Iroha.Isi.Account.AliasDirectory

/-! Derivation of the first authorized lane per data space at the current height.
Encoding an autoscale committee is canonical and its validator-set hash is cryptographic.
Every other committee, inheritance, geometry and activation check is explicit. -/
namespace Iroha.Isi.Account.Rekey.Directory

structure Committee where
  bytes : Nat
  version : Nat
  hashVersion : Nat
  count : Nat
  quorum : Nat
  hash : Nat
  /-- Ordered peer IDs and whether their public key uses BLS normal. -/
  peers : List (Nat × Bool)
  popLengths : List Nat

structure Lane where
  id : Nat
  space : DataSpaceId
  publicLane : Bool
  name : String
  /-- Equality of the non-identity, non-reserved fields compared by
  LaneConfig::inherits_autoscale_profile_from, represented in its native field order. -/
  profile : List Nat
  managed : Option String
  created : Option (Option Nat)
  drain : Bool
  committee : Option (Option Committee)

structure Routing where
  catalog : List Lane
  /-- Geometry entries in lane-config order. -/
  entries : List (Nat × DataSpaceId)
  tolerance : DataSpaceId → Option Nat
  maxValidators : Nat
  defaultLane : Nat
  defaultSpace : DataSpaceId
  autoscale : Bool
  minLane : Nat
  maxLane : Nat
  height : Nat
  hash : List (Nat × Bool) → Nat

def committeeValid (r : Routing) (c : Committee) (f : Nat) : Bool :=
  0 < c.bytes && c.bytes ≤ 32768 && c.version == 1 && c.hashVersion == 1 &&
  c.count != 0 && c.count ≤ 128 && c.peers.length == c.count && c.popLengths.length == c.count &&
  c.hash == r.hash c.peers && decide (c.peers.Pairwise (fun a b => a.1 < b.1)) &&
  c.peers.all Prod.snd && c.popLengths.all (· == 96) && c.quorum == c.count - (c.count-1)/3 &&
  f != 0 && 3*f+1 ≤ r.maxValidators && c.count == 3*f+1

def laneSpace (r : Routing) (id : Nat) : Option DataSpaceId := do
  let lane ← r.catalog.find? (·.id == id)
  let configured ← r.entries.lookup id
  guard (lane.space == configured)
  let f ← r.tolerance configured
  let reserved := lane.managed.isSome || lane.created.isSome || lane.drain || lane.committee.isSome
  let elastic := r.minLane ≤ id && id < r.maxLane
  if !reserved then
    guard (!(r.autoscale && r.minLane < r.maxLane && r.maxLane ≤ 8 && elastic))
    return configured
  guard (configured == r.defaultSpace && lane.managed == some "true" && lane.publicLane)
  guard (lane.name == "elastic-lane-" ++ toString id)
  let birth ← lane.created.join
  guard (0 < birth && birth ≤ r.height && !lane.drain)
  let c ← lane.committee.join
  guard (committeeValid r c f && r.autoscale && elastic)
  let base ← r.catalog.find? (·.id == r.defaultLane)
  guard (base.publicLane && lane.space == base.space && lane.profile == base.profile)
  return configured

def laneMap (r : Routing) : List (DataSpaceId × Nat) := Id.run do
  let mut out := []
  for (id,_) in r.entries do
    if let some space := laneSpace r id then
      if (out.lookup space).isNone then out := (space,id)::out
  return out

end Iroha.Isi.Account.Rekey.Directory
