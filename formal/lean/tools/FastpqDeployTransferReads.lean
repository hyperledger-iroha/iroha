import FastpqDeployDirectoryRead

/-! Exact placement of the debit and credit scans, including the
universal-source shortcut. The joined program threads one read state
through the two calls. The intermediate ledger is the result of receiver
admission, with its own account membership. -/
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::let reuse_source = !created && scope_policy == NumericAssetTransferScopePolicy::Ambient;
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::let resolved_source_id = match authorized_source {
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn transfer_destination_dataspace_for_source(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_numeric_asset_transfer_scope(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset/public_balance_scope.rs::fn bare_restricted_asset_home_dataspace_hint(
namespace Fastpq.Security.DeployTransferReads
open Iroha Iroha.Isi.Asset Routing
open DeployReadProgram
open DeployAliasStore (Store install)
open DeployDirectoryRead (hint eraseHint)
set_option maxHeartbeats 1400000
set_option maxRecDepth 16384

def debit (s : State) (x : Store) (l : Ledger) (k : AssetKey) : Program (Option DataSpaceId) := do
  let t := install s x
  if let .dataspace d := k.scope then return ← done (explicitHint t d)
  let r := route t
  if r.any (· != universal) then return r
  let _ ← done (lookup (l.spec k.definition))
  if t.restricted k.definition then
    if let some d := (← done (home t k.definition)).filter (· != universal) then return some d
  return (← hint s x l k.account).orElse (fun _ => r)

def credit (s : State) (x : Store) (l : Ledger) (k : AssetKey) : Program (Option DataSpaceId) := do
  let t := install s x
  if let .dataspace d := k.scope then return ← done (explicitHint t d)
  let h ← hint s x l k.account
  done (check ((route t).all (fun r => r == universal || h.all (· == r))))
  return h.orElse (fun _ => route t)

def destination (s : State) (x : Store) (l : Ledger) (src : Scope) (k : AssetKey) :
    Program (Option DataSpaceId) := do
  if let .dataspace d := src then
    if d == universal then return some universal
    let h ← credit s x l k
    if k.scope != .global || h.any (· != universal) then return h
    return some d
  credit s x l k

def pair (s : State) (x : Store) (l : Ledger) (src dst : AssetKey) :
    Program (AssetKey × AssetKey) := do
  let t := install s x
  done (authoritative t l src.definition)
  let left ← done (resolve t l src (← debit s x l src))
  let right ← done (resolve t l dst (← destination s x l left.scope dst))
  return (left,right)

private theorem eraseIf (c : Prop) [Decidable c] (p q : Program α) :
    erase (if c then p else q) = if c then erase p else erase q := by split <;> rfl

theorem eraseDebit (s x l k) : erase (debit s x l k) =
    DeployAliasRoute.debit (install s x) l k := by
  cases e : k.scope <;>
    simp only [debit,DeployAliasRoute.debit,e,erase_bind,erase_pure,erase_done,eraseHint,eraseIf]
  repeat' first | rfl | (apply congrArg; funext _) | (apply ite_congr rfl <;> intro)
  rename_i v
  cases v.filter (· != universal)
  all_goals simp only [erase_bind,erase_pure,eraseHint] <;> rfl

theorem eraseCredit (s x l k) : erase (credit s x l k) =
    DeployAliasRoute.credit (install s x) l k := by
  cases e : k.scope <;>
    simp only [credit,DeployAliasRoute.credit,e,erase_bind,erase_pure,erase_done,eraseHint]
  all_goals rfl

theorem eraseDestination (s x l src k) : erase (destination s x l src k) =
    DeployAliasRoute.destination (install s x) l src k := by
  cases src <;>
    simp only [destination,DeployAliasRoute.destination,erase_bind,erase_pure,eraseCredit,eraseIf]
  all_goals rfl

theorem erasePair (s x l src dst) : erase (pair s x l src dst) =
    DeployAliasRoute.pair (install s x) l src dst := by
  simp only [pair,DeployAliasRoute.pair,erase_bind,erase_pure,erase_done,eraseDebit,eraseDestination]

/-- The user source has already been resolved without a hint. A global
key or an absent hint permits the first reuse. -/
def early (s : State) (l : Ledger) (src initial : AssetKey) (h : Option DataSpaceId) :
    Except Err AssetKey :=
  if h.isNone || initial.scope == .global then .ok initial else resolve s l src h

theorem early_eq {s l src initial} (base : resolve s l src none = .ok initial)
    (h : Option DataSpaceId) : early s l src initial h = resolve s l src h := by
  unfold early
  cases h with
  | none => exact base.symm
  | some d =>
    simp only [Option.isNone_some,Bool.false_or,beq_iff_eq]
    split
    · rename_i gl
      cases restr : s.restricted src.definition with
      | false =>
        unfold resolve at base ⊢
        rw [restr] at base ⊢
        exact base.symm
      | true =>
        unfold resolve at base
        simp only [restr,↓reduceIte,bind,Except.bind,pure,Except.pure] at base
        repeat' first | split at base | contradiction | cases base; cases gl
    · rfl

/-- When receiver admission creates no account, Rust omits the second
authority-route check and reuses the debit key. The repeated debit hint
still runs and can stop the transfer before the credit lookup. -/
def reuse (s : State) (x : Store) (l : Ledger) (src dst cached : AssetKey) :
    Program (AssetKey × AssetKey) := do
  let _ ← debit s x l src
  let right ← done (resolve (install s x) l dst (← destination s x l cached.scope dst))
  return (cached,right)

theorem reused {s x l src dst h cached left right}
    (start : install s x = s)
    (hinted : DeployAliasRoute.debit s l src = .ok h)
    (saved : resolve s l src h = .ok cached)
    (keys : DeployAliasRoute.pair s l src dst = .ok (left,right)) :
    cached = left ∧ erase (reuse s x l src dst cached) = .ok (left,right) := by
  obtain ⟨a,b,read,chosen,credit,paid⟩ := DeployAliasRoute.selected keys
  rw [hinted] at read
  cases read
  rw [saved] at chosen
  cases chosen
  refine ⟨rfl,?_⟩
  simp only [reuse,erase_bind,erase_done,erase_pure,eraseDebit,eraseDestination,start,hinted,credit]
  simp only [bind,Except.bind,paid]
  <;> rfl

/-- Concatenate the SNS reads of the two successful stages. The other
guards and metered work between them belong to the admission premise. -/
def stages (s t : State) (x : Store) (l m : Ledger) (src dst initial : AssetKey) :
    Program (Option DataSpaceId × AssetKey × AssetKey × AssetKey) := do
  let h ← debit s x l src
  let k ← done (early (install s x) l src initial h)
  (if l.account dst.account then reuse t x m src dst k else pair t x m src dst) >>=
    fun keys => pure (h,k,keys)

theorem resolved {s t x l m src dst initial h k left right}
    (start : install s x = s) (after : install t x = t)
    (base : resolve s l src none = .ok initial)
    (hinted : DeployAliasRoute.debit s l src = .ok h)
    (saved : resolve s l src h = .ok k)
    (same : l.account dst.account = true → t = s ∧ m = l)
    (keys : DeployAliasRoute.pair t m src dst = .ok (left,right)) :
    erase (stages s t x l m src dst initial) = .ok (h,k,left,right) ∧
    (l.account dst.account = true → k = left) := by
  have finish : erase (if l.account dst.account then reuse t x m src dst k else pair t x m src dst) =
      .ok (left,right) ∧ (l.account dst.account = true → k = left) := by
    split
    · rename_i existing
      obtain ⟨rfl,rfl⟩ := same existing
      have eq := reused start hinted saved keys
      exact ⟨eq.2,fun _ => eq.1⟩
    · exact ⟨by rw [erasePair,after,keys],fun h => by contradiction⟩
  refine ⟨?_,finish.2⟩
  simp only [stages,erase_bind,erase_done,erase_pure,eraseDebit,start,hinted,early_eq base]
  simp only [bind,Except.bind,saved,finish.1]
  <;> rfl

#print axioms eraseDebit
#print axioms eraseCredit
#print axioms eraseDestination
#print axioms erasePair
#print axioms early_eq
#print axioms reused
#print axioms resolved
end Fastpq.Security.DeployTransferReads
