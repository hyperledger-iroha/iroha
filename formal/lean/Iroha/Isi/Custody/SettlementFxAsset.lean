import Iroha.Isi.Custody.SettlementAsset
import Iroha.Isi.Custody.EscrowNumericIdentity
import Iroha.Isi.Custody.SettlementFxRegistry

/-! FX reserve deposits and releases select distinct sealed source policies. They perform
ordinary UID payment-activity accounting, while neither records a retail payment observation.
The principal uses the shared current-plan/Core.move alignment domain. -/
namespace Iroha.Isi.Custody.Settlement.Fx.Asset
open Iroha.Isi.Asset
open Numeric (W Plan)

inductive Mode where
  | deposit | refund | settlementRelease
  deriving DecidableEq

def reserves (s : Fx.State) : Except Err (List AccountId) := do
  let r ← lookup (getRegistry s) .malformed
  return r.policyRows.map (fun e => escrow s e.2)

def admission (m : Mode) (a : AccountId) (l : Leg) (w : W) :
    Except Err (Option Controls.Record × Option Controls.Record) := do
  if m == .settlementRelease then
    return ← AssetPair.preAdmission w l
  check (w.fam.custody.bonds l.source.definition).isNone
  let src ← Routing.resolve w.fam.routing w.ledger l.source
  if m == .deposit then check (Numeric.sourceAuthority w a src) .unauthorized
  Numeric.preAdmission w a l.source l.amount (m == .deposit)

def policies (mode : Mode) (context : Fx.State) (w : W) (l : Leg) : Except Err (AssetKey × AssetKey) := do
  let (s,t) ← if mode == .settlementRelease then AssetPair.scopedKeys w l else
    Routing.transferKeys w.fam.routing w.ledger l.source l.destination
  let spec ← lookup (w.ledger.spec s.definition)
  check (s.definition == t.definition)
  Uid.activeBeneficial w.fam.uid s
  Uid.activeBeneficial w.fam.uid t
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
  if mode == .deposit then check (!(← reserves context).contains s.account)
  else check (!(← reserves context).contains t.account)
  check (!c.vaults t.account)
  if mode == .deposit then
    Numeric.noNative c s
    check ((← reserves context).contains t.account)
  else
    check ((← reserves context).contains s.account)
    Numeric.noNative c s
  return (s,t)

def prepare (m : Mode) (cx : Fx.State) (a : AccountId) (l : Leg) : Prog Numeric.State Plan := do
  let cs ← Numeric.read (admission m a l)
  Numeric.existing l.destination.account
  let (s,t) ← Numeric.read (fun w => policies m cx w l)
  Numeric.settle s
  Numeric.settle t
  Numeric.read (fun w => Numeric.finishPrepare w s t l.amount cs .payment none)

def Prepared (m : Mode) (cx : Fx.State) (a : AccountId) (l : Leg) (w : W) (p : Plan) (v : W) : Prop :=
  ∃ cs s t n, admission m a l w = .ok cs ∧ w.ledger.account l.destination.account ∧
  policies m cx w l = .ok (s,t) ∧ (Numeric.settle s).run w = .ok ((),n) ∧
  (Numeric.settle t).run n = .ok ((),v) ∧ Numeric.finishPrepare v s t l.amount cs .payment none = .ok p

theorem prepare_ok (m cx a l w p v) : (prepare m cx a l).run w = .ok (p,v) ↔ Prepared m cx a l w p v := by
  unfold prepare Numeric.existing Prepared
  isi_ok [Numeric.read_ok,Prod.exists]
  simp only [check]
  split <;> grind

def consume (p : Plan) : Prog Numeric.State Unit := do
  Numeric.read (fun w => Numeric.current w p)
  Numeric.settle p.source
  Numeric.settle p.destination
  Numeric.principal p
  Numeric.persistPlan p

def single (m : Mode) (cx : Fx.State) (a : AccountId) (l : Leg) (id : EscrowNumeric.Identity) :
    Prog Numeric.State Unit := do
  let p ← prepare m cx a l
  let tag := if m == .deposit then "fx-corridor-owner-funding" else "fx-corridor-owner-refund"
  let h ← Numeric.read (EscrowNumeric.callIdentity id tag a [(p.source,p.destination,p.amount)])
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a h [p.toTranscript] (consume p)

def Single (m : Mode) (cx : Fx.State) (a : AccountId) (l : Leg) (id : EscrowNumeric.Identity)
    (w v : W) : Prop :=
  ∃ p n, Prepared m cx a l w p n ∧ ∃ h,
    EscrowNumeric.callIdentity id (if m == .deposit then "fx-corridor-owner-funding" else "fx-corridor-owner-refund")
      a [(p.source,p.destination,p.amount)] n = .ok h ∧
    Transcript.Wrapped Numeric.transcriptLens Numeric.maintenanceLens a h [p.toTranscript] (consume p) n () v

theorem single_ok (m cx a l i w v) {u : Unit} :
    (single m cx a l i).run w = .ok (u,v) ↔ Single m cx a l i w v := by
  cases u
  isi_ok [single,Single,prepare_ok,Numeric.read_ok,Transcript.wrap_ok]

theorem prepare_within (e : Effects) (hf : e.fam = true) (hm : e.moves = true) (m cx a l) :
    (prepare m cx a l).Within e := by
  unfold prepare Numeric.existing
  effects [Numeric.read_within,Numeric.settle_within e hf hm]

theorem consume_within (e : Effects) (hf : e.fam = true) (hm : e.moves = true) (p) :
    (consume p).Within e := by
  have persist : (Numeric.persistPlan p).Within e := by
    unfold Numeric.persistPlan
    cases p.controlAfter <;> cases p.retail <;>
      effects [Numeric.updateControl_within e hf hm,Numeric.mutate_within e hf]
  unfold consume
  effects [Numeric.read_within,Numeric.settle_within e hf hm,Numeric.principal_within e hf hm,persist]

theorem single_within (e : Effects) (hf : e.fam = true) (hm : e.moves = true) (m cx a l i) :
    (single m cx a l i).Within e := by
  unfold single
  effects [prepare_within e hf hm,Numeric.read_within,fun a h ds body => Transcript.wrap_within
    Numeric.transcriptLens Numeric.maintenanceLens a h ds body e hf,consume_within e hf hm]

end Iroha.Isi.Custody.Settlement.Fx.Asset
