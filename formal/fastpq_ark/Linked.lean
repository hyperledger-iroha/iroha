import CompiledBounds
import Fastpq.Security.ObserverRealDevices
import Fastpq.Security.ConcreteAir
import Fastpq.Security.RustLibVerifier

/-! Appendix C. Soundness uses the loaded instruction stream and phase
sheet, and requires the committed verifier to return a row root and a
receipt. The privacy result uses the generated swap and XOR circuits
on the support of each prefix. -/

namespace Fastpq.Security.Linked
open FieldRealization FixedAirInputs VerifierSchedule
open StatementVerifier (Program pub)
open Implementation (Submission)
open ConcreteAir (Op Sheet)
open Verified (profile realEmbedding scale scale_sq)
open scoped Classical
noncomputable section

variable (p : NoritoProof.Bytes) (h : Program) (sheet : Sheet) {σ : Type}
  (f : VerifierReport.Event → σ) {ops : List Op}

/-- The final condition uses the actual success payload of the projected
library call, including its error-to-report callback. -/
def wins (a : Submission) (calls : Oracle.Table) :=
  ¬ ConcreteAir.Pointwise profile h.code sheet a.source.fixed.statement ∧
    ∃ root receipt, (RustLib.committed profile calls p h a f).1 = .ok (root,receipt)

private theorem accepted {E A : Type} (r : Except E (Nat × A)) :
    (∃ root receipt, r = .ok (root,receipt)) ↔ r.toOption.isSome = true := by
  cases r with
  | error => simp [Except.toOption]
  | ok pair =>
    obtain ⟨root,receipt⟩ := pair
    exact ⟨fun _ => rfl,fun _ => ⟨root,receipt,rfl⟩⟩

theorem wins_iff (loaded : ConcreteAir.load ops sheet = some h)
    (a : Submission) (calls : Oracle.Table) :
    wins p h sheet f a calls ↔ CompiledBounds.wins p h f a calls := by
  have predicate := (ConcreteAir.predicate loaded profile p a.source).symm.trans
    (StatementVerifier.predicate profile p h a.source)
  have returned : (RustLib.committed profile calls p h a f).1.toOption =
      (Implementation.returned profile p h a calls f).1 :=
    congrArg Prod.fst (RustLib.correspondence profile calls p h a f)
  unfold wins CompiledBounds.wins
  rw [predicate,accepted,returned]

variable (submit : Nat → Oracle.Table → Submission)

def play : {t : Nat} → ReceiptGame.Player t → Oracle.Table → Game.Tree Nat
  | _, .finish w, d =>
    let a := submit w d
    let calls := ByteVerifier.calls profile (pub p h) (Implementation.request p a) d
    .stop (decide (wins p h sheet f a calls))
  | _, .read a next, d =>
    if found : a ∈ d.map Prod.fst then
      play (next (Classical.choose (List.mem_map.mp found)).2) d
    else .read (alphabet.values a) (DeepClassical.positive a)
      (fun y => play (next y) ((a,y)::d))

theorem play_eq (loaded : ConcreteAir.load ops sheet = some h) {t : Nat}
    (player : ReceiptGame.Player t) (d : Oracle.Table) :
    play p h sheet f submit player d = CompiledBounds.play p h f submit player d := by
  induction player generalizing d with
  | finish w =>
    rw [play,CompiledBounds.play]
    apply congrArg Game.Tree.stop
    apply Bool.eq_iff_iff.mpr
    rw [decide_eq_true_eq,decide_eq_true_eq]
    exact wins_iff p h sheet f loaded _ _
  | read a next ih =>
    rw [play,CompiledBounds.play]
    split
    · exact ih _ _
    · apply congrArg (Game.Tree.read (alphabet.values a) (DeepClassical.positive a))
      funext y
      exact ih y _

theorem classical (loaded : ConcreteAir.load ops sheet = some h)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (play p h sheet f submit player []) < 1/2^157 := by
  rw [play_eq p h sheet f submit loaded]
  exact CompiledBounds.classical _ _ _ _ _

open Purified

theorem quantum (loaded : ConcreteAir.load ops sheet = some h) (input : Nat → Submission)
    {logs : Nat → Log alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (fun w => decide (wins p h sheet f (input w) (logs w).calls))
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  have eq : (fun w => decide (wins p h sheet f (input w) (logs w).calls)) =
      (fun w => decide (CompiledBounds.wins p h f (input w) (logs w).calls)) := by
    funext w
    apply Bool.eq_iff_iff.mpr
    rw [decide_eq_true_eq,decide_eq_true_eq]
    exact wins_iff p h sheet f loaded _ _
  rw [eq]
  exact CompiledBounds.quantum p h f input run

open RequestIteration MaskLawEndpoint

theorem coherent {D H I J X : Type} {xs : List X} (schedule : List D)
    (plans : D → H → Request Base Extension ℝ I)
    (sources : ∀ d h, ObserverReal.Source (Verified.request (plans d h)) J H xs (2^40))
    (ok : ∀ d ∈ schedule, ∀ hist, ObserverReal.Generated realEmbedding (sources d hist))
    (score : Score ℝ H) (hist : H) :
    let diff := (iterate (schedule.map (fun d => Coherent.realStep realEmbedding
      (fun x => Verified.request (plans d x)) (fun x => (sources d x).base))) score).f hist -
      (iterate (schedule.map (fun d => Coherent.simStep realEmbedding
        (fun x => Verified.request (plans d x)) (fun x => (sources d x).base))) score).f hist
    |diff| ≤ min 1 (schedule.length * (1/2^72 : ℝ)) := by
  have b := ObserverReal.Generated.sequential realEmbedding schedule
    (fun d x => Verified.request (plans d x)) sources ok score hist
  have eq : realEmbedding.f (1/2^72) = (1:ℝ)/2^72 := by simp [realEmbedding]
  dsimp only at b ⊢
  rw [eq] at b
  exact le_min (abs_le.mpr b.1) (abs_le.mpr b.2)

end
end Fastpq.Security.Linked

open Fastpq.Security
#check Linked.classical
#print axioms Linked.classical
#check Linked.quantum
#print axioms Linked.quantum
#check Linked.coherent
#print axioms Linked.coherent
