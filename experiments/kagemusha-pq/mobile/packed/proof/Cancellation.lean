import Aggregate

/-!
Two additional four-lane base-field groups cancel the complete aggregate
polynomial coefficient by coefficient and vanish on the exposed samples.
-/
namespace FourLane
open Lean.Grind Coverage Interleave
open UniformMask (Conjugation)
variable {E : Type u} [Field E]

theorem product_bound (n : Nat) (z : E) (p : Coeff E) (bp : Bound (4*n) p) :
    Bound (4*(n+1)) (times 4 z p) := by
  rw [Nat.mul_succ]
  exact times_bound _ _ _ _ bp

theorem recover (n : Nat) (p : Coeff E) (z : E) (bp : Bound (4*n) p) :
    divide n (times 4 z p) z = p := by
  let a := times 4 z p
  have e : Equation 4 (pack 4 (slice 4 a)) (fun _ => 0) z p := by
    rw [pack_slice]
    intro i
    unfold a
    rw [remainder]
    split <;> grind
  have narrow : Narrow 4 (n+1) (slice 4 a) :=
    fun j _ => slice_bound 4 _ _ (product_bound n z p bp) j
  exact ((packing_iff 4 (n+1) (by decide) _ _ _ _ narrow bp).mp e).2.symm

theorem combine_product (a b z : E) (p q : Coeff E) :
    times 4 z (combine a b p q) = combine a b (times 4 z p) (times 4 z q) := by
  funext i
  unfold times combine
  split <;> grind

theorem combine_bound (m : Nat) (a b : E) (p q : Coeff E)
    (bp : Bound m p) (bq : Bound m q) : Bound m (combine a b p q) := by
  intro i hi
  rw [combine,bp i hi,bq i hi]
  grind

/-- Paired roots imply a formal multiple of the minimal-polynomial
factor written as (Y⁴−z)(Y⁴−σz). -/
theorem pair_factor (n : Nat) (z t : E) (ne : t ≠ z) (p : Coeff E)
    (bp : Bound (4*(n+2)) p) (hz : Lanes (n+2) p z) (ht : Lanes (n+2) p t) :
    ∃ r, Bound (4*n) r ∧ p = times 4 z (times 4 t r) := by
  have bd := divide_bound (n+1) p z
  have e := exact_division (n+1) p z bp hz
  have h : Lanes (n+1) (divide (n+1) p z) t := by
    intro j hj
    have v := ht j hj
    rw [← e,lane_product _ _ hj _ bd] at v
    grind
  refine ⟨_,divide_bound n (divide (n+1) p z) t,?_⟩
  rw [exact_division n _ t bd h,e]

/-- One of the two additional groups. Base membership, width,
sampled-row equality and all four zero claims are explicit. -/
def Mask (s : Conjugation E) (rs : List E) (n : Nat) (z : E) (u : Coeff E) :=
  Base s u ∧ Vanish rs n z u

theorem split_masks (s : Conjugation E) (rs : List E) (n : Nat) (z a b : E)
    (det : a*s.σ b-b*s.σ a ≠ 0) (base : ∀ y, y ∈ rs → s.σ y = y)
    (p : Coeff E) (bp : Bound (4*n) p) (rows : Rows n p rs)
    (hz : Lanes n p z) (ht : Lanes n p (s.σ z)) :
    ∃ u v, Mask s rs n z u ∧ Mask s rs n z v ∧ p = combine a b u v := by
  obtain ⟨u,v,bu,bv,d⟩ := decompose s a b p (4*n) det bp
  have hr (y : E) (hy : y ∈ rs) :
      eval (4*n) u y = 0 ∧ eval (4*n) v y = 0 := by
    apply decompose_at_zeros s a b p u v det d _ y (rows y hy)
    rw [base y hy,rows y hy]
  have hl (j : Nat) (hj : j < 4) :
      eval n (slice 4 u j) z = 0 ∧ eval n (slice 4 v j) z = 0 := by
    have parts : Decomposition s a b (slice 4 p j) (slice 4 u j) (slice 4 v j) :=
      ⟨base_slice s u d.left j,base_slice s v d.right j,fun i => d.combined (4*i+j)⟩
    exact decompose_at_zeros s a b _ _ _ det parts n z (hz j hj) (ht j hj)
  exact ⟨u,v,⟨d.left,bu,fun y hy => (hr y hy).1,fun j hj => (hl j hj).1⟩,
    ⟨d.right,bv,fun y hy => (hr y hy).2,fun j hj => (hl j hj).2⟩,funext d.combined⟩

/-- A constructive coefficient identity for fixed samples and weights.
Here q has length at most 4n and each raw group has length 4(n+1). -/
theorem compensate (s : Conjugation E) (rs : List E) (n : Nat) (z a b : E)
    (det : a*s.σ b-b*s.σ a ≠ 0) (base : ∀ y, y ∈ rs → s.σ y = y)
    (q : Coeff E) (hq : Vanish rs n (s.σ z) q) :
    ∃ u v, Mask s rs (n+1) z u ∧ Mask s rs (n+1) z v ∧
      times 4 z (fun i => -q i) = combine a b u v ∧
      ∀ i, q i + a * divide n u z i + b * divide n v z i = 0 := by
  let neg := fun i => -q i
  have hn : Vanish rs n (s.σ z) neg := by
    have e : neg = combine (-1) 0 q q := by funext i;unfold neg combine;grind
    rw [e]
    exact vanish_mix _ _ _ _ _ _ _ hq hq
  let p := times 4 z neg
  have bp := product_bound _ z _ hn.1
  have r : Rows (n+1) p rs := by
    intro y hy
    rw [show p = times 4 z neg from rfl,row_product n neg hn.1,hn.2.1 y hy]
    grind
  have l : Lanes (n+1) p z := by
    intro j hj
    rw [show p = times 4 z neg from rfl,lane_product n _ hj _ hn.1]
    grind
  have c : Lanes (n+1) p (s.σ z) := by
    intro j hj
    rw [show p = times 4 z neg from rfl,lane_product n _ hj _ hn.1,hn.2.2 j hj]
    grind
  obtain ⟨u,v,hu,hv,he⟩ := split_masks s rs _ z a b det base p bp r l c
  refine ⟨u,v,hu,hv,he,?_⟩
  let d := combine a b (divide n u z) (divide n v z)
  have bd := combine_bound _ a b _ _ (divide_bound n u z) (divide_bound n v z)
  have de : times 4 z d = times 4 z neg := by
    unfold d
    rw [combine_product,exact_division n u z hu.2.1 hu.2.2.2,
      exact_division n v z hv.2.1 hv.2.2.2,← he]
  have eq := congrArg (fun f => divide n f z) de
  dsimp only at eq
  rw [recover n d z bd,recover n neg z hn.1] at eq
  intro i
  have e := congrFun eq i
  unfold d combine neg at e
  grind

theorem aggregate_cancellation (s : Conjugation E) (rs : List E) (n : Nat) (z a b : E)
    (det : a*s.σ b-b*s.σ a ≠ 0) (base : ∀ y, y ∈ rs → s.σ y = y)
    (ts : List (Term s rs n z)) :
    ∃ u v, Mask s rs (n+1) z u ∧ Mask s rs (n+1) z v ∧
      times 4 z (fun i => -aggregate ts i) = combine a b u v ∧
      ∀ i, aggregate ts i + a * divide n u z i + b * divide n v z i = 0 :=
  compensate s rs n z a b det base (aggregate ts) (aggregate_vanish s rs n z base ts)

end FourLane
