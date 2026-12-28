import IteratorPayment
import FastpqIteratorExecution

/-! The selected payment in an effect bundle with the captured provider.
Admission must produce the ownership and publication evidence, complete
the modeled loop, and release the frame storage. The probability event
still concerns a single ordinal, with independent typed inputs for the
other positions. -/
namespace Fastpq.Security.ProviderPayment
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub)
open ConcreteAir (Op Sheet)
open Verified (profile scale scale_sq)
open AuthenticatedExecution (Evidence)
open scoped Classical
noncomputable section
set_option maxHeartbeats 2600000
set_option maxRecDepth 16384

structure Input where
  request : IteratorExecution.Request
  frame : PaymentDecision.Frame

variable (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet) {ops : List Op}
  {σ : Type} (f : VerifierReport.Event → σ) (raw : RustLib.Failure → Fin 13 → Nat)

def project (i : Input) : IteratorPayment.Input := ⟨IteratorExecution.project i.request,i.frame⟩

def execute (i : Input) (calls : Oracle.Table) :=
  IteratorExecution.execute profile p h raw f i.request calls

def Verified (i : Input) (calls : Oracle.Table) (d : Evidence) (s : BundleWork.State) :=
  ∃ a t, IteratorExecution.prepare i.request = some a ∧
    IteratorExecution.Verified profile p h raw f i.request calls a t d s

theorem projected {i : Input} {calls d s}
    (ok : execute p h f raw i calls = some (d,s)) :
    Verified p h f raw i calls d s ∧
    IteratorPayment.admit p h f raw (project i) calls = some d ∧
    (project i).request.candidate = i.request.candidate ∧
    (project i).request.signedBytes = i.request.signedBytes ∧
    (project i).request.ctx = i.request.ctx := by
  obtain ⟨a,prep,pass,t,proof⟩ :=
    IteratorExecution.verified profile p h raw f i.request calls ok
  have same : (project i).request = a.input := IteratorExecution.projected prep
  refine ⟨⟨a,t,prep,proof⟩,?_,by rw [same,proof.candidate],by rw [same,proof.signedBytes],
    by rw [same,proof.ctx]⟩
  have grant := (IteratorPayment.batch_admitted p h f raw
    (i := ⟨a.input,i.frame⟩) a.env pass).1
  rw [project,IteratorExecution.projected prep]
  exact grant

def Authorized (i : Input) (calls : Oracle.Table) (d : Evidence) (s : BundleWork.State) :=
  Verified p h f raw i calls d s ∧ IteratorPayment.Authorized p h (project i) calls d

theorem authorized {i : Input} {calls d s}
    (ok : execute p h f raw i calls = some (d,s)) :
    Authorized p h f raw i calls d s := by
  obtain ⟨b,gate,_⟩ := projected p h f raw ok
  exact ⟨b,IteratorPayment.authorized p h f raw gate⟩

theorem witness {i : Input} {calls d s cols}
    (ok : execute p h f raw i calls = some (d,s))
    (w : LedgerRows.Witness profile h.code sheet i.request.candidate.source.fixed.statement cols) :
    Authorized p h f raw i calls d s ∧
      IteratorPayment.Corresponds h sheet (project i) d cols := by
  obtain ⟨b,gate,candidate,_⟩ := projected p h f raw ok
  rw [← candidate] at w
  obtain ⟨auth,rows⟩ := IteratorPayment.witness p h sheet f raw gate w
  exact ⟨⟨b,auth⟩,rows⟩

def wins (i : Input) (calls : Oracle.Table) :=
  ∃ d s, execute p h f raw i calls = some (d,s) ∧
    ¬ (Authorized p h f raw i calls d s ∧
      ∃ cols, IteratorPayment.Corresponds h sheet (project i) d cols)

theorem subset (i : Input) (calls : Oracle.Table) :
    wins p h sheet f raw i calls → IteratorPayment.wins p h sheet f raw (project i) calls := by
  rintro ⟨d,s,ok,no⟩
  obtain ⟨b,pass,_⟩ := projected p h f raw ok
  exact ⟨d,pass,fun ⟨auth,w⟩ => no ⟨⟨b,auth⟩,w⟩⟩

variable (submit : Nat → Oracle.Table → Input)

def play : {t : Nat} → ReceiptGame.Player t → Oracle.Table → Game.Tree Nat
  | _, .finish w, d =>
    let i := submit w d
    let calls := ByteVerifier.calls profile (pub p h)
      (Implementation.request p (Machine.project
        (BundlePayment.project .effect (IteratorPayment.project (project i))).item)) d
    .stop (decide (wins p h sheet f raw i calls))
  | _, .read a next, d =>
    if found : a ∈ d.map Prod.fst then
      play (next (Classical.choose (List.mem_map.mp found)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => play (next y) ((a,y)::d))

theorem play_le {t : Nat} (player : ReceiptGame.Player t) (d : Oracle.Table) :
    Game.prob (play p h sheet f raw submit player d) ≤
    Game.prob (IteratorPayment.play p h sheet f raw (fun w c => project (submit w c)) player d) := by
  induction player generalizing d with
  | finish w =>
    rw [play,IteratorPayment.play]
    apply AdmittedGame.stop
    exact subset p h sheet f raw _ _
  | read a next ih =>
    rw [play,IteratorPayment.play]
    split
    · exact ih _ _
    · exact AdmittedGame.read _ _ _ _ (fun y => ih y _)

theorem classical (loaded : ConcreteAir.load ops sheet = some h)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (play p h sheet f raw submit player []) < 1/2^157 :=
  lt_of_le_of_lt (play_le p h sheet f raw submit player [])
    (IteratorPayment.classical p h sheet f raw _ loaded player)

open Purified

theorem quantum (loaded : ConcreteAir.load ops sheet = some h) (input : Nat → Input)
    {logs : Nat → Log alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (fun w => decide (wins p h sheet f raw (input w) (logs w).calls))
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  refine le_trans (AdmittedGame.measure _ _ _ ?_)
    (IteratorPayment.quantum p h sheet f raw loaded (fun w => project (input w)) run)
  intro w
  rw [decide_eq_true_eq,decide_eq_true_eq]
  exact subset p h sheet f raw _ _

end
end Fastpq.Security.ProviderPayment

#check Fastpq.Security.ProviderPayment.projected
#print axioms Fastpq.Security.ProviderPayment.projected
#check Fastpq.Security.ProviderPayment.authorized
#print axioms Fastpq.Security.ProviderPayment.authorized
#check Fastpq.Security.ProviderPayment.witness
#print axioms Fastpq.Security.ProviderPayment.witness
#check Fastpq.Security.ProviderPayment.subset
#print axioms Fastpq.Security.ProviderPayment.subset
#check Fastpq.Security.ProviderPayment.play_le
#print axioms Fastpq.Security.ProviderPayment.play_le
#check Fastpq.Security.ProviderPayment.classical
#print axioms Fastpq.Security.ProviderPayment.classical
#check Fastpq.Security.ProviderPayment.quantum
#print axioms Fastpq.Security.ProviderPayment.quantum
