import Iroha.Isi.Asset.NumericState

/-! Atomic batch aggregation replays debits and credits against a virtual balance map before
committing any principal movement. Control grouping uses account/definition, DAY grouping
uses definition/data space/identity/day. Canonical ID representatives follow Rust key order. -/

namespace Iroha.Isi.Asset.Batch
open Numeric (Plan W activeRecord outbound holding)

structure ControlUpdate where
  source : AssetKey
  before : Option Controls.Record
  after : Option Controls.Record

structure Aggregate where
  plans : List Plan
  initial : List (AssetKey × Nat)
  controls : List ControlUpdate
  retail : List RetailDay.UsageUpdate

def allKeys (ps : List Plan) : List AssetKey :=
  (ps.flatMap fun p => [p.source,p.destination]).eraseDups

def uidLegs (ps : List Plan) : List Uid.Movement :=
  ps.map (fun p => ⟨p.source,p.destination,p.amount,.payment⟩)

def uidCheck (w : W) (ps : List Plan) : Except Err (List Uid.Usage) :=
  Uid.prepareMovements w.fam.uid w.fam.activity w.ledger (Numeric.txTime w.fam) (uidLegs ps)

structure Virtual where
  amount : AssetKey → Nat
  /-- Reversed until the batch has been checked. -/
  plans : List Plan

def stage (w : W) (v : Virtual) (p : Plan) : Except Err Virtual := do
  let before := v.amount p.source
  let fromAfter ← lookup (checkedSub before p.amount) .arithmetic
  let dstBefore := if p.source = p.destination then fromAfter else v.amount p.destination
  let dstAfter ← if p.source = p.destination then pure before
    else lookup (checkedAdd dstBefore p.amount) .arithmetic
  let sp ← lookup (w.ledger.spec p.source.definition)
  check (sp.admits before) .spec
  check (sp.admits fromAfter) .spec
  check (sp.admits dstBefore) .spec
  check (sp.admits dstAfter) .spec
  holding w.fam.maintenance w.ledger p.destination dstAfter
  let amount := if p.source = p.destination then v.amount
    else replace (replace v.amount p.source fromAfter) p.destination dstAfter
  let next := {p with
    delta := ⟨before,fromAfter,dstBefore,dstAfter⟩
    controlBefore := none
    controlAfter := none}
  return ⟨amount, next :: v.plans⟩

structure Total (K : Type) where
  key : K
  source : AssetKey
  q : Nat

def accumulate [DecidableEq K] (gs : List (Total K)) (k : K) (p : Plan) : Except Err (List (Total K)) := do
  let old := gs.find? (fun g => g.key == k)
  let q ← lookup (checkedAdd ((old.map Total.q).getD 0) p.amount) .arithmetic
  return ⟨k, (old.map Total.source).getD p.source, q⟩ :: gs.filter (fun g => g.key != k)

def prepareControl (w : W) (group : Total (AccountId × AssetDefId)) : Except Err ControlUpdate := do
  let before ← activeRecord w.fam.maintenance w.ledger group.source
  let after ← outbound w.fam.maintenance.controls.now group.q before
  return ⟨group.source,before,after⟩

def prepareRetail (w : W) (group : Total RetailDay.UsageKey) : Except Err RetailDay.UsageUpdate := do
  let update ← lookup (← RetailDay.prepareUsage w.ledger w.fam.retail group.source group.source group.q none) .policy
  check (update.key == group.key)
  return update

def usageOrder (u : RetailDay.UsageKey) : List Nat := [u.definition.id,u.space.id,u.identity,u.day]

def aggregate (w : W) (ps : List Plan) : Except Err Aggregate := do
  -- ensure_admits_bond_units uses no purpose tag for transaction_user.
  let _ ← uidCheck w ps
  let keys := allKeys ps
  let initial := keys.map (fun k => (k,w.ledger.amount k))
  let v ← ps.foldlM (stage w) ⟨w.ledger.amount,[]⟩
  for k in ((ps.map Plan.source).eraseDups.mergeSort (fun x y => Numeric.tokenKey x ≤ Numeric.tokenKey y)) do
    Numeric.moderation w.fam.custody k (v.amount k)
  for p in ps do
    Numeric.reserveFloor w.fam.custody w.ledger p.source (v.amount p.source)
  let cs ← ps.foldlM (fun gs p => accumulate gs (p.source.account,p.source.definition) p) []
  let cs := cs.mergeSort (fun a b => [a.key.1.id,a.key.2.id] ≤ [b.key.1.id,b.key.2.id])
  let controls ← cs.mapM (prepareControl w)
  let rs ← ps.foldlM (fun gs p => match p.retail with
    | none => pure gs
    | some u => accumulate gs u.key p) []
  let rs := rs.mergeSort (fun a b => usageOrder a.key ≤ usageOrder b.key)
  let usage ← rs.mapM (prepareRetail w)
  return ⟨v.plans.reverse,initial,controls,usage⟩

def current (w : W) (ag : Aggregate) : Except Err Unit := do
  for (k,expected) in ag.initial do check (w.ledger.amount k == expected)
  for c in ag.controls do check ((← activeRecord w.fam.maintenance w.ledger c.source) == c.before)
  for p in ag.plans do
    check ((← RetailDay.prepareUsage w.ledger w.fam.retail p.source p.destination p.amount none) == p.retail)
  for r in ag.retail do check ((← RetailDay.usageFor w.fam.retail r.key) == r.before)
  let _ ← uidCheck w ag.plans

/-- Checked subtraction prevents overspending the virtual source even across repeated legs. -/
theorem stage_funded {w v p v'} (h : stage w v p = .ok v') : p.amount ≤ v.amount p.source := by
  unfold stage at h
  cases hq : checkedSub (v.amount p.source) p.amount with
  | none => simp [hq, lookup, Bind.bind, Except.bind] at h
  | some n => exact (checkedSub_eq_some.1 hq).1

end Iroha.Isi.Asset.Batch
