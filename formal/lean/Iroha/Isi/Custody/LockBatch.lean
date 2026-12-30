import Iroha.Isi.Custody.EscrowNumeric
import Iroha.Isi.Asset.BatchCommon

/-! The controlled-waterfall aggregate in asset/controlled_waterfall.rs. Each stage keeps the
individual leg's UID activity and payer-return holding exemption. All debits, reserve floors
and grouped usage checks run on the complete ordered batch before any principal writes. -/
namespace Iroha.Isi.Custody.Locks.Batch
open Iroha.Isi.Asset
open Iroha.Isi.Asset.Numeric (W State Plan)

/-- The three kinds are selected by the authenticated lock and owner link. -/
inductive Purpose where
  | linkedFi | custody | payerReturn
  deriving DecidableEq

def Purpose.activity : Purpose → Uid.Activity
  | .linkedFi => .linkedFi
  | _ => .retainedCustody

structure Entry where
  purpose : Purpose
  source : AssetKey
  destination : AssetKey
  amount : Nat

structure TypedPlan where
  purpose : Purpose
  value : Plan

structure Aggregate where
  plans : List TypedPlan
  initial : List (AssetKey × Nat)
  controls : List Asset.Batch.ControlUpdate
  retail : List RetailDay.UsageUpdate

def pre (w : W) (e : Entry) : Except Err (Option Controls.Record × Option Controls.Record) := do
  check (e.amount != 0)
  if let some b := w.fam.custody.bonds e.source.definition then
    check (!b.flows.any Prod.fst)
    if b.frozen || (b.servicing && (b.flows.findSome? Prod.snd).any (· ≤ Numeric.txTime w.fam)) then
      check (e.purpose != .linkedFi && (w.fam.activity.indexedEscrows e.destination.account).any
        (fun row => row.any (fun r => r.definition == e.source.definition && r.custody == e.source.account)))
  Routing.authoritative w.fam.routing w.ledger e.source.definition
  let h ← Routing.sourceHint w.fam.routing w.ledger e.source
  let src ← Routing.resolve w.fam.routing w.ledger e.source h
  Numeric.noPrivate w src
  let before ← Numeric.activeRecord w.fam.maintenance w.ledger e.source
  let after ← Numeric.outbound w.fam.maintenance.controls.now e.amount before
  return (before,after)

def prepare (e : Entry) : Prog State TypedPlan := do
  let control ← Numeric.read (fun w => pre w e)
  let pair ← Numeric.read fun w => match e.purpose with
    | .linkedFi => do
      check (w.ledger.account e.destination.account) .notFound
      let (s,t) ← Numeric.checkMovement w e.source e.destination e.amount
      if s.scope == .global then
        let _ ← Routing.resolve w.fam.routing w.ledger s
      return (s,t)
    | .custody => EscrowNumeric.keys w .custody e.source e.destination e.amount
    | .payerReturn => EscrowNumeric.keys w .payerReturn e.source e.destination e.amount
  Numeric.settle pair.1
  Numeric.settle pair.2
  let p ← Numeric.read fun w => match e.purpose with
    | .linkedFi => Numeric.finishPrepare w pair.1 pair.2 e.amount control .linkedFi none
    | .custody => EscrowNumeric.plan w .custody pair.1 pair.2 e.amount control
    | .payerReturn => EscrowNumeric.plan w .payerReturn pair.1 pair.2 e.amount control
  return ⟨e.purpose,p⟩

def uidCheck (w : W) (ps : List TypedPlan) :=
  Uid.prepareMovements w.fam.uid w.fam.activity w.ledger (Numeric.txTime w.fam)
    (ps.map fun p => ⟨p.value.source,p.value.destination,p.value.amount,p.purpose.activity⟩)

structure Virtual where
  amount : AssetKey → Nat
  plans : List TypedPlan

def stage (w : W) (v : Virtual) (p : TypedPlan) : Except Err Virtual := do
  let k := p.value
  let before := v.amount k.source
  let after ← lookup (checkedSub before k.amount) .arithmetic
  let same := k.source == k.destination
  let dstBefore := if same then after else v.amount k.destination
  let dstAfter ← if same then pure before else lookup (checkedAdd dstBefore k.amount) .arithmetic
  let sp ← lookup (w.ledger.spec k.source.definition)
  check (sp.admits before && sp.admits after && sp.admits dstBefore && sp.admits dstAfter) .spec
  if p.purpose != .payerReturn then Numeric.holding w.fam.maintenance w.ledger k.destination dstAfter
  let values := if same then v.amount else replace (replace v.amount k.source after) k.destination dstAfter
  let k' := {k with
    delta := ⟨before,after,dstBefore,dstAfter⟩
    controlBefore := none
    controlAfter := none}
  return ⟨values,{p with value := k'} :: v.plans⟩

def aggregate (w : W) (ps : List TypedPlan) : Except Err Aggregate := do
  for p in ps do check (w.fam.custody.bonds p.value.source.definition).isNone
  let _ ← uidCheck w ps
  let plain := ps.map TypedPlan.value
  let initial := (Asset.Batch.allKeys plain).map (fun k => (k,w.ledger.amount k))
  let v ← ps.foldlM (stage w) ⟨w.ledger.amount,[]⟩
  for k in ((plain.map Plan.source).eraseDups.mergeSort (fun x y => Numeric.tokenKey x ≤ Numeric.tokenKey y)) do
    Numeric.moderation w.fam.custody k (v.amount k)
  for p in plain do Numeric.reserveFloor w.fam.custody w.ledger p.source (v.amount p.source)
  let cs ← plain.foldlM (fun gs p => Asset.Batch.accumulate gs (p.source.account,p.source.definition) p) []
  let cs := cs.mergeSort (fun a b => [a.key.1.id,a.key.2.id] ≤ [b.key.1.id,b.key.2.id])
  let controls ← cs.mapM (Asset.Batch.prepareControl w)
  let rs ← plain.foldlM (fun gs p => match p.retail with
    | none => pure gs
    | some u => Asset.Batch.accumulate gs u.key p) []
  let rs := rs.mergeSort (fun a b => Asset.Batch.usageOrder a.key ≤ Asset.Batch.usageOrder b.key)
  let usage ← rs.mapM (Asset.Batch.prepareRetail w)
  return ⟨v.plans.reverse,initial,controls,usage⟩

theorem stage_funded {w v p v'} (h : stage w v p = .ok v') :
    p.value.amount ≤ v.amount p.value.source := by
  unfold stage at h
  cases hq : checkedSub (v.amount p.value.source) p.value.amount with
  | none => simp [hq,lookup,Bind.bind,Except.bind] at h
  | some n => exact (checkedSub_eq_some.mp hq).1

theorem prepare_within (e : Entry) : (prepare e).Within Effects.transfers := by
  unfold prepare
  effects [Numeric.read_within,Numeric.settle_within Effects.transfers rfl rfl]

end Iroha.Isi.Custody.Locks.Batch
