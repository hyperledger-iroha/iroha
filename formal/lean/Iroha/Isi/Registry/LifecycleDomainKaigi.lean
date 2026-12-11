import Iroha.Isi.Account.RekeyDirectoryKaigi
import Iroha.Isi.Registry.LifecycleDomainLabels

/-! Kaigi's account-history retention gate for domain unregistration. All selected
aliases share the removal census limit. Graph construction shares its separate budget
across every distinct seeded component, and resets expanded aliases for each new seed. -/
namespace Iroha.Isi.Registry.LifecycleDomainKaigi
open Iroha.Isi.Account.Alias
open Iroha.Isi.Account.Rekey.Directory (Kaigi indexed)
abbrev DomainAlias := Iroha.Isi.Account.Alias.Label

def aliasOrder (x y : DomainAlias) : Bool :=
  if x.name != y.name then x.name < y.name
  else match x.domain,y.domain with
    | none, some _ => true
    | some _, none => false
    | some d, some e => if d != e then d < e else x.space.id ≤ y.space.id
    | none,none => x.space.id ≤ y.space.id

def asLabel (x : LifecycleDomainLabels.Label) : DomainAlias := ⟨x.name,x.domain,⟨x.space⟩⟩
def asDomainLabel (x : DomainAlias) : LifecycleDomainLabels.Label := ⟨x.name,x.space.id,x.domain⟩

def matched (s : LifecycleDomainLabels.State) (d : LifecycleDomainLabels.Domain) (accounts : List AccountId) : Check (List DomainAlias) := do
  let mut result := []
  for a in accounts do
    for j in (s.reverse a).getD [] do
      if (← LifecycleDomainLabels.resolved s j) == some d then
        result := ListSet.insert result (asLabel j)
  return result.mergeSort aliasOrder

def endpoints (s : Bindings) (labels : List DomainAlias) : Check (List AccountId) := do
  let mut retained := 0
  let mut result := []
  for k in labels do
    if let some h := s.history k then
      check (h.label == k && h.previous.length == h.provenance.length)
      retained := retained + h.previous.length + 1
      check (retained ≤ 4096)
      for (x,y) in RelayHome.historyEdges h do
        result := result ++ [x,y]
  return result.eraseDups

def manyGraphs (b : Bindings) (seeds : List AccountId) : Check RelayHome.Edges := do
  let mut state : RelayHome.Walk := {}
  let mut covered : List AccountId := []
  for seed in seeds do
    if !covered.contains seed then
      state ← RelayHome.visit b 8194 [seed] [] {state with labels := []}
      covered := covered ++ RelayHome.component state.edges seed
  for (start,_) in state.edges do
    let _ ← RelayHome.terminal state.edges (state.edges.length+1) start
  return state.edges

def preflight (w : World Bindings) (calls : Kaigi) (labels : List DomainAlias) : Check Unit := do
  let seeds ← endpoints w.fam labels
  if seeds.isEmpty then return
  let links ← manyGraphs w.fam seeds
  let mut seen := []
  for a in seeds do
    if !seen.contains a then
      let group := (RelayHome.component links a).mergeSort (fun x y => x.id ≤ y.id)
      seen := seen ++ group
      for other in group do
        if let some dep := (w.fam.kaigiDependencies other).head? then
          indexed w calls other dep
          let left ← RelayHome.successor w links a
          let right ← RelayHome.successor w links other
          check (!left.isSome || left != right)

theorem empty_aliases (w : World Bindings) (calls : Kaigi) :
    preflight w calls [] = .ok () := rfl

end Iroha.Isi.Registry.LifecycleDomainKaigi
