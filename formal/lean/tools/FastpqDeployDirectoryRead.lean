import FastpqDeployReadProgram
import FastpqDeployAliasRoute

/-! Directory lookups in execution order. The prefix scan issues one
request per visited row before checking its identity. The exact lookup
issues a request only on a hit. Every alias, including a universal one,
is resolved before its contribution to the hint is considered. -/
-- Rust: crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(
-- Rust: crates/iroha_core/src/sns.rs::fn decode_record_for_selector(
-- Rust: crates/iroha_core/src/sns.rs::pub fn resolve_active_account_alias(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn unique_account_dataspace_hint(
namespace Fastpq.Security.DeployDirectoryRead
open Iroha Iroha.Isi.Asset Routing
open DeployReadProgram
open DeployAliasStore (Store install under select accountKey)
open DeployPlanKeys (Pair retain)
set_option maxHeartbeats 1100000
set_option maxRecDepth 16384

def lease (s : State) (id : DataSpaceId) :
    Nat × Option Lease → Option String → Except Err (ForInStep (Option String)) :=
  fun (key,raw) start => do
    let mut resolved := start
    let r ← lookup raw .malformed
    check (r.selector.label.utf8ByteSize ≤ 255)
    check (r.selector.suffix == 0x1003 && r.nameHash == s.selectorHash r.selector && key == r.nameHash)
    if r.active s.nowMs then
      let dyn ← match r.numericId with
        | some field => lookup field .malformed
        | none => lookup (s.deriveSpace r.selector.label) .policy
      if let some stat := byName s.txCatalog r.selector.label then
        check (stat == dyn || (stat != id && dyn != id))
      if dyn == id then
        check (resolved.all (· == r.selector.label))
        resolved := some r.selector.label
    return .yield resolved

def visit (s : State) (id : DataSpaceId) (p : Entry) (b : Option String) :
    Program (ForInStep (Option String)) := do
  let r ← ask p.1 p.2
  done (lease s id (DeployAliasStore.slot (p.1,.record r)) b)

theorem eraseVisit (s id p b) :
    erase (visit s id p b) = lease s id (DeployAliasStore.slot p) b := by
  rcases p with ⟨k,_|_|r⟩ <;> rfl

theorem eraseScan (s id) (rows : List Entry) (b : Option String) :
    erase (forIn rows b (visit s id)) = forIn (rows.map DeployAliasStore.slot) b (lease s id) := by
  induction rows generalizing b with
  | nil => rw [List.forIn_nil,List.map_nil,List.forIn_nil]; rfl
  | cons p ps ih =>
    rw [List.forIn_cons,List.map_cons,List.forIn_cons,erase_bind,eraseVisit]
    cases lease s id (DeployAliasStore.slot p) b with
    | error => rfl
    | ok z =>
      cases z with
      | done => rfl
      | yield t => exact ih t

def space (s : State) (x : Store) (id : DataSpaceId) : Program (Option String) := do
  let t := install s x
  let start := byId t.txCatalog id
  done (check (start.all (·.utf8ByteSize ≤ 255)))
  forIn (x.rows.filter fun p => under p.1) start (visit t id) >>= fun out => pure out

theorem eraseSpace (s x id) : erase (space s x id) = spaceAlias (install s x) id := by
  simp only [space,erase_bind,erase_done,eraseScan,erase_pure]
  <;> rfl

def account (s : State) (x : Store) (l : Ledger) (a : Alias) (sel : Selector) :
    Program (Option AccountId) := do
  let t := install s x
  let k := accountKey (x.hash sel)
  let some v := x.rows.lookup k | return none
  let r := (← ask k v).lease
  done (check (r.selector == sel && r.nameHash == t.selectorHash sel))
  return DeployAliasScan.resolveOwner t l a r

theorem eraseAccount (s x l a sel) :
    erase (account s x l a sel) = DeployAliasStore.probe (install s x) l a sel := by
  simp only [account,DeployAliasStore.probe,DeployAliasStore.account_read]
  cases x.rows.lookup (accountKey (x.hash sel)) with
  | none => rfl
  | some v =>
    cases v with
    | deferred | malformed => rfl
    | record r =>
      simp only [erase_bind,erase_ask,erase_done,erase_pure,Option.map_some,
        DeployAliasStore.Read.value,DeployAliasScan.owner_eq]
      simp only [lookup,Option.elim,bind,Except.bind]
      repeat' first | rfl | split

def active (s : State) (x : Store) (l : Ledger) (a : Alias) : Program (Option AccountId) := do
  let some ds ← space s x a.space | return none
  let sel ← done (select (install s x) a ds)
  account s x l a sel

theorem eraseActive (s x l a) : erase (active s x l a) =
    DeployAliasScan.lookupAlias (install s x) l a := by
  rw [DeployAliasScan.lookup_eq,DeployAliasStore.route]
  simp only [active,erase_bind,eraseSpace]
  congr 1
  funext r
  cases r with
  | none => rfl
  | some ds => simp only [erase_bind,erase_done,eraseAccount]

def alias (s : State) (x : Store) (l : Ledger) (a : AccountId) (p : Alias) :
    Program (Option DataSpaceId) := do
  if (← active s x l p) == some a && p.space != universal then return some p.space
  return none

theorem eraseAlias (s x l a p) :
    erase (alias s x l a p) = DeployAliasScan.alias (install s x) l a p := by
  simp only [alias,DeployAliasScan.alias,erase_bind,eraseActive]
  cases DeployAliasScan.lookupAlias (install s x) l p with
  | error => rfl
  | ok v =>
    cases h : (v == some a && p.space != universal) <;>
      simp only [bind,Except.bind,h,Bool.false_eq_true,↓reduceIte] <;> rfl

def walk (s : State) (x : Store) (l : Ledger) (a : AccountId) :
    List Alias → Pair → Program Pair
  | [], b => pure b
  | p::ps, b => do
    let d ← alias s x l a p
    walk s x l a ps (match d with | some i => retain i b | none => b)

theorem eraseWalk (s x l a ps b) : erase (walk s x l a ps b) =
    DeployAliasScan.walk (DeployAliasScan.alias (install s x) l a) ps b := by
  induction ps generalizing b with
  | nil => rfl
  | cons p ps ih =>
    simp only [walk,DeployAliasScan.walk,erase_bind,eraseAlias,ih]
    <;> rfl

def hint (s : State) (x : Store) (l : Ledger) (a : AccountId) : Program (Option DataSpaceId) := do
  done (check (l.account a) .notFound)
  let indexed := s.indexedAliases a
  let extra := (s.primaryAlias a).filter fun p => !indexed.contains p
  let b ← walk s x l a (indexed ++ extra.toList) (none,none)
  let finalSlots ← done (match s.uaid a with
    | none => pure b
    | some uid => DeployAliasScan.walk (DeployAliasScan.member a) (s.uaidBindings uid) b)
  done (DeployAliasScan.finish finalSlots)

theorem eraseHint (s x l a) : erase (hint s x l a) = DeployAliasScan.hint (install s x) l a := by
  simp only [hint,erase_bind,erase_done,eraseWalk,DeployAliasScan.hint]
  simp only [install]
  cases s.uaid a <;> rfl

#print axioms eraseScan
#print axioms eraseSpace
#print axioms eraseAccount
#print axioms eraseActive
#print axioms eraseWalk
#print axioms eraseHint
end Fastpq.Security.DeployDirectoryRead
