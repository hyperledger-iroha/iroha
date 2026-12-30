import Iroha.Isi.Custody.SettlementAtomicPlans

/-! One transaction transcript covers ordinary payments and all conditional funding legs.
Funding cells use the native funding enrollment rule again at exact prepared consumption. -/
namespace Iroha.Isi.Custody.Settlement.Atomic
open Iroha.Isi.Asset
open Numeric (W Plan)

def applyFunding (p : Plan) : Prog Numeric.State Unit := do
  Numeric.settle p.source
  Numeric.settle p.destination
  let w ← view
  let rows ← readResult (EscrowNumeric.checks w .funding p)
  require (Numeric.aligned w.ledger p) .policy
  move p.source p.destination p.amount
  modifyFam (Numeric.applyIndices w.ledger p rows)
  Numeric.observe p.source
  if p.source != p.destination then Numeric.observe p.destination

def applyAll (ordinaryCount : Nat) (ag : Batch.Aggregate) : Prog Numeric.State Unit := do
  let _ ← Batch.mapProg (fun p => Numeric.applyPlan p true) (ag.plans.take ordinaryCount)
  let _ ← Batch.mapProg applyFunding (ag.plans.drop ordinaryCount)
  let _ ← Batch.mapProg AssetPair.persistControl ag.controls
  let _ ← Batch.mapProg Numeric.putRetail ag.retail

def batch (enc : EncodeControls) (a : AccountId) (ls funds : List Leg) : Prog Numeric.State Unit := do
  let ag ← plans enc ls funds
  let w ← view
  let call ← expect w.fam.callHash .notFound
  Numeric.read (fun n => Batch.current n ag)
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a call (ag.plans.map Numeric.Plan.toTranscript)
    (applyAll ls.length ag)

def BatchSuccess (ec : EncodeControls) (a : AccountId) (ls fs : List Leg) (w v : W) : Prop :=
  ∃ ag m, Plans ec ls fs w ag m ∧ ∃ call, m.fam.callHash = some call ∧ Batch.current m ag = .ok () ∧
    Transcript.Wrapped Numeric.transcriptLens Numeric.maintenanceLens a call (ag.plans.map Numeric.Plan.toTranscript)
      (applyAll ls.length ag) m () v

theorem batch_ok (c a ls fs w v) {u : Unit} : (batch c a ls fs).run w = .ok (u,v) ↔
    BatchSuccess c a ls fs w v := by
  cases u
  isi_ok [batch,BatchSuccess,plans_ok,Numeric.read_ok,Transcript.wrap_ok]
  grind

theorem applyFunding_within (p) : (applyFunding p).Within Effects.transfers := by
  unfold applyFunding
  effects [Numeric.settle_within Effects.transfers rfl rfl,readResult_within,Numeric.observe_within Effects.transfers rfl]

theorem applyAll_within (n ag) : (applyAll n ag).Within Effects.transfers := by
  have persist (c : Batch.ControlUpdate) : (AssetPair.persistControl c).Within Effects.transfers := by
    unfold AssetPair.persistControl
    split
    · exact Numeric.updateControl_within Effects.transfers rfl rfl _ _
    · exact Prog.Within.pure _
  unfold applyAll
  effects [Batch.mapProg_within (fun p => Numeric.effects_apply Effects.transfers rfl rfl p true),
    Batch.mapProg_within applyFunding_within,Batch.mapProg_within persist,
    Batch.mapProg_within (fun _ => Numeric.mutate_within Effects.transfers rfl _)]

theorem batch_within (ec a ls fs) : (batch ec a ls fs).Within Effects.transfers := by
  unfold batch
  effects [plans_within,Numeric.read_within,fun a h ds body => Transcript.wrap_within Numeric.transcriptLens
    Numeric.maintenanceLens a h ds body Effects.transfers rfl,applyAll_within]

end Iroha.Isi.Custody.Settlement.Atomic
