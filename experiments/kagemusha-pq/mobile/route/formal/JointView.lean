import Transcript
import FixedCubics

/-!
Joint counting after fixing the two independent reference seals and the
eight cubic words. The visible transcript has 204 quadratic words. The
extra view consists of X and V at the two endpoints and the tower point.
We count genuine block assignments, never an additional independent
delta draw. The transcript may depend on the block through the low fold.
-/
namespace Route.JointView
open Terminal Terminal.Joint Setup Lean.Grind RankTwo.Transpose.DegreeCount
open Route.Packed Route.Transcript Gap.BlockMask
open scoped Classical

variable {F E K : Type} [Field F] [Field E] [Field K]
variable (B : Coordinates F E) (P : Prefix E) (w : Block F → Private E)
variable (v : Visible E) (t : Inner E)

def retained (s : Sample F E) (p : Block F) :=
  let r := generate B (routed P) (w p) s
  (routed P).keep r.1 r.2 ∧ visible r.1 = v ∧ r.2 = t

variable (b : Gap.JointMask.Vec F) (a : Sample F E → Selection F E K)

/-- At a fixed visible target each history uses the same low linear
    form. Holding its value fixed must preserve the target event. The
    remaining draws may depend on that value and the hidden history. -/
structure Compatible : Prop where
  common : ∀ s r p, (a s).first (p,b) = (a r).first (p,b)
  stable : ∀ s p r, (a s).first (p,b) = (a s).first (r,b) →
    (retained B P w v t s p ↔ retained B P w v t s r)
  safe : ∀ s p, retained B P w v t s p → (a s).valid ((a s).first (p,b))

private structure Section (rep : E → Block F) : Prop where
  stable : ∀ s p d, (a s).first (p,b) = d →
    (retained B P w v t s p ↔ retained B P w v t s (rep d))
  safe : ∀ s d, retained B P w v t s (rep d) → (a s).valid d

/-- One valid selection makes the common low fold onto. Use its
    whole linear map even at deltas which follow other paths. -/
private theorem representatives (c : Compatible B P w v t b a) :
    ∃ rep, Section B P w v t b a rep := by
  by_cases any : ∃ s p, retained B P w v t s p
  · obtain ⟨s,p,h⟩ := any
    let d := (a s).first (p,b)
    have good : (a s).valid d := c.safe _ _ h
    obtain ⟨faithful, hs, ha, h18, ⟨M,h8⟩⟩ := good
    have onto (u : E) : ∃ r : Block F, (a s).first (r,b) = u := by
      let o : Batch E K := (0,0,0)
      obtain ⟨m,hm,_⟩ := unique_preimage ((a s).sample d) ((a s).fixed d)
        (a s).weights (a s).lift M h18 h8 faithful hs ha u o o o
      exact ⟨m.1, ((a s).preserves d m).symm.trans (congrArg Prod.fst hm)⟩
    let r := fun u => Classical.choose (onto u)
    have right (j : Sample F E) (u : E) : (a j).first (r u,b) = u :=
      (c.common j s _).trans (Classical.choose_spec (onto u))
    refine ⟨r, fun j m u eq => c.stable j m (r u) (eq.trans (right j u).symm), ?_⟩
    intro j u ok
    have valid := c.safe _ _ ok
    rw [right] at valid
    exact valid
  · have no (s : Sample F E) (p : Block F) : ¬ retained B P w v t s p :=
      fun h => any ⟨s,p,h⟩
    exact ⟨fun _ _ => 0, fun s p d _ => iff_of_false (no s p) (no s _),
      fun s _ h => False.elim (no s _ h)⟩

def seen (s : Sample F E) (p : Block F) (x z : Batch E K) :=
  let r := (a s).selected (p,b)
  r.2.1 = x ∧ r.2.2.2 = z

def hit (s : Sample F E) (p : Block F) (x z : Batch E K) :=
  retained B P w v t s p ∧ seen b a s p x z

variable (blocks : Alphabet (Block F)) (rep : E → Block F)
variable (x z : Batch E K)

private theorem orbit (c : Section B P w v t b a rep) (s : Sample F E) (d : E) :
    blocks.elems.countP (fun p => decide
      ((hit B P w v t b a s p x z) ∧ (a s).first (p,b) = d)) =
    if retained B P w v t s (rep d) then 1 else 0 := by
  by_cases h : retained B P w v t s (rep d)
  · rw [if_pos h]
    obtain ⟨p,hp,unique⟩ := (a s).unique_fixed b d x z (c.safe s d h)
    have eq : (fun q => decide
        ((hit B P w v t b a s q x z) ∧ (a s).first (q,b) = d)) =
        (fun q => q == p) := by
      funext q
      apply Bool.eq_iff_iff.mpr
      rw [decide_eq_true_eq,beq_iff_eq]
      constructor
      · rintro ⟨⟨_,hq⟩,hd⟩
        exact unique q (((a s).pair_spec b d ⟨q,hd⟩ x z).mp (Prod.ext hq.1 hq.2))
      · rintro rfl
        have hd : (a s).first (q,b) = d :=
          ((a s).preserves _ _).symm.trans (congrArg Prod.fst hp)
        refine ⟨⟨(c.stable _ _ _ hd).mpr h,?_⟩,hd⟩
        simp only [seen,hp,and_self]
    rw [eq,← List.count_eq_countP,blocks.once.count,if_pos (blocks.all p)]
  · rw [if_neg h,List.countP_eq_zero]
    intro p _
    rw [decide_eq_true_eq]
    exact fun hp => h ((c.stable _ _ _ hp.2).mp hp.1.1)

private theorem slice (c : Section B P w v t b a rep)
    (samples : List (Sample F E)) (d : E) :
    (cartesian samples blocks.elems).countP (fun r => decide
      ((hit B P w v t b a r.1 r.2 x z) ∧ (a r.1).first (r.2,b) = d)) =
    Packed.released B (routed P) (w (rep d)) samples v t := by
  unfold cartesian Packed.released
  induction samples with
  | nil => rfl
  | cons s xs ih =>
    rw [List.flatMap_cons,List.countP_append,List.countP_map,ih,List.countP_cons,Nat.add_comm]
    simp only [Function.comp_def,decide_eq_true_eq]
    apply congrArg (Nat.add _)
    rw [orbit B P w v t b a blocks rep x z c s d]
    unfold retained
    split <;> simp_all only

noncomputable def countView (samples : List (Sample F E)) :=
  (cartesian samples blocks.elems).countP (fun r => decide
    (hit B P w v t b a r.1 r.2 x z))

set_option exponentiation.threshold 512 in
/-- For fixed cubics, a particular retained tape and a particular (X,V)
    have p^32 preimages among p^456 draws. No extra factor is charged for
    the unreported U, whose value is determined for each history. -/
theorem distribution (f : Alphabet F) (e : Alphabet E)
    (samples : List (Sample F E)) (freshPads : UniformAtPrefix f samples)
    (size : q blocks = q f ^ 18) (quad : q e = q f ^ 2)
    (good : Valid B P) (c : Compatible B P w v t b a) :
    (cartesian samples blocks.elems).length = q f ^ 456 ∧
    countView B P w v t b a blocks x z samples =
      if P.keep (publicRow v) t then q f ^ 32 else 0 := by
  constructor
  · rw [cartesianSize, fresh f samples freshPads, ← show q blocks = blocks.elems.length from rfl,
      size, ← Nat.pow_add]
  obtain ⟨rep,cert⟩ := representatives B P w v t b a c
  unfold countView
  refine Eq.trans (parts (cartesian samples blocks.elems) e.elems
    (fun r => hit B P w v t b a r.1 r.2 x z)
    (fun r => (a r.1).first (r.2,b)) e.once e.all) ?_
  simp only [slice B P w v t b a blocks rep x z cert samples]
  by_cases h : P.keep (publicRow v) t
  · have each (d : E) : Packed.released B (routed P) (w (rep d)) samples v t = q f ^ 30 := by
      apply cardinality f B (routed P) _ samples v t freshPads (guards B P good) _ e quad
      intro y
      change P.keep (publicRow (visible (latent v y))) t
      rw [project_lift]
      exact h
    simp only [each, mass_const, if_pos h]
    change q e * _ = _
    rw [quad, ← Nat.pow_add]
  · simp only [rejected B P _ samples v t h, mass_const, Nat.mul_zero, if_neg h]

end Route.JointView
#print axioms Route.JointView.distribution
