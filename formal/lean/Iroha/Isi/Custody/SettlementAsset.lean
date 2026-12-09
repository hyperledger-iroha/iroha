import Iroha.Isi.Asset.BatchCommon
import Iroha.Isi.Asset.NumericPrepare
import Iroha.Isi.Custody.SettlementPair

/-! Explicit-bilateral asset admission. The transaction-user batch entry point uses ambient
routing and requires a transaction call hash. Bilateral settlement and repo instead preserve the
consented scope, admit existing recipients, and can use a typed-purpose transcript identity.
Preparation settles maintenance at both ends, even on the first validation pass. -/

namespace Iroha.Isi.Custody.Settlement.AssetPair
open Iroha.Isi.Asset
open Numeric (Plan W)
open Settlement (Leg)

def scopeHint : Scope → Option DataSpaceId
  | .global => none
  | .dataspace d => some d

def publicScope (w : W) (k : AssetKey) : Except Err Unit := do
  let r := w.fam.routing
  let _ ← Asset.lookup (w.ledger.spec k.definition)
  Asset.check (r.txRoute == r.worldRoute)
  match r.restricted k.definition, k.scope with
  | false, .global => Asset.check (r.txRoute.all (· == Routing.universal))
  | true, .dataspace d =>
    Asset.check (d != Routing.universal)
    let h := (← Routing.home r k.definition).filter (· != Routing.universal)
    Asset.check (h.all (· == d))
    Asset.check (r.txRoute.all (fun x => x == Routing.universal || x == d))
  | _, _ => throw .policy

def scopedKeys (w : W) (l : Leg) : Except Err (AssetKey × AssetKey) := do
  Asset.check (l.source.scope == l.destination.scope)
  publicScope w l.source
  let r := w.fam.routing
  let hint := scopeHint l.source.scope
  let s ← Routing.resolve r w.ledger l.source hint
  let t ← Routing.resolve r w.ledger l.destination hint
  return (s,t)

def preAdmission (w : W) (l : Leg) : Except Err (Option Controls.Record × Option Controls.Record) := do
  Asset.check (l.amount != 0)
  Asset.check (Numeric.bondMovable (w.fam.custody.bonds l.source.definition) (Numeric.txTime w.fam))
  let s ← Routing.resolve w.fam.routing w.ledger l.source (scopeHint l.source.scope)
  Numeric.noPrivate w s
  let before ← Numeric.activeRecord w.fam.maintenance w.ledger l.source
  let after ← Numeric.outbound w.fam.maintenance.controls.now l.amount before
  return (before,after)

def legPolicies (w : W) (l : Leg) : Except Err (AssetKey × AssetKey) := do
  let (s,t) ← scopedKeys w l
  let sp ← Asset.lookup (w.ledger.spec s.definition)
  Asset.check (s.definition == t.definition)
  Uid.activeBeneficial w.fam.uid s
  Uid.activeBeneficial w.fam.uid t
  Numeric.noPrivate w s
  let c := w.fam.custody
  Asset.check (c.games t.account).isNone
  Asset.check (sp.admits l.amount) .spec
  Numeric.noKagemusha c s
  Asset.check (Numeric.transparent (w.fam.privacy s.definition) w.fam.maintenance.height)
  Numeric.usePolicy w s.definition [s,t] l.amount
  Numeric.noSora c s
  Asset.check (!c.sccpRoutes.contains s.account)
  Asset.check (!c.sccpRoutes.contains t.account)
  Numeric.noFx c s
  Numeric.noFx c t
  Asset.check (!c.vaults t.account)
  Numeric.noNative c s
  return (s,t)

def prepare (l : Leg) : Prog Numeric.State Plan := do
  let controls ← Numeric.read fun w => preAdmission w l
  Numeric.existing l.destination.account
  let (s,t) ← Numeric.read fun w => legPolicies w l
  Numeric.settle s
  Numeric.settle t
  Numeric.read fun w => Numeric.finishPrepare w s t l.amount controls .payment none

def Prepared (l : Leg) (w : W) (p : Plan) (v : W) : Prop :=
  ∃ controls s t m, preAdmission w l = .ok controls ∧ w.ledger.account l.destination.account ∧
    legPolicies w l = .ok (s,t) ∧ (Numeric.settle s).run w = .ok ((),m) ∧
    (Numeric.settle t).run m = .ok ((),v) ∧
    Numeric.finishPrepare v s t l.amount controls .payment none = .ok p

theorem prepare_ok (l w p v) : (prepare l).run w = .ok (p,v) ↔ Prepared l w p v := by
  unfold prepare Numeric.existing Prepared
  isi_ok [Numeric.read_ok, Prod.exists]
  simp only [Asset.check]
  split <;> grind

def both (x y : Leg) : Prog Numeric.State (Plan × Plan) := do
  let a ← prepare x
  let b ← prepare y
  require (a.source.definition != b.source.definition) .policy
  pure (a,b)

def Both (x y : Leg) (w : W) (p : Plan × Plan) (v : W) : Prop :=
  ∃ m, Prepared x w p.1 m ∧ Prepared y m p.2 v ∧ p.1.source.definition ≠ p.2.source.definition

theorem both_ok (x y w p v) : (both x y).run w = .ok (p,v) ↔ Both x y w p v := by
  cases p
  isi_ok [both,Both,prepare_ok,bne_iff_ne]
  grind

inductive Tag where | repo | settlement deriving DecidableEq

/-- The direct execution and typed movement hashes are computed from the header and fragment
position, optional entrypoint, purpose, exact binding, authority, and canonical movement list. -/
structure Identity where
  headerHash : Nat
  entrypoint : Option UInt64
  directHash : Nat → UInt64 → UInt64 → Nat
  movementHash : Nat → Tag → List UInt8 → AccountId → List Leg → Option Nat

def planLeg (p : Plan) : Leg := ⟨p.source,p.destination,p.amount⟩

def transcriptId (env : Identity) (tag : Tag) (bindBytes : List UInt8) (a : AccountId)
    (ps : List Plan) (w : W) : Except Err Nat := do
  Asset.check (!bindBytes.isEmpty)
  if let some call := w.fam.callHash then return call
  let limit := 2^64-1
  let direct := env.directHash env.headerHash (min limit w.fam.transcript.fragments).toUInt64
    (env.entrypoint.getD 0xffffffffffffffff)
  Asset.lookup (env.movementHash direct tag bindBytes a (ps.map planLeg)) .malformed

def persistControl (c : Batch.ControlUpdate) : Prog Numeric.State Unit :=
  match c.after with
  | some r => Numeric.updateControl c.source r
  | none => pure ()

def applyPlans (ag : Batch.Aggregate) : Prog Numeric.State Unit := do
  let _ ← Batch.mapProg (fun p => Numeric.applyPlan p true) ag.plans
  let _ ← Batch.mapProg persistControl ag.controls
  let _ ← Batch.mapProg Numeric.putRetail ag.retail

def executePrepared (env : Identity) (tag : Tag) (bytes : List UInt8) (a : AccountId)
    (ag : Batch.Aggregate) : Prog Numeric.State Unit := do
  let call ← Numeric.read (transcriptId env tag bytes a ag.plans)
  let _ ← Numeric.read fun w => Batch.current w ag
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a call
    (ag.plans.map Numeric.Plan.toTranscript) (applyPlans ag)

def exec (env : Identity) (tag : Tag) (bytes : List UInt8) (a : AccountId) (x y : Leg) :
    Prog Numeric.State Unit := do
  let ps ← both x y
  let ag ← Numeric.read fun w => Batch.aggregate w [ps.1,ps.2]
  executePrepared env tag bytes a ag

def Applied (env : Identity) (tag : Tag) (bytes : List UInt8) (a : AccountId) (x y : Leg) (w v : W) : Prop :=
  ∃ ps m ag call, Both x y w ps m ∧ Batch.aggregate m [ps.1,ps.2] = .ok ag ∧
    transcriptId env tag bytes a ag.plans m = .ok call ∧ Batch.current m ag = .ok () ∧
    Transcript.Wrapped Numeric.transcriptLens Numeric.maintenanceLens a call
      (ag.plans.map Numeric.Plan.toTranscript) (applyPlans ag) m () v

theorem exec_ok (env tag bytes a x y w v) {u : Unit} :
    (exec env tag bytes a x y).run w = .ok (u,v) ↔ Applied env tag bytes a x y w v := by
  cases u
  isi_ok [exec,executePrepared,both_ok,Numeric.read_ok,Transcript.wrap_ok,Applied]
  grind

theorem prepare_within (l : Leg) : (prepare l).Within Effects.transfers := by
  unfold prepare Numeric.existing
  effects [Numeric.read_within, Numeric.settle_within _ rfl rfl]

theorem both_within (x y : Leg) : (both x y).Within Effects.transfers := by
  unfold both; effects [prepare_within]

theorem exec_within (ev tg b a x y) : (exec ev tg b a x y).Within Effects.transfers := by
  let c := Effects.transfers
  have persist (c' : Batch.ControlUpdate) : (persistControl c').Within c := by
    unfold persistControl
    split
    · exact Numeric.updateControl_within c rfl rfl _ _
    · exact Prog.Within.pure _
  have body (ag : Batch.Aggregate) : (applyPlans ag).Within c := by
    unfold applyPlans
    effects [Batch.mapProg_within (fun p => Numeric.effects_apply c rfl rfl p true),
      Batch.mapProg_within persist, Batch.mapProg_within (fun u => Numeric.mutate_within c rfl _)]
  have inner (ag : Batch.Aggregate) : (executePrepared ev tg b a ag).Within c := by
    unfold executePrepared
    effects [Numeric.read_within,Transcript.wrap_within _ _ _ _ _ _ c rfl (body ag)]
  unfold exec; effects [both_within,Numeric.read_within,inner]

end Iroha.Isi.Custody.Settlement.AssetPair
