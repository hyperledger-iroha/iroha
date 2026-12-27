import ManifestPayment
import FastpqBundleAdmission

/-! Transfer the payment bounds to the two selected bundle callers.
The proof and segment policy are recovered from the argument registers
and memory. The typed statement and block inputs come from the caller.
The body and imported functions keep their specified semantics. -/
namespace Fastpq.Security.BundlePayment
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub)
open ConcreteAir (Op Sheet)
open Verified (profile scale scale_sq)
open Native.Abi (Relation)
open Link.NativeLoading (placement)
open scoped Classical
noncomputable section
set_option maxHeartbeats 2800000
set_option maxRecDepth 16384

structure Input where
  payment : CheckedPayment.Input
  caller : BundleCall.Input UInt64
  memory : ReturnBytes.Memory
  slide : UInt64
  mapped : placement slide

variable (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet) {ops : List Op}
  {σ : Type} (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)
  (r : Relation)

def read (i : Input) := BundleVerify.enter r i.slide i.caller i.memory

/-- The projection is total for the game interface. Any winning submission
must have a successful read, so its public query addresses use the proof
and limits supplied by that exact call. -/
def project (i : Input) : CheckedPayment.Input :=
  let x := (read r i).getD ([],i.payment.item.2)
  {i.payment with item := ({i.payment.item.1 with bytes := x.1},x.2)}

def admit (i : Input) (calls : Oracle.Table) :=
  BundleAdmission.admit profile p h i.payment.item.1 calls raw f r i.slide
    i.caller i.memory i.payment.ctx i.payment.signed

theorem projected {i : Input} {calls d} (ok : admit p h f raw r i calls = some d) :
    (read r i).isSome = true ∧
      ∃ t, ManifestPayment.execute p h (project r i) calls = some (d,t) := by
  obtain ⟨gate,bs,l,receipt,entry,decision⟩ :=
    (BundleAdmission.exact_gate profile p h i.payment.item.1 calls raw f r i.slide i.caller
      i.memory i.payment.ctx i.payment.signed i.mapped d).mp ok
  have entered : read r i = some (bs,l) := entry
  have a : PaymentInput.admit (ManifestEvidence.install (project r i).ctx)
      (project r i).signed (project r i).item.1.source = some d := gate
  have same : Machine.project (project r i).item = BundleAdmission.submission i.payment.item.1 bs l := by
    rw [project,entered];rfl
  have accepted : Implementation.decision profile p h (Machine.project (project r i).item)
      calls = some receipt := by rw [same];exact decision
  refine ⟨by rw [entered];rfl,Codegen.result profile p h (Machine.project (project r i).item)
    calls receipt,?_⟩
  rw [ManifestPayment.execute,StrictSource.admit_eq]
  change (PaymentInput.admit (ManifestEvidence.install (project r i).ctx)
    (project r i).signed (project r i).item.1.source).bind _ = _
  rw [a]
  have report : ConstructedPayment.report p h (project r i) calls =
      some (Codegen.result profile p h (Machine.project (project r i).item) calls receipt) :=
    congrArg (Option.map (Codegen.result profile p h (Machine.project (project r i).item)
      calls)) accepted
  simp only [bind,Option.bind_some,report];rfl

theorem witness {i : Input} {calls d cols} (ok : admit p h f raw r i calls = some d)
    (w : LedgerRows.Witness profile h.code sheet i.payment.item.1.source.fixed.statement cols) :
    ManifestPayment.Authorized i.payment d ∧
    BlockReader.Corresponds i.payment.ctx.origin i.payment.ctx.text i.payment.signed d
      i.payment.ctx.request profile h.code sheet i.payment.item.1.source cols := by
  obtain ⟨_,t,result⟩ := projected p h f raw r ok
  have proof := ManifestPayment.witness p h sheet (a := project r i) (cols := cols) result w
  exact proof

def wins (i : Input) (calls : Oracle.Table) :=
  ∃ d, admit p h f raw r i calls = some d ∧
    ¬ (ManifestPayment.Authorized i.payment d ∧
      ∃ cols, BlockReader.Corresponds i.payment.ctx.origin i.payment.ctx.text i.payment.signed
        d i.payment.ctx.request profile h.code sheet i.payment.item.1.source cols)

theorem subset (i : Input) (calls : Oracle.Table) :
    wins p h sheet f raw r i calls → ManifestPayment.wins p h sheet (project r i) calls := by
  rintro ⟨d,ok,no⟩
  obtain ⟨_,t,result⟩ := projected p h f raw r ok
  exact ⟨d,t,result,no⟩

variable (submit : Nat → Oracle.Table → Input)

def play : {t : Nat} → ReceiptGame.Player t → Oracle.Table → Game.Tree Nat
  | _, .finish w, d =>
    let i := submit w d
    let calls := ByteVerifier.calls profile (pub p h)
      (Implementation.request p (Machine.project (project r i).item)) d
    .stop (decide (wins p h sheet f raw r i calls))
  | _, .read a next, d =>
    if found : a ∈ d.map Prod.fst then
      play (next (Classical.choose (List.mem_map.mp found)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => play (next y) ((a,y)::d))

theorem play_le {t : Nat} (player : ReceiptGame.Player t) (d : Oracle.Table) :
    Game.prob (play p h sheet f raw r submit player d) ≤
    Game.prob (ManifestPayment.play p h sheet (fun w c => project r (submit w c)) player d) := by
  induction player generalizing d with
  | finish w =>
    rw [play,ManifestPayment.play]
    apply AdmittedGame.stop
    exact subset p h sheet f raw r _ _
  | read a next ih =>
    rw [play,ManifestPayment.play]
    split
    · exact ih _ _
    · exact AdmittedGame.read _ _ _ _ (fun y => ih y _)

theorem classical (loaded : ConcreteAir.load ops sheet = some h)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (play p h sheet f raw r submit player []) < 1/2^157 :=
  lt_of_le_of_lt (play_le p h sheet f raw r submit player [])
    (ManifestPayment.classical p h sheet f raw _ loaded player)

open Purified

theorem quantum (loaded : ConcreteAir.load ops sheet = some h) (input : Nat → Input)
    {logs : Nat → Log alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (fun w => decide (wins p h sheet f raw r (input w) (logs w).calls))
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  refine le_trans (AdmittedGame.measure _ _ _ ?_)
    (ManifestPayment.quantum p h sheet f raw loaded (fun w => project r (input w)) run)
  intro w
  rw [decide_eq_true_eq,decide_eq_true_eq]
  exact subset p h sheet f raw r _ _

end
end Fastpq.Security.BundlePayment

#check Fastpq.Security.BundlePayment.projected
#print axioms Fastpq.Security.BundlePayment.projected
#check Fastpq.Security.BundlePayment.witness
#print axioms Fastpq.Security.BundlePayment.witness
#check Fastpq.Security.BundlePayment.subset
#print axioms Fastpq.Security.BundlePayment.subset
#check Fastpq.Security.BundlePayment.play_le
#print axioms Fastpq.Security.BundlePayment.play_le
#check Fastpq.Security.BundlePayment.classical
#print axioms Fastpq.Security.BundlePayment.classical
#check Fastpq.Security.BundlePayment.quantum
#print axioms Fastpq.Security.BundlePayment.quantum
