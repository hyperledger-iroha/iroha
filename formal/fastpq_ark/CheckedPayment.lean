import Authenticated
import FastpqPaymentDecision
import FastpqDecodedLink

/-! The event reads the transfer from its signed wire and the report
from the caller's memory after the physical observer. A verifier report
is a separate requirement from the authenticated ledger check.
The player supplies the decode environment and memory image. The
reduction covers successful returns in this model. -/
namespace Fastpq.Security.CheckedPayment
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub)
open ConcreteAir (Op Sheet)
open Verified (profile scale scale_sq)
open scoped Classical
noncomputable section
set_option maxHeartbeats 1800000
set_option maxRecDepth 16384

structure Input where
  item : Machine.Input
  signed : NoritoProof.Bytes
  ctx : PaymentInput.Context
  frame : PaymentDecision.Frame

variable (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet) {ops : List Op}

def execute (a : Input) (calls : Oracle.Table) := do
  let d ← PaymentInput.admit a.ctx a.signed a.item.1.source
  let report ← PaymentDecision.result profile p h (Machine.project a.item) calls a.frame
  return (d,report)

theorem executed {a : Input} {calls d t} (valid : PaymentDecision.Valid a.frame)
    (ok : execute p h a calls = some (d,t)) :
    PaymentInput.Authenticated a.ctx a.signed d ∧
    BlockReader.admitted a.ctx.origin a.ctx.text a.signed d a.ctx.request a.item.1.source ∧
    TransferPolicy.Allowed a.ctx.request.world a.ctx.request.actor a.ctx.request.source ∧
    EffectExecution.applyEntry a.ctx.request.before a.ctx.request.entry =
      some (TransferAdmission.afterState a.ctx.request) ∧
    ValidationFee.Admitted a.ctx.origin.origin.funded.fees d.tx ∧
    PaymentDecision.Released a.frame t ∧
    (Implementation.decision profile p h (Machine.project a.item) calls).map
      (Codegen.result profile p h (Machine.project a.item) calls) = some t := by
  obtain ⟨u,admitted,tail⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨z,result,fin⟩ := Option.bind_eq_some_iff.mp tail
  have eq : (u,z) = (d,t) := Option.some.inj fin
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj eq
  have g := ((PaymentInput.exact_gate ..).mp admitted).2
  obtain ⟨policy,_,writes⟩ := (TransferAdmission.gate_iff ..).mp
    ((Bool.and_eq_true ..).mp g.2.2.1.1.2).2
  obtain ⟨receipt,release⟩ := (PaymentDecision.returned _ _ _ _ _ _ valid _).mp result
  exact ⟨PaymentInput.authenticated admitted,g,policy,writes,
    (ValidationFee.admit_iff ..).mp g.2.2.2.2,release,receipt⟩

theorem witness {a : Input} {calls d t cols} (valid : PaymentDecision.Valid a.frame)
    (ok : execute p h a calls = some (d,t))
    (w : LedgerRows.Witness profile h.code sheet a.item.1.source.fixed.statement cols) :
    PaymentInput.Authenticated a.ctx a.signed d ∧
    BlockReader.Corresponds a.ctx.origin a.ctx.text a.signed d a.ctx.request profile h.code
      sheet a.item.1.source cols := by
  have checks := executed p h valid ok
  exact ⟨checks.1,BlockReader.every_witness.mp ⟨checks.2.1,w⟩⟩

def wins (a : Input) (calls : Oracle.Table) :=
  PaymentDecision.Valid a.frame ∧ a.frame.context.r = .effect ∧
  Link.NativeLoading.placement a.frame.context.slide ∧
  ∃ d t, execute p h a calls = some (d,t) ∧
    ¬ ∃ cols, BlockReader.Corresponds a.ctx.origin a.ctx.text a.signed d a.ctx.request
      profile h.code sheet a.item.1.source cols

theorem linked {a : Input} {calls} (ok : wins p h sheet a calls) :
    let k := a.frame.context
    let pc := BodyLink.pc k.slide k.r .closure 118
    ∃ word : Nat, (DecodedLink.load (DecodedLink.caller k.r)).bind
      (fun bs => Link.TextLink.readWord bs 28) = some word ∧
      BodyLink.fetch k.slide pc = some word.toUInt32 ∧
      Link.LoadedImage.bl pc word.toUInt32 =
        some (DecodedImage.root.toUInt64 + k.slide,BodyLink.pc k.slide k.r .closure 119) ∧
      ∃ m z, DecodedReturn.trace a.frame.grants m = some z ∧
        (DecodedHeap.released z.requests).Nodup := by
  obtain ⟨valid,_,_,d,t,result,_⟩ := ok
  obtain ⟨m,z,_,done⟩ := (executed p h valid result).2.2.2.2.2.1
  obtain ⟨word,built,hit,bl⟩ :=
    DecodedLink.fetched_call a.frame.context.r a.frame.context.slide 118 (.inr rfl)
  exact ⟨word,built,hit,bl,m,z,done,(DecodedHeap.unique _ _ _ (DecodedReturn.traced done).2.2.2.2).1⟩

variable {σ : Type} (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)

theorem subset (a : Input) (calls : Oracle.Table) :
    wins p h sheet a calls → Machine.wins p h sheet f raw .effect a.item calls := by
  rintro ⟨valid,_,_,d,t,result,no⟩
  have checks := executed p h valid result
  have accepted := checks.2.2.2.2.2.2
  refine ⟨fun sat => no ((BlockReader.pointwise checks.2.1).mp sat),?_⟩
  rw [Link.mir_eq,Codegen.mir_eq]
  change (Implementation.decision profile p h (Machine.project a.item) calls).isSome = true
  cases eq : Implementation.decision profile p h (Machine.project a.item) calls with
  | none => rw [eq] at accepted; cases accepted
  | some _ => rfl

variable (submit : Nat → Oracle.Table → Input)

def play : {t : Nat} → ReceiptGame.Player t → Oracle.Table → Game.Tree Nat
  | _, .finish w, d =>
    let a := submit w d
    let calls := ByteVerifier.calls profile (pub p h) (Implementation.request p (Machine.project a.item)) d
    .stop (decide (wins p h sheet a calls))
  | _, .read a next, d =>
    if found : a ∈ d.map Prod.fst then
      play (next (Classical.choose (List.mem_map.mp found)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => play (next y) ((a,y)::d))

theorem play_le {t : Nat} (player : ReceiptGame.Player t) (d : Oracle.Table) :
    Game.prob (play p h sheet submit player d) ≤
      Game.prob (Machine.play p h sheet f raw .effect (fun w c => (submit w c).item) player d) := by
  induction player generalizing d with
  | finish w =>
    rw [play,Machine.play]
    apply AdmittedGame.stop
    exact subset p h sheet f raw _ _
  | read a next ih =>
    rw [play,Machine.play]
    split
    · exact ih _ _
    · exact AdmittedGame.read _ _ _ _ (fun y => ih y _)

include f raw

theorem classical (loaded : ConcreteAir.load ops sheet = some h)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (play p h sheet submit player []) < 1/2^157 := by
  exact lt_of_le_of_lt (play_le p h sheet f raw submit player [])
    (Machine.classical p h sheet f raw .effect _ loaded player)

open Purified

theorem quantum (loaded : ConcreteAir.load ops sheet = some h) (input : Nat → Input)
    {logs : Nat → Log alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (fun w => decide (wins p h sheet (input w) (logs w).calls))
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  refine le_trans (AdmittedGame.measure _ _ _ ?_)
    (Machine.quantum p h sheet f raw .effect loaded (fun w => (input w).item) run)
  intro w
  rw [decide_eq_true_eq,decide_eq_true_eq]
  exact subset p h sheet f raw _ _

end
end Fastpq.Security.CheckedPayment

#check Fastpq.Security.CheckedPayment.executed
#print axioms Fastpq.Security.CheckedPayment.executed
#check Fastpq.Security.CheckedPayment.witness
#print axioms Fastpq.Security.CheckedPayment.witness
#check Fastpq.Security.CheckedPayment.linked
#print axioms Fastpq.Security.CheckedPayment.linked
#check Fastpq.Security.CheckedPayment.subset
#print axioms Fastpq.Security.CheckedPayment.subset
#check Fastpq.Security.CheckedPayment.play_le
#print axioms Fastpq.Security.CheckedPayment.play_le
#check Fastpq.Security.CheckedPayment.classical
#print axioms Fastpq.Security.CheckedPayment.classical
#check Fastpq.Security.CheckedPayment.quantum
#print axioms Fastpq.Security.CheckedPayment.quantum
