import Fastpq.Security.BooleanReplies

/-! A Boolean event can count only the successful reports on the real
side. The omitted probability is nonnegative, giving a lower bound.
Apply the same comparison to its complement for the upper bound. The
simulator keeps its full failure response in both comparisons. Thus no
coupling of the actual program's abort flag to the sampler is required. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.AdaptiveReplies
open Std Lean.Grind Hybrid RawExperiment
open RequestIteration (Score Step Good iterate)
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
noncomputable section
variable {R H I B K : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R] [Field B] [Field K]
  [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]

/-- On the real side the event is success AND acceptance. On the
simulated side the event is acceptance, including on abort. -/
def successEvent (p : Public B K R H) (test : H → Bool) :
    MaskLawEndpoint.Request B K R p.Index :=
  { request p (decision R test) with
    abort := fun x sim => if sim then (decision R test).f (p.abort x true) else 0
    bounded := by
      intro x sim
      split
      · exact (decision R test).valid _
      · grind }

variable (e : HybridExample.Embedding R) {t : Nat} (p : H → Public B K R H)
  (z : ∀ h, Producer (p h) t)

/-- One fixed program, witness and auxiliary distribution at each history.
No assertion about the probability of a failure or its location. -/
def SuccessTests : Prop :=
  ∀ h, ∃ w : ∀ i, FixedAirInputs.Witness (p h).m ((p h).statement i),
    ∀ test : H → Bool, ∃ b r,
      Nonempty (RawExecution.Realizes e (successEvent (p h) test) w b
        (r : Fin t → ReadStep R B K) (z h).extra (z h).run)

omit [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] in
theorem success_le (test : H → Bool) (h : H) :
    RawExecution.actual e (successEvent (p h) test) (z h).extra (z h).run t ≤
      ((actual e p z).apply (decision R test)).f h := by
  apply Law.mono (product (product (p h).prior (draws e)) (z h).extra)
  intro u
  let o := report (z h) u
  change MaskLawEndpoint.success (successEvent (p h) test) u.1.1 o +
    (if failed u.1 then (0:R) else 0) ≤
      (decision R test).f (deliver (p h) u.1 false o)
  rw [ite_self,Semiring.add_zero]
  unfold MaskLawEndpoint.success deliver
  cases o.2 with
  | none => exact ((decision R test).valid _).1
  | some _ => exact le_refl _

private theorem complement (s : Step R H) (test : H → Bool) (h : H) :
    (s.apply (decision R (fun x => !(test x)))).f h =
      1 - (s.apply (decision R test)).f h := by
  have neg (x : H) : mark R (!(test x)) = 1 - mark R (test x) := by
    cases test x <;> simp only [mark,Bool.not_false,Bool.not_true,if_true,
      Bool.false_eq_true,if_false] <;> grind
  change (s.law h).avg (fun i => mark R (!(test (s.next h i)))) = _
  simp only [neg, Law.sub, Law.const]
  rfl

/-- The one-sided estimate costs the original C.5 allowance for one
reply, even if the real response assigns an arbitrary history to abort. -/
theorem success_lower (runs : ∀ h, Producer (p h) (2^40))
    (ok : SuccessTests e p runs) (test : H → Bool) (h : H) :
    -e.f (1/2^72) < ((actual e p runs).apply (decision R test)).f h -
      ((simulated e p).apply (decision R test)).f h := by
  obtain ⟨w,hw⟩ := ok h
  obtain ⟨b,r,⟨proof⟩⟩ := hw test
  have lo := (RawExecution.one_request proof).1
  have same : ((simulated e p).apply (decision R test)).f h =
      MaskLawEndpoint.simulated e (successEvent (p h) test) :=
    simulated_score e p (decision R test) h
  rw [same]
  have le := success_le e p runs test h
  exact lt_of_lt_of_le lo (by grind only)

theorem success_bound (runs : ∀ h, Producer (p h) (2^40))
    (ok : SuccessTests e p runs) :
    Good (e.f (1/2^72)) (actual e p runs) (simulated e p) := by
  apply BooleanTests.good
  intro h test
  have lo := success_lower e p runs ok test h
  have hi := success_lower e p runs ok (fun x => !(test x)) h
  rw [complement,complement] at hi
  change -_ ≤ ((actual e p runs).apply (decision R test)).f h -
    ((simulated e p).apply (decision R test)).f h ∧
    ((actual e p runs).apply (decision R test)).f h -
    ((simulated e p).apply (decision R test)).f h ≤ _
  grind only

theorem success_sequential (schedule : List I) (plans : I → H → Public B K R H)
    (runs : ∀ i h, Producer (plans i h) (2^40))
    (ok : ∀ i ∈ schedule, SuccessTests e (plans i) (runs i))
    (score : Score R H) (h : H) :
    let diff := (iterate (schedule.map (fun i => actual e (plans i) (runs i))) score).f h -
      (iterate (schedule.map (fun i => simulated e (plans i))) score).f h
    let cost := (schedule.length:R)*e.f (1/2^72)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) :=
  RequestIteration.composed_map schedule (fun i => actual e (plans i) (runs i))
    (fun i => simulated e (plans i)) (fun i hi =>
      success_bound e _ _ (ok i hi)) score h

end
end Fastpq.Security.AdaptiveReplies
