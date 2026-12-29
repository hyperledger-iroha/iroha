import Iroha.Isi.Asset.BatchCommon
import Iroha.Isi.Privacy.SpartanContext

/-! The canonical verified KAGEMUSHA batch uses ambient scope resolution and rejects any
change to either registered bucket. Preparation, virtual balance aggregation, maintenance,
control updates and transcript publication use the shared numeric asset models. -/
namespace Iroha.Isi.Privacy.Spartan.Movement
open Iroha.Isi.Asset

abbrev Leg := AssetKey × AssetKey × Nat

def reserve (c : Numeric.Custody) (k : AssetKey) : Except Err Unit := do
  let index ← lookup (← c.kagemushaIndex k)
  let actual ← lookup (← c.kagemushaRegistrations index)
  check (actual == k)

def policies (w : Numeric.W) (src dst : AssetKey) (q : Nat) (release : Bool) :
    Except Err (AssetKey × AssetKey) := do
  let (s,t) ← Routing.transferKeys w.fam.routing w.ledger src dst
  let sp ← lookup (w.ledger.spec s.definition)
  check (s.definition == t.definition)
  Uid.activeBeneficial w.fam.uid s
  Uid.activeBeneficial w.fam.uid t
  Numeric.noPrivate w s
  let c := w.fam.custody
  check (c.games t.account).isNone
  check (sp.admits q) .spec
  if !release then Numeric.noKagemusha c s
  check (Numeric.transparent (w.fam.privacy s.definition) w.fam.maintenance.height)
  Numeric.usePolicy w s.definition [s,t] q
  Numeric.noSora c s
  check (!c.sccpRoutes.contains s.account)
  check (!c.sccpRoutes.contains t.account)
  Numeric.noFx c s
  Numeric.noFx c t
  check (!c.vaults t.account)
  if release then reserve c s
  Numeric.noNative c s
  return (s,t)

def prepare (a : AccountId) (release : Bool) (leg : Leg) : Prog Numeric.State Numeric.Plan := do
  let (src,dst,q) := leg
  let _ ← Numeric.read fun w => do
    let s ← Routing.resolve w.fam.routing w.ledger src
    if !release then check (Numeric.sourceAuthority w a s) .unauthorized
  let control ← Numeric.read fun w => Numeric.preAdmission w a src q (!release)
  Numeric.existing dst.account
  let (s,t) ← Numeric.read fun w => policies w src dst q release
  Numeric.settle s
  Numeric.settle t
  Numeric.read fun w => Numeric.finishPrepare w s t q control .payment none

def planLeg (p : Numeric.Plan) : Leg := ⟨p.source,p.destination,p.amount⟩

def identity (fallback : Nat → List Leg → Option Nat) (bytes : List UInt8)
    (plans : List Numeric.Plan) (w : Numeric.W) : Except Err Nat := do
  check (!bytes.isEmpty)
  if let some h := w.fam.callHash then return h
  lookup (fallback w.fam.transcript.fragments (plans.map planLeg)) .malformed

def persist (u : Batch.ControlUpdate) : Prog Numeric.State Unit :=
  match u.after with
  | none => pure ()
  | some r => Numeric.updateControl u.source r

def body (ag : Batch.Aggregate) : Prog Numeric.State Unit := do
  let _ ← Batch.mapProg (fun p => Numeric.applyPlan p true) ag.plans
  let _ ← Batch.mapProg persist ag.controls
  let _ ← Batch.mapProg Numeric.putRetail ag.retail

def applyBatch (fallback : Nat → List Leg → Option Nat) (bytes : List UInt8)
    (a : AccountId) (ag : Batch.Aggregate) : Prog Numeric.State Unit := do
  let call ← Numeric.read (identity fallback bytes ag.plans)
  let _ ← Numeric.read (fun w => Batch.current w ag)
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a call
    (ag.plans.map Numeric.Plan.toTranscript) (body ag)

def exec (fallback : Nat → List Leg → Option Nat) (bytes : List UInt8) (a : AccountId)
    (reserveKey : AssetKey) (release : Bool) (legs : List Leg) : Prog Numeric.State Unit := do
  require (!legs.isEmpty && decide (legs.length ≤ 2) && legs.all (fun (s,t,_) =>
    s.definition == reserveKey.definition && t.definition == reserveKey.definition &&
    (if release then s == reserveKey else s.account == a))) .policy
  let plans ← Batch.mapProg (prepare a release) legs
  let _ ← Numeric.read (fun w => check (plans.all (fun p => (w.fam.custody.bonds p.source.definition).isNone)))
  let ag ← Numeric.read (fun w => Batch.aggregate w plans)
  require (ag.plans.zip legs |>.all (fun (p,s,t,_) => p.source == s && p.destination == t)) .policy
  applyBatch fallback bytes a ag

theorem within (f b a k release xs) : (exec f b a k release xs).Within Effects.transfers := by
  let c := Effects.transfers
  have p (x : Leg) : (prepare a release x).Within c := by
    unfold prepare Numeric.existing
    effects [Numeric.read_within, Numeric.settle_within c rfl rfl]
  have persist (x : Batch.ControlUpdate) : (Movement.persist x).Within c := by
    unfold Movement.persist
    split
    · exact Prog.Within.pure _
    · exact Numeric.updateControl_within c rfl rfl _ _
  have bdy (ag : Batch.Aggregate) : (body ag).Within c := by
    unfold body
    effects [Batch.mapProg_within (fun p => Numeric.effects_apply c rfl rfl p true),
      Batch.mapProg_within persist, Batch.mapProg_within (fun u => Numeric.mutate_within c rfl _)]
  have ab (ag : Batch.Aggregate) : (applyBatch f b a ag).Within c := by
    unfold applyBatch
    effects [Numeric.read_within,Transcript.wrap_within _ _ _ _ _ _ c rfl (bdy ag)]
  unfold exec
  effects [Batch.mapProg_within p, Numeric.read_within, ab]

/-- Each successful batch preserves the sum of balances over a complete backed key set. -/
theorem conservative (h : (exec f b a k release xs).run w = .ok ((),w'))
    (hn : ks.Nodup) (hk : ∀ y ∈ touchedKeys ((exec f b a k release xs).trace w), y ∈ ks)
    (hb : w.ledger.Backed ks) (d : AssetDefId) : w'.ledger.total d ks = w.ledger.total d ks :=
  (within ..).total_eq rfl rfl rfl h hn hk hb d

end Iroha.Isi.Privacy.Spartan.Movement
