import Iroha.Isi.Custody.LockBatch

/-! Consumption of one whole controlled-waterfall transcript. No ordinary payment accumulator
is written for LinkedFi or retained custody. The prepared balance agreement condition is
inherited from the numeric family's Core.move representation. -/
namespace Iroha.Isi.Custody.Locks.Batch
open Iroha.Isi.Asset
open Iroha.Isi.Asset.Numeric (W State Plan)

def current (w : W) (ag : Aggregate) : Except Err Unit := do
  for (k,expected) in ag.initial do check (w.ledger.amount k == expected)
  for c in ag.controls do
    check ((← Numeric.activeRecord w.fam.maintenance w.ledger c.source) == c.before)
  for p in ag.plans do
    let k := p.value
    check ((← RetailDay.prepareUsage w.ledger w.fam.retail k.source k.destination k.amount none) == k.retail)
  for r in ag.retail do check ((← RetailDay.usageFor w.fam.retail r.key) == r.before)
  let _ ← uidCheck w ag.plans

def applyLeg (p : TypedPlan) : Prog State Unit := do
  let k := p.value
  Numeric.settle k.source
  Numeric.settle k.destination
  let w ← view
  let rows ← readResult (match p.purpose with
    | .linkedFi => Numeric.applyChecks w k
    | .custody => EscrowNumeric.checks w .custody k
    | .payerReturn => EscrowNumeric.checks w .payerReturn k)
  require (Numeric.aligned w.ledger k) .policy
  move k.source k.destination k.amount
  modifyFam (Numeric.applyIndices w.ledger k rows)
  Numeric.observe k.source
  if k.source != k.destination then Numeric.observe k.destination

def persist (c : Asset.Batch.ControlUpdate) : Prog State Unit :=
  match c.after with
  | none => pure ()
  | some r => Numeric.updateControl c.source r

def body (ag : Aggregate) : Prog State Unit := do
  let _ ← Asset.Batch.mapProg applyLeg ag.plans
  let _ ← Asset.Batch.mapProg persist ag.controls
  let _ ← Asset.Batch.mapProg Numeric.putRetail ag.retail

def applyAggregate (a : AccountId) (i : EscrowNumeric.Identity) (ag : Aggregate) : Prog State Unit := do
  let h ← Numeric.read (EscrowNumeric.callIdentity i "controlled-lock-owner-waterfall-v1" a
    (ag.plans.map fun k => (k.value.source,k.value.destination,k.value.amount)))
  Numeric.read (fun w => current w ag)
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a h
    (ag.plans.map (Numeric.Plan.toTranscript ∘ TypedPlan.value)) (body ag)

def execute (a : AccountId) (i : EscrowNumeric.Identity) (es : List Entry) : Prog State Unit := do
  let plans ← Asset.Batch.mapProg prepare es
  let ag ← Numeric.read (fun w => aggregate w plans)
  applyAggregate a i ag

def Success (a : AccountId) (i : EscrowNumeric.Identity) (es : List Entry) (w v : W) : Prop :=
  ∃ ps m ag, Asset.Batch.ListSteps prepare es w ps m ∧ aggregate m ps = .ok ag ∧
    ∃ h, EscrowNumeric.callIdentity i "controlled-lock-owner-waterfall-v1" a
      (ag.plans.map fun k => (k.value.source,k.value.destination,k.value.amount)) m = .ok h ∧
      current m ag = .ok () ∧ Transcript.Wrapped Numeric.transcriptLens Numeric.maintenanceLens a h
        (ag.plans.map (Numeric.Plan.toTranscript ∘ TypedPlan.value)) (body ag) m () v

theorem execute_ok {a i es w v} : (execute a i es).run w = .ok ((),v) ↔ Success a i es w v := by
  isi_ok [execute,Success,Asset.Batch.mapProg_ok,applyAggregate,Numeric.read_ok,Transcript.wrap_ok]
  grind

theorem applyLeg_within (p : TypedPlan) : (applyLeg p).Within Effects.transfers := by
  unfold applyLeg
  effects [Numeric.settle_within Effects.transfers rfl rfl,readResult_within,Numeric.observe_within Effects.transfers rfl]

theorem body_within (ag : Aggregate) : (body ag).Within Effects.transfers := by
  have hp (c : Asset.Batch.ControlUpdate) : (persist c).Within Effects.transfers := by
    unfold persist
    split <;> effects [Numeric.updateControl_within Effects.transfers rfl rfl]
  unfold body
  effects [Asset.Batch.mapProg_within applyLeg_within,Asset.Batch.mapProg_within hp,
    Asset.Batch.mapProg_within (fun u => Numeric.mutate_within Effects.transfers rfl _)]

theorem execute_within (a i es) : (execute a i es).Within Effects.transfers := by
  unfold execute applyAggregate
  effects [Asset.Batch.mapProg_within prepare_within,Numeric.read_within,
    fun a h ds p => Transcript.wrap_within Numeric.transcriptLens Numeric.maintenanceLens a h ds p Effects.transfers rfl,
    body_within]

theorem conserved {a i es w v} (h : (execute a i es).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (execute_within ..).supply_eq rfl rfl rfl h

theorem rollback {a i es w e} (h : (execute a i es).run w = .error e) :
    Tx.apply [execute a i es] w = w := by
  apply Tx.atomic (e := e)
  change ((execute a i es).bind (fun _ => Prog.ret ())).run w = _
  rw [run_bind',h]

end Iroha.Isi.Custody.Locks.Batch
