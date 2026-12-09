import Iroha.Isi.Custody.SettlementAtomic
import Iroha.Isi.Custody.SettlementAsset
import Iroha.Isi.Custody.EscrowNumeric

/-! Atomic settlement checks both signed scopes, pre-debit reserves in sorted source order,
exact endpoint preservation after routing, and grouped transfer-control encodability. Funding
legs retain their distinct UID enrollment policy and never record a retail payment. -/
namespace Iroha.Isi.Custody.Settlement.Atomic
open Iroha.Isi.Asset
open Numeric (W Plan)

def keyOrder (k : AssetKey) : List Nat :=
  [k.account.id,k.definition.id,match k.scope with | .global => 0 | .dataspace d => d.id+1]

def resolvedValid (ls : List Leg) : Bool :=
  ls.length ≤ 255 && ls.all (fun l => l.amount != 0 && l.source.account != l.destination.account &&
    l.source.definition == l.destination.definition && l.source.scope == l.destination.scope) &&
  increasing (fun l => keyOrder l.source ++ [l.destination.account.id]) ls

/-- Checked per-source sums of every ordinary and funding leg, in their signed order. -/
def sums (w : W) : List Leg → Budget → Except Err Budget
  | [], totals => .ok totals
  | l :: ls, totals => do
    AssetPair.publicScope w l.source
    AssetPair.publicScope w l.destination
    let total ← lookup (checkedAdd (totals l.source) l.amount) .arithmetic
    sums w ls (replace totals l.source total)

/-- Each distinct source must already hold its complete outbound sum, before any movement. -/
def covered (w : W) (totals : Budget) : List AssetKey → Except Err Unit
  | [] => .ok ()
  | s :: rest => do
    let before ← lookup (w.ledger.bal s) .arithmetic
    let after ← lookup (checkedSub before (totals s)) .arithmetic
    Numeric.moderation w.fam.custody s after
    Numeric.reserveFloor w.fam.custody w.ledger s after
    covered w totals rest

def sourceKeys (ls : List Leg) : List AssetKey :=
  (ls.map Leg.source).eraseDups.mergeSort (fun a b => decide (keyOrder a ≤ keyOrder b))

def checkedBudget (w : W) (ls : List Leg) : Except Err Budget := do
  let totals ← sums w ls (fun _ => 0)
  covered w totals (sourceKeys ls)
  return totals

def fundingPolicies (w : W) (l : Leg) : Except Err (AssetKey × AssetKey) := do
  let (s,t) ← AssetPair.scopedKeys w l
  let spec ← lookup (w.ledger.spec s.definition)
  check (s.definition == t.definition)
  EscrowNumeric.enrollment w .funding s t
  Numeric.noPrivate w s
  let c := w.fam.custody
  check (c.games t.account).isNone
  check (spec.admits l.amount) .spec
  Numeric.noKagemusha c s
  check (Numeric.transparent (w.fam.privacy s.definition) w.fam.maintenance.height)
  Numeric.usePolicy w s.definition [s,t] l.amount
  Numeric.noSora c s
  check (!c.sccpRoutes.contains s.account)
  check (!c.sccpRoutes.contains t.account)
  Numeric.noFx c s
  Numeric.noFx c t
  check (!c.vaults t.account)
  let native ← if s.scope == .global then Routing.resolve w.fam.routing w.ledger s else pure s
  Numeric.noNative c native
  return (s,t)

def prepareFunding (l : Leg) : Prog Numeric.State Plan := do
  let cs ← Numeric.read (fun w => AssetPair.preAdmission w l)
  Numeric.existing l.destination.account
  let (s,t) ← Numeric.read (fun w => fundingPolicies w l)
  Numeric.settle s
  Numeric.settle t
  Numeric.read (fun w => Numeric.finishPrepare w s t l.amount cs .payment none)

def exactPlan (fund : Bool) (l : Leg) : Prog Numeric.State Plan := do
  let p ← if fund then prepareFunding l else AssetPair.prepare l
  require (p.source == l.source && p.destination == l.destination) .policy
  pure p

abbrev EncodeControls := Controls.Store → Option (List UInt8)

def controlStores (enc : EncodeControls) (ag : Batch.Aggregate) (w : W) : Except Err Unit := do
  let mut seen : List (AccountId × Controls.Store) := []
  for c in ag.controls do
    if let some r := c.after then
      let account := c.source.account
      let prev ← match (seen.find? (fun e => e.1 == account)).map Prod.snd with
        | some x => pure x
        | none => Controls.decodeStore (w.fam.maintenance.controls.raw account)
      let next := Controls.update prev r
      if !next.isEmpty then
        check (Controls.canonical next)
        let _ ← lookup (enc next) .malformed
      seen := (account,next) :: seen

def plans (enc : EncodeControls) (ordinary funding : List Leg) : Prog Numeric.State Batch.Aggregate := do
  require (resolvedValid ordinary) .policy
  let _ ← Numeric.read (fun w => checkedBudget w (ordinary ++ funding))
  let x ← Batch.mapProg (exactPlan false) ordinary
  let y ← Batch.mapProg (exactPlan true) funding
  let ag ← Numeric.read (fun w => Batch.aggregate w (x ++ y))
  Numeric.read (controlStores enc ag)
  pure ag

def Plans (enc : EncodeControls) (ordinary funding : List Leg) (w : W) (ag : Batch.Aggregate) (v : W) : Prop :=
  resolvedValid ordinary ∧ ∃ budget, checkedBudget w (ordinary ++ funding) = .ok budget ∧
  ∃ x m, Batch.ListSteps (exactPlan false) ordinary w x m ∧
  ∃ y, Batch.ListSteps (exactPlan true) funding m y v ∧ Batch.aggregate v (x ++ y) = .ok ag ∧
    controlStores enc ag v = .ok ()

theorem plans_ok (enc x y w ag v) : (plans enc x y).run w = .ok (ag,v) ↔ Plans enc x y w ag v := by
  isi_ok [plans,Plans,Numeric.read_ok,Batch.mapProg_ok]
  grind

theorem plans_within (enc x y) : (plans enc x y).Within Effects.transfers := by
  have funding (l) : (prepareFunding l).Within Effects.transfers := by
    unfold prepareFunding Numeric.existing
    effects [Numeric.read_within,Numeric.settle_within Effects.transfers rfl rfl]
  have ex (b l) : (exactPlan b l).Within Effects.transfers := by
    cases b <;> unfold exactPlan <;> simp <;> effects [funding,AssetPair.prepare_within]
  unfold plans
  effects [Numeric.read_within,Batch.mapProg_within (ex false),Batch.mapProg_within (ex true)]

end Iroha.Isi.Custody.Settlement.Atomic
