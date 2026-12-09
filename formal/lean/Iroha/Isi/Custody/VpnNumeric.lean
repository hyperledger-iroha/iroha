import Iroha.Isi.Custody.VpnBatch
import Iroha.Isi.Custody.LockBatchApply
import Iroha.Isi.Asset.BatchAtomic

/-! The typed VPN batch. Funding selects ordinary user-source checks and payment activity,
whereas settlement and refunds select native custody and retained UID activity for every leg.
The shared asset model assumes its prepared and cached balances represent the physical ledger. -/
namespace Iroha.Isi.Custody.Vpn.NumericBatch
open Iroha.Isi.Asset

def src (l : Leg) : AssetKey := ⟨l.src,l.asset,.global⟩
def dst (l : Leg) : AssetKey := ⟨l.dst,l.asset,.global⟩

def funding (a : AccountId) (l : Leg) : Prog Numeric.State Numeric.Plan := do
  let _ ← Numeric.read fun w => Numeric.resolvedOwner w a (src l)
  Numeric.prepare a (src l) (dst l) l.amount false (Numeric.existing l.dst) .payment none

def retained (a : AccountId) (l : Leg) : Prog Numeric.State Locks.Batch.TypedPlan := do
  let p ← EscrowNumeric.prepare .custody a (src l) (dst l) l.amount
  return ⟨.custody,p⟩

def supported (w : Numeric.W) (ps : List Numeric.Plan) : Except Err Unit := do
  for p in ps do Asset.check (w.fam.custody.bonds p.source.definition).isNone

def fund (a : AccountId) (i : EscrowNumeric.Identity) (legs : List Leg) : Prog Numeric.State Unit := do
  let ps ← Asset.Batch.mapProg (funding a) legs
  Numeric.read fun w => supported w ps
  let ag ← Numeric.read fun w => Asset.Batch.aggregate w ps
  let h ← Numeric.read (EscrowNumeric.callIdentity i "vpn-lease-funding" a
    (ag.plans.map fun p => (p.source,p.destination,p.amount)))
  Numeric.read fun w => Asset.Batch.current w ag
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a h
    (ag.plans.map Numeric.Plan.toTranscript) (Asset.Batch.Atomic.body ag)

def pay (a : AccountId) (i : EscrowNumeric.Identity) (legs : List Leg) : Prog Numeric.State Unit := do
  let ps ← Asset.Batch.mapProg (retained a) legs
  let ag ← Numeric.read fun w => Locks.Batch.aggregate w ps
  let h ← Numeric.read (EscrowNumeric.callIdentity i "vpn-lease-retained" a
    (ag.plans.map fun p => (p.value.source,p.value.destination,p.value.amount)))
  Numeric.read fun w => Locks.Batch.current w ag
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a h
    (ag.plans.map (Numeric.Plan.toTranscript ∘ Locks.Batch.TypedPlan.value)) (Locks.Batch.body ag)

def Funded (a : AccountId) (i : EscrowNumeric.Identity) (legs : List Leg) (w v : Numeric.W) : Prop :=
  ∃ ps m ag h, Asset.Batch.ListSteps (funding a) legs w ps m ∧ supported m ps = .ok () ∧ Asset.Batch.aggregate m ps = .ok ag ∧
    EscrowNumeric.callIdentity i "vpn-lease-funding" a (ag.plans.map fun p => (p.source,p.destination,p.amount)) m = .ok h ∧
    Asset.Batch.current m ag = .ok () ∧ Transcript.Wrapped Numeric.transcriptLens Numeric.maintenanceLens a h
      (ag.plans.map Numeric.Plan.toTranscript) (Asset.Batch.Atomic.body ag) m () v

def Paid (a : AccountId) (i : EscrowNumeric.Identity) (legs : List Leg) (w v : Numeric.W) : Prop :=
  ∃ ps m ag h, Asset.Batch.ListSteps (retained a) legs w ps m ∧ Locks.Batch.aggregate m ps = .ok ag ∧
    EscrowNumeric.callIdentity i "vpn-lease-retained" a (ag.plans.map fun p => (p.value.source,p.value.destination,p.value.amount)) m = .ok h ∧
    Locks.Batch.current m ag = .ok () ∧ Transcript.Wrapped Numeric.transcriptLens Numeric.maintenanceLens a h
      (ag.plans.map (Numeric.Plan.toTranscript ∘ Locks.Batch.TypedPlan.value)) (Locks.Batch.body ag) m () v

theorem fund_ok {a i legs w v} {u : Unit} : (fund a i legs).run w = .ok (u,v) ↔ Funded a i legs w v := by
  cases u; isi_ok [fund,Funded,Asset.Batch.mapProg_ok,Numeric.read_ok,Transcript.wrap_ok]; grind

theorem pay_ok {a i legs w v} {u : Unit} : (pay a i legs).run w = .ok (u,v) ↔ Paid a i legs w v := by
  cases u; isi_ok [pay,Paid,Asset.Batch.mapProg_ok,Numeric.read_ok,Transcript.wrap_ok]; grind

theorem funding_within (a l) : (funding a l).Within Effects.transfers := by
  unfold funding
  effects [Numeric.read_within,Numeric.prepare_within Effects.transfers rfl rfl _ _ _ _ _ _ _ _ (Numeric.read_within _ _)]

theorem retained_within (a l) : (retained a l).Within Effects.transfers := by
  unfold retained; effects [EscrowNumeric.prepare_within]

theorem atomic_body_within (ag : Asset.Batch.Aggregate) : (Asset.Batch.Atomic.body ag).Within Effects.transfers := by
  have hp (c : Asset.Batch.ControlUpdate) : (Asset.Batch.Atomic.persist c).Within Effects.transfers := by
    unfold Asset.Batch.Atomic.persist; split <;> effects [Numeric.updateControl_within Effects.transfers rfl rfl]
  unfold Asset.Batch.Atomic.body
  effects [Asset.Batch.mapProg_within (fun p => Numeric.effects_apply Effects.transfers rfl rfl p true),
    Asset.Batch.mapProg_within hp,Asset.Batch.mapProg_within (fun u => Numeric.mutate_within Effects.transfers rfl _)]

theorem fund_within (a i legs) : (fund a i legs).Within Effects.transfers := by
  unfold fund
  effects [Asset.Batch.mapProg_within (funding_within a),Numeric.read_within,
    fun a h ds p => Transcript.wrap_within Numeric.transcriptLens Numeric.maintenanceLens a h ds p Effects.transfers rfl,
    atomic_body_within]

theorem pay_within (a i legs) : (pay a i legs).Within Effects.transfers := by
  unfold pay
  effects [Asset.Batch.mapProg_within (retained_within a),Numeric.read_within,
    fun a h ds p => Transcript.wrap_within Numeric.transcriptLens Numeric.maintenanceLens a h ds p Effects.transfers rfl,
    Locks.Batch.body_within]

end Iroha.Isi.Custody.Vpn.NumericBatch
