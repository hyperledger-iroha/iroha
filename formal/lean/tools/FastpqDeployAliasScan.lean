import FastpqDeployPlanKeys

/-! The routing branch for a completed directory read. The two slots are
updated as the iterator advances. A conflict is reported only after the
last successful alias and the account's UAID roster. A failed lookup,
even of the universal alias, returns at the failing step. -/
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn unique_account_dataspace_hint(
-- Rust: crates/iroha_core/src/sns.rs::pub fn effective_status(
-- Rust: crates/iroha_core/src/sns.rs::pub fn resolve_active_account_alias(
-- Rust: crates/iroha_core/src/sns.rs::pub fn active_owner_by_selector(
namespace Fastpq.Security.DeployAliasScan
open Iroha Iroha.Isi.Asset Routing
open DeployPlanKeys (Pair retain smallest hintResult)
set_option maxHeartbeats 800000
set_option maxRecDepth 8192

def live (r : Lease) (ms : Nat) : Bool :=
  if r.tombstoned then false
  else if r.frozenUntil.any (ms < ·) then false
  else if ms ≥ r.redemptionEnds then false
  else if ms ≥ r.graceEnds then false
  else if ms ≥ r.expires then false
  else true

theorem live_eq (r : Lease) (ms : Nat) : live r ms = r.active ms := by
  cases h : r.frozenUntil <;>
    simp only [live,Lease.active,h,Option.any,Option.all]
  all_goals grind

def resolveOwner (s : State) (l : Ledger) (a : Alias) (r : Lease) : Option AccountId := do
  guard (live r s.nowMs)
  let indexed ← s.indexedOwner a
  let rekey ← s.rekeyOwner a
  guard (indexed == rekey && indexed == r.owner)
  guard (l.account indexed)
  return r.owner

theorem owner_eq (s : State) (l : Ledger) (a : Alias) (r : Lease) :
    resolveOwner s l a r =
      if r.active s.nowMs && s.indexedOwner a == some r.owner &&
        s.rekeyOwner a == some r.owner && l.account r.owner then some r.owner else none := by
  cases hi : s.indexedOwner a <;> cases hr : s.rekeyOwner a <;> cases ht : r.active s.nowMs <;>
    simp [resolveOwner,live_eq,hi,hr,ht,guard]
  all_goals repeat' split
  all_goals first | rfl | grind

def lookupAlias (s : State) (l : Ledger) (a : Alias) : Except Err (Option AccountId) := do
  let some ds ← spaceAlias s a.space | return none
  let label ← segment s a.label true
  let domain ← a.domain.mapM fun d => segment s d false
  let space ← segment s ds false
  let sel : Selector := ⟨1,0x1001,label ++ "@" ++ (domain.map (· ++ ".")).getD "" ++ space⟩
  let digest := s.selectorHash sel
  let some bytes := s.accountLease digest | return none
  let r ← lookup bytes .malformed
  check (r.selector == sel && r.nameHash == digest)
  return resolveOwner s l a r

theorem lookup_eq (s : State) (l : Ledger) (a : Alias) :
    lookupAlias s l a = activeAlias s l a := by
  have tail (r : Lease) : (pure (resolveOwner s l a r) : Except Err (Option AccountId)) =
      if r.active s.nowMs && s.indexedOwner a == some r.owner &&
        s.rekeyOwner a == some r.owner && l.account r.owner then pure (some r.owner) else pure none := by
    rw [owner_eq]
    split <;> rfl
  simp only [lookupAlias,activeAlias,tail]
  <;> rfl

/-- The callback in the first pass resolves every alias before inspecting its
space. In the second pass it only inspects roster membership. -/
def alias (s : State) (l : Ledger) (a : AccountId) (x : Alias) : Except Err (Option DataSpaceId) := do
  if (← lookupAlias s l x) == some a && x.space != universal then return some x.space
  return none

abbrev Binding := DataSpaceId × List AccountId

def member (a : AccountId) (x : Binding) : Except Err (Option DataSpaceId) :=
  .ok (if x.1 != universal && x.2.contains a then some x.1 else none)

def walk (emit : α → Except Err (Option DataSpaceId)) :
    List α → Pair → Except Err Pair
  | [], slots => .ok slots
  | x::xs, slots => do
    let candidate ← emit x
    walk emit xs (match candidate with | some d => retain d slots | none => slots)

def finish (slots : Pair) : Except Err (Option DataSpaceId) :=
  if slots.1.isSome && slots.2.isSome then .error .policy else .ok slots.1

def hint (s : State) (l : Ledger) (a : AccountId) : Except Err (Option DataSpaceId) := do
  check (l.account a) .notFound
  let indexed := s.indexedAliases a
  let extra := (s.primaryAlias a).filter fun x => !indexed.contains x
  let slots ← walk (alias s l a) (indexed ++ extra.toList) (none,none)
  let slots ← match s.uaid a with
    | none => pure slots
    | some uid => walk (member a) (s.uaidBindings uid) slots
  finish slots

abbrev Step (α : Type) := α → List DataSpaceId → Except Err (ForInStep (List DataSpaceId))

def push (ds : List DataSpaceId) (d : Option DataSpaceId) : ForInStep (List DataSpaceId) :=
  .yield (match d with | none => ds | some x => x :: ds)

def Refines (emit : α → Except Err (Option DataSpaceId)) (f : Step α) :=
  ∀ x ds, f x ds = (emit x >>= fun d => .ok (push ds d))

theorem walk_eq {emit : α → Except Err (Option DataSpaceId)} {f : Step α}
    (ok : Refines emit f) (xs : List α) (ds : List DataSpaceId) (k : Pair → Except Err β) :
    (walk emit xs (smallest ds) >>= k) =
    (forIn xs ds f >>= fun out => k (smallest out)) := by
  induction xs generalizing ds with
  | nil => rw [List.forIn_nil]; rfl
  | cons x xs ih =>
    rw [List.forIn_cons,ok,walk]
    cases emit x with
    | error => rfl
    | ok d =>
      cases d with
      | none => exact ih ds
      | some y => exact ih (y::ds)

def aliasStep (s : State) (l : Ledger) (a : AccountId) : Step Alias := fun x ds => do
  if (← activeAlias s l x) == some a && x.space != universal then return .yield (x.space :: ds)
  return .yield ds

def rosterStep (a : AccountId) : Step Binding := fun (space,roster) ds => do
  if space != universal && roster.contains a then return .yield (space :: ds)
  return .yield ds

theorem alias_ok (s l a) : Refines (alias s l a) (aliasStep s l a) := by
  intro x ds
  simp only [alias,aliasStep,lookup_eq]
  cases activeAlias s l x with
  | error => rfl
  | ok u =>
    cases h : (u == some a && x.space != universal) <;>
      simp only [Bind.bind,Except.bind,h,Bool.false_eq_true,↓reduceIte] <;> rfl

theorem roster_ok (a) : Refines (member a) (rosterStep a) := by
  rintro ⟨d,roster⟩ ds
  cases h : (d != universal && roster.contains a) <;>
    simp only [member,rosterStep,h,Bool.false_eq_true,↓reduceIte] <;> rfl

def decideHint (ds : List DataSpaceId) : Except Err (Option DataSpaceId) := do
  check (ds.all fun x => some x == ds.head?)
  return ds.head?

def roster (s : State) (a : AccountId) (slots : Pair) : Except Err (Option DataSpaceId) := do
  let result ← match s.uaid a with
    | none => pure slots
    | some uid => walk (member a) (s.uaidBindings uid) slots
  finish result

def rosterList (s : State) (a : AccountId) (ds : List DataSpaceId) :
    Except Err (Option DataSpaceId) :=
  match s.uaid a with
    | some uid => forIn (s.uaidBindings uid) ds (rosterStep a) >>= decideHint
    | none => decideHint ds

theorem roster_eq (s a ds) : roster s a (smallest ds) = rosterList s a ds := by
  unfold roster rosterList
  have done : (fun xs => finish (smallest xs)) = decideHint :=
    funext fun xs => hintResult xs
  cases s.uaid a with
  | none => exact congrFun done ds
  | some uid =>
    change (walk _ _ _ >>= finish) = _
    rw [walk_eq (roster_ok a),done]

theorem hint_eq (s : State) (l : Ledger) (a : AccountId) :
    hint s l a = uniqueHint s l a := by
  have eq : uniqueHint s l a =
      (check (l.account a) .notFound >>= fun _ =>
        forIn (aliases s l a) [] (aliasStep s l a) >>= rosterList s a) := by
    unfold uniqueHint aliasStep rosterList rosterStep decideHint
    cases s.uaid a <;> rfl
  rw [eq]
  cases he : l.account a with
  | false => simp only [hint,he]; rfl
  | true =>
    have feeds : aliases s l a = s.indexedAliases a ++
        ((s.primaryAlias a).filter fun x => !(s.indexedAliases a).contains x).toList := by
      simp only [aliases,he,↓reduceIte]
    have walkOK := walk_eq (alias_ok s l a) (aliases s l a) [] (roster s a)
    simp only [roster_eq,feeds] at walkOK
    unfold hint
    rw [he,feeds]
    exact walkOK

#print axioms live_eq
#print axioms owner_eq
#print axioms lookup_eq
#print axioms walk_eq
#print axioms alias_ok
#print axioms roster_ok
#print axioms roster_eq
#print axioms hint_eq
end Fastpq.Security.DeployAliasScan
