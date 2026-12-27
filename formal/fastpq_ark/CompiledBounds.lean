import Verified
import Fastpq.Security.Implementation

/-! Appendix C bounds stated directly for the submission and normal
return of the projected register programs. The adaptive privacy result
uses a finite real circuit, including its measured history transition. -/

namespace Fastpq.Security.CompiledBounds
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub Satisfiable)
open Implementation (Submission returned)
open Verified (profile realEmbedding scale scale_sq)
open scoped Classical
noncomputable section

variable (p : NoritoProof.Bytes) (h : Program) {σ : Type} (f : VerifierReport.Event → σ)

/-- Test the submitted public roots and writes, with the result returned
after the process observer has received the report. -/
def wins (a : Submission) (calls : Oracle.Table) :=
  ¬ Satisfiable profile h a.source.fixed.statement ∧
    (returned profile p h a calls f).1.isSome = true

variable (submit : Nat → Oracle.Table → Submission)

def play : {t : Nat} → ReceiptGame.Player t → Oracle.Table → Game.Tree Nat
  | _, .finish w, d =>
    let a := submit w d
    let log := ByteVerifier.calls profile (pub p h) (Implementation.request p a) d
    .stop (decide (wins p h f a log))
  | _, .read a next, d =>
    if found : a ∈ d.map Prod.fst then
      play (next (Classical.choose (List.mem_map.mp found)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => play (next y) ((a,y)::d))

theorem play_eq {t : Nat} (player : ReceiptGame.Player t) (d : Oracle.Table) :
    play p h f submit player d =
      ReceiptGame.run profile (DeepWire.keys FrameBinding.labels) DeepPayload.decoders
        (pub p h) (ByteVerifier.host profile (pub p h) fun w table =>
          Implementation.request p (submit w table)) player d := by
  induction player generalizing d with
  | finish w =>
    rw [play,ReceiptGame.run]
    apply congrArg Game.Tree.stop
    apply Bool.eq_iff_iff.mpr
    rw [decide_eq_true_eq,decide_eq_true_eq]
    exact (Implementation.classical_win profile p h f submit w d).symm
  | read a next ih =>
    rw [play,ReceiptGame.run]
    split
    · exact ih _ _
    · apply congrArg (Game.Tree.read (alphabet.values a) (DeepClassical.positive a))
      funext y
      exact ih y _

theorem classical (player : ReceiptGame.Player (2^40)) :
    Game.prob (play p h f submit player []) < 1/2^157 := by
  rw [play_eq]
  exact Verified.classical _ _ _

open Purified

theorem quantum (input : Nat → Submission)
    {logs : Nat → Log alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (fun w => decide (wins p h f (input w) (logs w).calls))
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  have eq : (fun w => decide (wins p h f (input w) (logs w).calls)) =
      event profile (VerifierLog.candidates (pub p h) (Verified.attempts (pub p h)
        (fun w => Implementation.request p (input w)) logs)) logs := by
    funext w
    apply Bool.eq_iff_iff.mpr
    rw [decide_eq_true_eq]
    exact (Implementation.quantum_event profile p h f input logs w).symm
  rw [eq]
  exact Verified.quantum _ _ run

open RequestIteration MaskLawEndpoint

theorem coherent {D H I J X : Type} {xs : List X} (schedule : List D)
    (plans : D → H → Request Base Extension ℝ I)
    (sources : ∀ d h, Coherent.Source (Verified.request (plans d h)) J H xs (2^40))
    (ok : ∀ d ∈ schedule, ∀ hist, Coherent.Verified realEmbedding (sources d hist))
    (score : Score ℝ H) (hist : H) :
    let diff := (iterate (schedule.map (fun d => Coherent.realStep realEmbedding
      (fun x => Verified.request (plans d x)) (sources d))) score).f hist -
      (iterate (schedule.map (fun d => Coherent.simStep realEmbedding
        (fun x => Verified.request (plans d x)) (sources d))) score).f hist
    |diff| ≤ min 1 (schedule.length * (1/2^72 : ℝ)) := by
  have b := Coherent.sequential realEmbedding schedule (fun d x => Verified.request (plans d x))
    sources ok score hist
  have eq : realEmbedding.f (1/2^72) = (1:ℝ)/2^72 := by simp [realEmbedding]
  dsimp only at b ⊢
  rw [eq] at b
  exact le_min (abs_le.mpr b.1) (abs_le.mpr b.2)

end
end Fastpq.Security.CompiledBounds

open Fastpq.Security
#check CompiledBounds.classical
#print axioms CompiledBounds.classical
#check CompiledBounds.quantum
#print axioms CompiledBounds.quantum
#check CompiledBounds.coherent
#print axioms CompiledBounds.coherent
