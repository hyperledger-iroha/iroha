import Iroha.Isi.Registry.MetadataCommon

/-! Final label and domain deletion loop in Unregister<Domain>, world.rs. Each account in the
earlier materialized domain range survives. Only labels that resolve to the fully qualified
domain are removed. Binding removal refreshes the scope directory of the actual forward owner.
Counts use checked arithmetic; a broken internal count causing a Rust trap is a model failure.
The DomainDeleted data event does not write the world. -/
namespace Iroha.Isi.Registry.LifecycleDomainLabels
open Metadata (put)

abbrev Domain := String × String
abbrev ScopeKey := Nat × String

structure Label where
  name : String
  space : Nat
  domain : Option String
  deriving DecidableEq

structure ScopeEntry where
  spaces : List Nat
  keys : List ScopeKey
  deriving Inhabited

structure Account where
  label : Option Label
  uaid : Option Nat
  /-- Complete image of the other account fields. -/
  other : String

structure Rekey where
  active : AccountId
  previous : List AccountId
  storedLabel : Label
  provenance : List Bool
  signatory : Option Nat
  keys : List Nat

structure DomainRow where
  owner : AccountId
  metadataKeys : List String
  other : String

structure State where
  domains : Domain → Option DomainRow
  byOwner : AccountId → Domain → Bool
  accounts : AccountId → Option Account
  aliases : Label → Option AccountId
  reverse : AccountId → Option (List Label)
  history : Label → Option Rekey
  historyReverse : AccountId → Option (List Label)
  uaidSpaces : Nat → List (Nat × List AccountId)
  scope : AccountId → Option ScopeEntry
  members : ScopeKey → List AccountId
  counts : ScopeKey → Option Nat
  /-- Static DataSpaceCatalog by numeric ID and by configured alias, respectively. -/
  spaceName : Nat → Option String
  spaceId : String → Option Nat
  /-- Canonical Name parsing and DNS/UTS-46 single-label encoding. -/
  nameCodec : String → Option String
  dnsCodec : String → Option String

def resolved (s : State) (label : Label) : Except Err (Option Domain) := do
  let some dom := label.domain | return none
  let sp ← (s.spaceName label.space).elim (.error Err.policy) .ok
  let sp ← (s.nameCodec sp).elim (.error Err.policy) .ok
  let dom ← (s.dnsCodec dom).elim (.error Err.policy) .ok
  let space ← (s.dnsCodec sp).elim (.error Err.policy) .ok
  return some (dom,space)

def subjects (s : State) (d : Domain) : List AccountId :=
  ((s.spaceId d.2).map (fun ds => s.members (ds,d.1))).getD [] |>.filter (fun a => (s.accounts a).isSome)

def derive (s : State) (a : AccountId) : Option ScopeEntry := do
  let row ← s.accounts a
  let labels := (row.label.toList ++ (s.reverse a).getD []).eraseDups
  let uaids := row.uaid.toList.flatMap (fun id => (s.uaidSpaces id).filterMap
    (fun (ds,accs) => if accs.contains a then some ds else none))
  let spaces := labels.map Label.space ++ uaids ++ (if row.label.all (·.space == 0) then [0] else [])
  return ⟨spaces.eraseDups,(labels.filterMap (fun j => j.domain.map (j.space,·))).eraseDups⟩

def eraseMember [DecidableEq α] (x : α) (r : Option (List α)) : Option (List α) := do
  let remaining := (← r).filter (· != x)
  if remaining.isEmpty then none else some remaining

def refresh (s : State) (a : AccountId) : Except Err State := do
  let next := derive s a
  let oldKeys := ((s.scope a).getD default).keys
  let newKeys := (next.getD default).keys
  let mut members := s.members
  let mut counts := s.counts
  for k in oldKeys.filter (!newKeys.contains ·) do
    if (members k).contains a then
      let n ← (counts k).elim (.error Err.arithmetic) .ok
      if n == 0 then throw .arithmetic
      members := put members k ((members k).filter (· != a))
      counts := put counts k (if n == 1 then none else some (n-1))
  for k in newKeys.filter (!oldKeys.contains ·) do
    if !(members k).contains a then
      let n := (counts k).getD 0
      if n >= 2^64-1 then throw .arithmetic
      members := put members k ((a :: members k).mergeSort (fun x y => x.id ≤ y.id))
      counts := put counts k (some (n+1))
  return {s with members, counts, scope := put s.scope a next}

def eraseLabel (s : State) (j : Label) : Except Err State := do
  let s := match s.history j with
    | none => s
    | some r =>
      let ids := r.active :: r.previous
      {s with history := put s.history j none, historyReverse := fun a =>
        if ids.contains a then eraseMember j (s.historyReverse a) else s.historyReverse a}
  let some owner := s.aliases j | return s
  refresh {s with aliases := put s.aliases j none, reverse := put s.reverse owner (eraseMember j (s.reverse owner))} owner

def dropAccountLabels (d : Domain) (s : State) (a : AccountId) : Except Err State := do
  let labels ← ((s.reverse a).getD []).filterM (fun j => do return (← resolved s j) == some d)
  let initial ← match s.accounts a with
    | none => pure s
    | some row =>
      match row.label with
      | none => pure s
      | some j => do
        if (← resolved s j) == some d then
          pure {s with accounts := put s.accounts a (some {row with label := none})}
        else pure s
  labels.foldlM eraseLabel initial

def finish (d : Domain) (savedSubjects : List AccountId) (s : State) : Except Err State := do
  let r ← savedSubjects.foldlM (dropAccountLabels d) s
  let row ← (r.domains d).elim (.error Err.notFound) .ok
  return {r with domains := put r.domains d none, byOwner := put r.byOwner row.owner (put (r.byOwner row.owner) d false)}

def suffix (d : Domain) (savedSubjects : List AccountId) : Prog State Unit := do
  let w ← view
  match finish d savedSubjects w.fam with
  | .error e => fail e | .ok next => setFam next

theorem suffix_ok (d ids) (w v : World State) : (suffix d ids).run w = .ok ((),v) ↔
    ∃ s, finish d ids w.fam = .ok s ∧ v = {w with fam := s} := by
  cases h : finish d ids w.fam <;> isi_ok [suffix,h] <;> simp

theorem suffix_within (d ids) : (suffix d ids).Within Effects.tables := by unfold suffix; effects

theorem accounts_and_money {d ids w v} (h : (suffix d ids).run w = .ok ((),v)) :
    v.ledger.account = w.ledger.account ∧ v.ledger.bal = w.ledger.bal ∧ v.ledger.supply = w.ledger.supply := by
  obtain ⟨_,_,rfl⟩ := (suffix_ok ..).1 h
  exact ⟨rfl,rfl,rfl⟩

theorem domain_absent {d ids w v} (h : (suffix d ids).run w = .ok ((),v)) :
    v.fam.domains d = none := by
  obtain ⟨s,hs,rfl⟩ := (suffix_ok ..).1 h
  unfold finish at hs
  cases he : List.foldlM (dropAccountLabels d) w.fam ids with
  | error e => simp [he,bind,Except.bind] at hs
  | ok r =>
    cases hr : r.domains d with
    | none => simp [he,hr,bind,Except.bind] at hs
    | some rw =>
      simp [he,hr,bind,Except.bind,pure,Except.pure] at hs
      subst s
      simp [put]

end Iroha.Isi.Registry.LifecycleDomainLabels
