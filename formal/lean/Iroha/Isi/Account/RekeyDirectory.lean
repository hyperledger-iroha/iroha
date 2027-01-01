import Iroha.Isi.Account.RekeyDirectoryRouting
import Iroha.Isi.Account.RekeyDirectoryKaigi

/-! Secondary writes of `StateTransaction::rebuild_space_directory_bindings`. Manifests
are enumerated in the BTree order of UAID then data space. Live non-sentinel records
rebuild the subject's data space memberships. The AXT cache is recomputed across every
UAID, including placeholder policies, retained counters and issuer identity transitions.
A hash is represented by its unsigned big-endian value (the zero sentinel is 1). -/
namespace Iroha.Isi.Account.Rekey.Directory
open Iroha.Isi.Account.Alias

structure Manifest where
  uaid : Nat
  space : DataSpaceId
  hash : Nat
  /-- Hash of the canonical payload, recomputed for issuer identity verification. -/
  canonicalHash : Nat
  activates : Nat
  activated : Option Nat
  expired : Option Nat
  revoked : Option Nat

def Manifest.active (m : Manifest) : Bool := m.activated.isSome && m.expired.isNone && m.revoked.isNone

structure Entry where
  root : Nat
  lane : Nat
  era : Nat
  next : Nat
  slot : Nat
  deriving DecidableEq

inductive Issuer
  | zero | missing | ambiguous | absentAccount | mismatch | unbound | multisig | bound (uaid key : Nat)
  deriving DecidableEq

structure Identity where
  root : Nat
  lane : Nat
  era : Nat
  issuer : Issuer
  deriving DecidableEq

structure State where
  bindings : Bindings
  kaigi : Kaigi
  /-- Account presence projection before the switch or after it; rebuild relocates it. -/
  accounts : AccountId → Bool
  uaidAccounts : Nat → Option AccountId
  /-- Every UAID with an entry in the materialized UAID-to-data-spaces table. -/
  boundKeys : List Nat
  manifests : List (Nat × List (DataSpaceId × Manifest))
  routes : Routing
  time : Nat
  slotLength : Nat
  cachedSlot : Nat
  cachedLaneConfig : List (Nat × DataSpaceId)
  cachedLanes : List (DataSpaceId × Nat)
  policies : List (DataSpaceId × Entry)
  /-- Durable authorization generation and next counter. -/
  counters : DataSpaceId → Option (Nat × Nat)
  previous : DataSpaceId → Option Identity
  transitioned : DataSpaceId → Bool

def issuer (s : State) (ds : DataSpaceId) (root : Nat) : Issuer := Id.run do
  if root == 0 then return .zero
  let mut matched : Option Nat := none
  for (u,ms) in s.manifests do
    if let some m := ms.lookup ds then
      if m.active then
        if m.hash != m.canonicalHash || m.uaid != u || m.space != ds then return .mismatch
        if m.hash == root then
          if matched.isSome then return .ambiguous
          matched := some u
  let some u := matched | return .missing
  let some a := s.uaidAccounts u | return .absentAccount
  if !s.accounts a then return .absentAccount
  if s.bindings.uaid a != some u then return .mismatch
  if !((s.bindings.uaidSpaces u).lookup ds).any (·.contains a) then return .unbound
  let some key := s.bindings.accountKey a | return .multisig
  return .bound u key

def identity (s : State) (space : DataSpaceId) : Option Identity := do
  let e ← s.policies.lookup space
  guard (e.root != 0)
  return ⟨e.root,e.lane,e.era,issuer s space e.root⟩

def buildPolicies (s : State) (lanes : List (DataSpaceId × Nat)) (slot : Nat) :
    List (DataSpaceId × Entry) × (DataSpaceId → Option (Nat × Nat)) := Id.run do
  if lanes.isEmpty then return ([],s.counters)
  let mut hadActive := false
  let mut entries : List (DataSpaceId × (Entry × Option Nat)) := []
  for (_,rows) in s.manifests do
    for (d,m) in rows do
      if m.active && m.hash != 1 then
        hadActive := true
        if let some lane := lanes.lookup d then
          let counters := (s.counters d).getD (m.activated.getD m.activates,1)
          let entry : Entry := ⟨m.hash,lane,counters.1,counters.2,slot⟩
          let prior := entries.lookup d
          if prior.isNone || m.activated.any (fun n => prior.all (fun p => p.2.all (· ≤ n))) then
            entries := (d,entry,m.activated) :: entries.filter (·.1 != d)
  for u in s.boundKeys do
    for (d,_) in s.bindings.uaidSpaces u do
      if (entries.lookup d).isNone then
        if let some lane := lanes.lookup d then
          let counters := (s.counters d).getD (0,0)
          entries := (d,⟨0,lane,counters.1,counters.2,slot⟩,none)::entries
  if entries.isEmpty then
    let kept := if hadActive then s.policies.filter (fun (_,e) => lanes.any (·.2 == e.lane)) else []
    return (kept,s.counters)
  let out := (entries.map (fun (d,e,_) => (d,e))).mergeSort (fun x y => x.1.id ≤ y.1.id)
  let counters := fun d => (s.counters d).orElse fun _ => do
    let e ← out.lookup d
    guard (e.root != 0)
    return (max 1 e.era,1)
  return (out,counters)

def axt (s : State) : State :=
  let lanes := laneMap s.routes
  let slot := s.time / s.slotLength
  let (policies,counters) := buildPolicies s lanes slot
  let out := {s with cachedSlot := slot, cachedLaneConfig := s.routes.entries, cachedLanes := lanes,
                     policies, counters}
  {out with
    previous := identity out
    transitioned := fun ds => s.transitioned ds || s.previous ds != identity out ds}

/-- Retire the old scope and derive the new one even without aliases. When the account
has a UAID, rebuild its memberships before deriving the new scope. -/
def rebuild (s : State) (old new : AccountId) (uaid : Option Nat) : State := Id.run do
  let b := {s.bindings with uaid := put (put s.bindings.uaid old none) new uaid}
  let b := refresh b old false
  let s := {s with bindings := b, accounts := put (put s.accounts old false) new true}
  let some u := uaid | return {s with bindings := refresh b new true}
  let rows := s.manifests.lookup u
  let memberships := (rows.getD []).filterMap (fun (d,m) =>
    if m.active && m.hash != 1 then some (d,[new]) else none)
  let b := {b with uaidSpaces := put b.uaidSpaces u memberships}
  let updated := refresh b new true
  let keys := if memberships.isEmpty then s.boundKeys.erase u else ListSet.insert s.boundKeys u
  return axt {s with bindings := updated, uaidAccounts := put s.uaidAccounts u (some new), boundKeys := keys}

theorem rebuilt_owner (s : State) (old new : AccountId) (u : Nat) :
    (rebuild s old new (some u)).uaidAccounts u = some new := by
  simp [rebuild,axt,put]

theorem rebuilt_scopes (s : State) (old new : AccountId) (h : old ≠ new) (u : Option Nat) :
    (rebuild s old new u).bindings.scopeDirectory old = none ∧
    (rebuild s old new u).bindings.scopeDirectory new =
      some (deriveEntry (rebuild s old new u).bindings new) := by
  cases u <;> simp [rebuild, axt, refresh, put, h, deriveEntry]

theorem unrelated_uaid (s : State) (old new : AccountId) (u other : Nat) (h : other ≠ u) :
    (rebuild s old new (some u)).uaidAccounts other = s.uaidAccounts other := by
  simp [rebuild,axt,put,h]

end Iroha.Isi.Account.Rekey.Directory
