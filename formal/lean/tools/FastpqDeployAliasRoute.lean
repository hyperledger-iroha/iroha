import FastpqDeployAliasScan

/-! The ambient branch selects a hint twice for the debit, before and
after receiver admission. The recipient can inherit a non-universal
source scope only after its own hint check. Scope selection for a
universal source bypasses the recipient's directory entirely. -/
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn transfer_destination_dataspace_for_source(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_numeric_asset_transfer_scope(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset/public_balance_scope.rs::fn bare_restricted_asset_home_dataspace_hint(
namespace Fastpq.Security.DeployAliasRoute
open Iroha Iroha.Isi.Asset Routing
open DeployAliasScan (hint hint_eq walk alias lookupAlias lookup_eq)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

private theorem bind_ok {r : Except Err α} {f : α → Except Err β} {x : β} :
    (r >>= f) = .ok x ↔ ∃ y, r = .ok y ∧ f y = .ok x := by
  cases r <;> simp [Bind.bind,Except.bind]

private theorem allSteps {emit : α → Except Err (Option DataSpaceId)}
    {xs : List α} {slots result} (ok : walk emit xs slots = .ok result) :
    ∀ x ∈ xs, ∃ d, emit x = .ok d := by
  induction xs generalizing slots with
  | nil => simp
  | cons x xs ih =>
    rw [walk] at ok
    obtain ⟨d,hit,tail⟩ := bind_ok.mp ok
    exact List.forall_mem_cons.mpr ⟨⟨d,hit⟩,ih tail⟩

theorem allAliases {s l a h} (ok : hint s l a = .ok h) :
    l.account a = true ∧ ∀ x ∈ aliases s l a, ∃ owner, activeAlias s l x = .ok owner := by
  unfold hint at ok
  obtain ⟨_,has,ok⟩ := bind_ok.mp ok
  obtain ⟨_,scan,_⟩ := bind_ok.mp ok
  have yes : l.account a = true := by simp [check] at has; exact has
  refine ⟨yes,?_⟩
  simp only [aliases,yes,↓reduceIte]
  intro x mem
  obtain ⟨_,got⟩ := allSteps scan x mem
  unfold alias at got
  obtain ⟨owner,hit,_⟩ := bind_ok.mp got
  exact ⟨owner,(lookup_eq ..).symm.trans hit⟩

def debit (s : State) (l : Ledger) (k : AssetKey) : Except Err (Option DataSpaceId) := do
  if let .dataspace d := k.scope then return ← explicitHint s d
  let r := route s
  if r.any (· != universal) then return r
  let _ ← lookup (l.spec k.definition)
  if s.restricted k.definition then
    if let some d := (← home s k.definition).filter (· != universal) then return some d
  return (← hint s l k.account).orElse (fun _ => r)

def credit (s : State) (l : Ledger) (k : AssetKey) : Except Err (Option DataSpaceId) := do
  if let .dataspace d := k.scope then return ← explicitHint s d
  let h ← hint s l k.account
  check ((route s).all (fun r => r == universal || h.all (· == r)))
  return h.orElse (fun _ => route s)

def destination (s : State) (l : Ledger) (src : Scope) (k : AssetKey) :
    Except Err (Option DataSpaceId) := do
  if let .dataspace d := src then
    if d == universal then return some universal
    let h ← credit s l k
    if k.scope != .global || h.any (· != universal) then return h
    return some d
  credit s l k

def pair (s : State) (l : Ledger) (src dst : AssetKey) : Except Err (AssetKey × AssetKey) := do
  authoritative s l src.definition
  let left ← resolve s l src (← debit s l src)
  let right ← resolve s l dst (← destination s l left.scope dst)
  return (left,right)

theorem debit_eq (s l k) : debit s l k = sourceHint s l k := by
  simp only [debit,sourceHint,hint_eq] <;> rfl

theorem destination_eq (s l src k) : destination s l src k = destinationFor s l src k := by
  have eq (t) : credit s l t = destinationHint s l t := by
    simp only [credit,destinationHint,hint_eq] <;> rfl
  simp only [destination,destinationFor,eq] <;> rfl

theorem pair_eq (s l src dst) : pair s l src dst = transferKeys s l src dst := by
  simp only [pair,transferKeys,debit_eq,destination_eq]

private theorem unitBind {β : Type} (f : PUnit → Except Err β) :
    (pure PUnit.unit >>= f) = f PUnit.unit := rfl

def NeedsSource (s : State) (k : AssetKey) :=
  k.scope = .global ∧ (route s).any (· != universal) = false ∧
    (s.restricted k.definition = true → ∀ ds, home s k.definition = .ok ds →
      ds.filter (· != universal) = none)

theorem debitScan {s l k h} (ok : debit s l k = .ok h) (need : NeedsSource s k) :
    ∃ d, hint s l k.account = .ok d ∧ h = d.orElse (fun _ => route s) := by
  obtain ⟨sc,rt,plain⟩ := need
  simp only [debit,sc,rt,Bool.false_eq_true,↓reduceIte] at ok
  try simp only [unitBind] at ok
  obtain ⟨_,_,ok⟩ := bind_ok.mp ok
  cases restr : s.restricted k.definition <;> simp only [restr,Bool.false_eq_true,↓reduceIte] at ok
  · repeat' obtain ⟨_,_,ok⟩ := bind_ok.mp ok
    cases ok
    exact ⟨_,by assumption,rfl⟩
  · obtain ⟨ds,get,ok⟩ := bind_ok.mp ok
    simp only [plain restr ds get] at ok
    repeat' obtain ⟨_,_,ok⟩ := bind_ok.mp ok
    cases ok
    exact ⟨_,by assumption,rfl⟩

theorem creditScan {s l src k h} (ok : destination s l src k = .ok h)
    (bare : k.scope = .global) (need : src ≠ .dataspace universal) :
    ∃ d, hint s l k.account = .ok d := by
  have fromCredit {x} (pass : credit s l k = .ok x) : ∃ d, hint s l k.account = .ok d := by
    simp only [credit,bare] at pass
    try simp only [unitBind] at pass
    obtain ⟨d,read,_⟩ := bind_ok.mp pass
    exact ⟨d,read⟩
  cases src with
  | global => exact fromCredit ok
  | dataspace x =>
    have ne : (x == universal) = false :=
      Bool.eq_false_iff.mpr fun h => need (by rw [beq_iff_eq.mp h])
    simp only [destination,ne,Bool.false_eq_true,↓reduceIte] at ok
    try simp only [unitBind] at ok
    obtain ⟨_,passed,_⟩ := bind_ok.mp ok
    exact fromCredit passed

theorem movement {w src dst q target}
    (ok : Numeric.checkMovement w src dst q = .ok target) :
    pair w.fam.routing w.ledger src dst = .ok target := by
  simp only [Numeric.checkMovement,bind_ok] at ok
  obtain ⟨⟨u,v⟩,hit,body⟩ := ok
  simp only [Pure.pure,Except.pure,Except.ok.injEq] at body
  repeat' obtain ⟨_,_,body⟩ := body
  rw [pair_eq]
  exact hit

theorem selected {s l src dst left right}
    (ok : pair s l src dst = .ok (left,right)) :
    ∃ a b, debit s l src = .ok a ∧ resolve s l src a = .ok left ∧
      destination s l left.scope dst = .ok b ∧ resolve s l dst b = .ok right := by
  simp only [pair,bind_ok,Pure.pure,Except.pure,Except.ok.injEq] at ok
  obtain ⟨_,_,a,u,_,v,b,x,_,y,eq⟩ := ok
  cases eq
  exact ⟨a,b,u,v,x,y⟩

#print axioms allAliases
#print axioms debit_eq
#print axioms destination_eq
#print axioms pair_eq
#print axioms debitScan
#print axioms creditScan
#print axioms movement
#print axioms selected
end Fastpq.Security.DeployAliasRoute
