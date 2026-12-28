import ProviderPayment
import FastpqPaymentExecution

/-! Bad-event inclusion for a charged Ed25519 payment at one specified
effect ordinal. The successful branch retains both the concrete parser
trace and the process result. The projection removes the decoder checks
without changing the signed transaction, oracle calls or statement. -/
namespace Fastpq.Security.BudgetPayment
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub)
open ConcreteAir (Op Sheet)
open Verified (profile scale scale_sq)
open AuthenticatedExecution (Evidence)
open ChargedSelection (context)
open scoped Classical
noncomputable section
set_option maxHeartbeats 2600000
set_option maxRecDepth 16384

structure Input where
  payment : PaymentExecution.Input
  frame : PaymentDecision.Frame

variable (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet) {ops : List Op}
  {σ : Type} (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)

def project (i : Input) : ProviderPayment.Input := ⟨i.payment.request,i.frame⟩

def execute (i : Input) (calls : Oracle.Table) :=
  PaymentExecution.execute profile p h raw f i.payment calls

theorem projected {i : Input} {calls d s}
    (ok : execute p h f raw i calls = some (d,s)) :
    ProviderPayment.execute p h f raw (project i) calls = some (d,s) :=
  PaymentExecution.projected profile p h raw f i.payment calls ok

def Authorized (i : Input) (calls : Oracle.Table) (d : Evidence) (s : BundleWork.State) :=
  ProviderPayment.Authorized p h f raw (project i) calls d s ∧
    ∃ a t, PaymentExecution.Bound profile p h raw f i.payment calls a t d s

theorem authorized {i : Input} {calls d s}
    (ok : execute p h f raw i calls = some (d,s)) :
    Authorized p h f raw i calls d s :=
  ⟨ProviderPayment.authorized p h f raw (projected p h f raw ok),
    PaymentExecution.authorized profile p h raw f i.payment calls ok⟩

def Corresponds (i : Input) (calls : Oracle.Table) (d : Evidence) (s : BundleWork.State)
    (cols : LedgerRows.Columns) :=
  ∃ a t, PaymentExecution.Bound profile p h raw f i.payment calls a t d s ∧
    BlockReader.Corresponds (context a t).origin (context a t).text i.payment.request.signedBytes d
      (context a t).request profile h.code sheet (IteratorAdmission.submission a.input t).source cols

theorem witness {i : Input} {calls d s cols}
    (ok : execute p h f raw i calls = some (d,s))
    (w : LedgerRows.Witness profile h.code sheet i.payment.request.candidate.source.fixed.statement cols) :
    Authorized p h f raw i calls d s ∧ Corresponds p h sheet f raw i calls d s cols :=
  ⟨authorized p h f raw ok,PaymentExecution.witness profile p h raw f i.payment calls sheet ok w⟩

def wins (i : Input) (calls : Oracle.Table) :=
  ∃ d s, execute p h f raw i calls = some (d,s) ∧
    ¬ (Authorized p h f raw i calls d s ∧ ∃ cols, Corresponds p h sheet f raw i calls d s cols)

theorem subset (i : Input) (calls : Oracle.Table) :
    wins p h sheet f raw i calls → ProviderPayment.wins p h sheet f raw (project i) calls := by
  rintro ⟨d,s,ok,no⟩
  have pass := projected p h f raw ok
  refine ⟨d,s,pass,?_⟩
  rintro ⟨_,cols,rows⟩
  obtain ⟨_,_,same,_⟩ := ProviderPayment.projected p h f raw pass
  have w : LedgerRows.Witness profile h.code sheet
      (ProviderPayment.project (project i)).request.candidate.source.fixed.statement cols :=
    (BlockReader.every_witness.mpr rows).2
  rw [same] at w
  obtain ⟨auth,corr⟩ := witness p h sheet f raw ok w
  exact no ⟨auth,cols,corr⟩

variable (submit : Nat → Oracle.Table → Input)

def play : {t : Nat} → ReceiptGame.Player t → Oracle.Table → Game.Tree Nat
  | _, .finish w, d =>
    let i := submit w d
    let calls := ByteVerifier.calls profile (pub p h)
      (Implementation.request p (Machine.project
        (BundlePayment.project .effect (IteratorPayment.project (ProviderPayment.project (project i)))).item)) d
    .stop (decide (wins p h sheet f raw i calls))
  | _, .read a next, d =>
    if found : a ∈ d.map Prod.fst then
      play (next (Classical.choose (List.mem_map.mp found)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => play (next y) ((a,y)::d))

theorem play_le {t : Nat} (player : ReceiptGame.Player t) (d : Oracle.Table) :
    Game.prob (play p h sheet f raw submit player d) ≤
    Game.prob (ProviderPayment.play p h sheet f raw (fun w c => project (submit w c)) player d) := by
  induction player generalizing d with
  | finish w =>
    rw [play,ProviderPayment.play]
    apply AdmittedGame.stop
    exact subset p h sheet f raw _ _
  | read a next ih =>
    rw [play,ProviderPayment.play]
    split
    · exact ih _ _
    · exact AdmittedGame.read _ _ _ _ (fun y => ih y _)

theorem classical (loaded : ConcreteAir.load ops sheet = some h)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (play p h sheet f raw submit player []) < 1/2^157 :=
  lt_of_le_of_lt (play_le p h sheet f raw submit player [])
    (ProviderPayment.classical p h sheet f raw _ loaded player)

open Purified

theorem quantum (loaded : ConcreteAir.load ops sheet = some h) (input : Nat → Input)
    {logs : Nat → Log alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (fun w => decide (wins p h sheet f raw (input w) (logs w).calls))
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  refine le_trans (AdmittedGame.measure _ _ _ ?_)
    (ProviderPayment.quantum p h sheet f raw loaded (fun w => project (input w)) run)
  intro w
  rw [decide_eq_true_eq,decide_eq_true_eq]
  exact subset p h sheet f raw _ _

end
end Fastpq.Security.BudgetPayment

#check Fastpq.Security.BudgetPayment.projected
#print axioms Fastpq.Security.BudgetPayment.projected
#check Fastpq.Security.BudgetPayment.authorized
#print axioms Fastpq.Security.BudgetPayment.authorized
#check Fastpq.Security.BudgetPayment.witness
#print axioms Fastpq.Security.BudgetPayment.witness
#check Fastpq.Security.BudgetPayment.subset
#print axioms Fastpq.Security.BudgetPayment.subset
#check Fastpq.Security.BudgetPayment.play_le
#print axioms Fastpq.Security.BudgetPayment.play_le
#check Fastpq.Security.BudgetPayment.classical
#print axioms Fastpq.Security.BudgetPayment.classical
#check Fastpq.Security.BudgetPayment.quantum
#print axioms Fastpq.Security.BudgetPayment.quantum
