import Boundary

/-!
The public policy acts on the shortened transcript with each designated
eighth word set to zero. Its next decision cannot observe a hidden lift.
-/
namespace Route.Transcript
open Terminal Terminal.Joint Setup Lean.Grind RankTwo.Transpose.DegreeCount
open Route.Packed Route.Boundary
open scoped Classical
variable {F E : Type} [Field F] [Field E]

def publicRow (v : Visible E) : Outer E := latent v (zeros 8)

def routed (P : Prefix E) : Prefix E where
  outer := policy 8 P.outer
  slots m := P.slots (publicRow (visible m))
  weights m := P.weights (publicRow (visible m))
  coins m := P.coins (publicRow (visible m))
  keep m t := P.keep (publicRow (visible m)) t

theorem project_lift (v : Visible E) (x : Vec E 8) :
    visible (latent v x) = v := by
  exact ((partition _ v x).mp rfl).1

variable (B : Coordinates F E) (P : Prefix E)

theorem guards (ok : Valid B P) : Valid B (routed P) := by
  intro m t keep
  let v := visible m
  obtain ⟨hg,hm⟩ := ok (publicRow v) t keep
  refine ⟨?_,hm⟩
  have hx := same_draws 8 P.outer v.1 (extra m)
  change Weighted.points 8 15 (routed P).outer (latent v (extra m)).1 =
    Weighted.points 8 15 P.outer (publicRow v).1 at hx
  have eq : m = latent v (extra m) := (partition _ _ _).mpr ⟨rfl,rfl⟩
  rw [←eq] at hx
  rw [hx]
  exact hg

variable (d : Alphabet F) (w : Private E)
theorem rejected (samples : List (Sample F E)) (v : Visible E) (t : Inner E)
    (no : ¬ P.keep (publicRow v) t) :
    Packed.released B (routed P) w samples v t = 0 := by
  unfold Packed.released
  induction samples with
  | nil => rfl
  | cons s xs ih =>
    rw [List.countP_cons,ih]
    simp only [Nat.zero_add,decide_eq_true_eq,ite_eq_right_iff]
    intro h
    exfalso
    apply no
    have hv := h.2.1
    have hk := h.1
    change P.keep (publicRow (visible (generate B (routed P) w s).1))
      (generate B (routed P) w s).2 at hk
    rw [hv, h.2.2] at hk
    exact hk

/-- Accepted counts are taken before conditioning on success. A single
    public decision fixes all the lifts of the shortened transcript. -/
theorem distribution (samples : List (Sample F E)) (i : Sample F E → Instance F E)
    (v : Visible E) (t : Inner E) (z : Readout E)
    (a : UniformAtPrefix d samples) (ok : Valid B P) (alphabet : Alphabet E)
    (quadratic : q alphabet = q d ^ 2) :
    jointCount d B (routed P) w samples i v t z =
      if P.keep (publicRow v) t then q d ^ 30 else 0 := by
  by_cases h : P.keep (publicRow v) t
  · rw [if_pos h]
    apply joint_size d B (routed P) w samples i v t z a (guards B P ok) _ alphabet quadratic
    intro x
    change P.keep (publicRow (visible (latent v x))) t
    rw [project_lift]
    exact h
  · rw [if_neg h,Boundary.same,rejected B P w samples v t h]

end Route.Transcript
#print axioms Route.Transcript.project_lift
#print axioms Route.Transcript.guards
#print axioms Route.Transcript.rejected
#print axioms Route.Transcript.distribution
