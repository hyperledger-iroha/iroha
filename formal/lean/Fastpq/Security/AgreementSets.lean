import Fastpq.Security.InteractiveFri
import Fastpq.OpeningPrivacy

/-! Correlated agreement on specified sets. For small widths an elementary
incidence bound suffices. We keep a subset of the good scalars through b
successive choices of distinct positions, then interpolate on those positions.
This proves the last two q77 instances without a coding-theorem premise. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:

namespace Fastpq.Security.Agreement
open Lean.Grind Fastpq.GraphDegree
open Sumeragi.Availability.Interpolation (evaluate interpolatingPolynomial)
noncomputable section
open scoped Classical
variable {K : Type u}

/-- Scalar t has a degree < b explanation on the specified set. -/
structure Fits [Field K] (D : List K) (b : Nat) (words : List (K → K))
    (t : K) (A : List K) : Prop where
  subset : A ⊆ D
  unique : A.Nodup
  dense : D.length ≤ 6 * A.length
  explained : ∃ p, Represented b p ∧ ∀ x ∈ A, batch words t x = p x

def Common [Field K] (b : Nat) (words : List (K → K)) (A : List K) : Prop :=
  ∃ ps, ps.length = words.length ∧ (∀ p ∈ ps, Represented b p) ∧
    ∀ x ∈ A, values words x = values ps x

private theorem count_subset {U V : List K} (nd : U.Nodup) (sub : U ⊆ V) :
    U.length ≤ V.length := by
  induction U generalizing V with
  | nil => exact Nat.zero_le _
  | cons x U ih =>
    obtain ⟨fresh,unique⟩ := List.nodup_cons.mp nd
    have mem := sub (List.mem_cons_self ..)
    have sub' : U ⊆ V.erase x := by
      intro y hy
      exact (List.mem_erase_of_ne (show y ≠ x from fun eq => fresh (eq ▸ hy))).mpr
        (sub (List.mem_cons_of_mem _ hy))
    have h := ih unique sub'
    rw [List.length_erase_of_mem mem] at h
    have := List.length_pos_of_mem mem
    simp only [List.length_cons]
    omega

private theorem fresh_count {D S A : List K} (nd : A.Nodup) (sub : A ⊆ D)
    (dense : D.length ≤ 6 * A.length) (room : 42 * S.length ≤ D.length) :
    D.length ≤ 7 * tally D (fun x => flag (x ∈ A ∧ x ∉ S)) := by
  let U := agreeing D fun x => x ∈ A ∧ x ∉ S
  have h : A ⊆ S ++ U := by
    intro x hx
    by_cases hs : x ∈ S
    · exact List.mem_append_left _ hs
    · exact List.mem_append_right _ (on_agreeing.mpr ⟨sub hx,hx,hs⟩)
  have le := count_subset nd h
  rw [List.length_append] at le
  unfold U at le
  rw [agreeing_count] at le
  omega

/-- One more interpolation point retains at least a seventh of the scalars. -/
private theorem extend {D T X : List K} {A : K → List K} {m : Nat}
    (pos : 0 < D.length) (many : 7 * m < T.length)
    (row : ∀ t ∈ T, D.length ≤ 7 * tally D (fun x => flag (x ∈ A t ∧ x ∉ X))) :
    ∃ x ∈ D, x ∉ X ∧ m < (agreeing T (fun t => x ∈ A t)).length := by
  apply Classical.byContradiction
  intro none
  have lo := tally_mono (xs := T) (f := fun _ => D.length)
    (g := fun t => 7 * tally D (fun x => flag (x ∈ A t ∧ x ∉ X))) row
  rw [tally_const,tally_scale,tally_swap] at lo
  have hi : tally D (fun x => tally T (fun t => flag (x ∈ A t ∧ x ∉ X))) ≤
      D.length * m := by
    rw [← tally_const]
    apply tally_mono
    intro x hx
    by_cases old : x ∈ X
    · simp [flag,old,tally_const]
    · have bound : (agreeing T (fun t => x ∈ A t)).length ≤ m :=
        Nat.le_of_not_gt (fun h => none ⟨x,hx,old,h⟩)
      simpa [old,agreeing_count] using bound
  have mid := Nat.le_trans lo (Nat.mul_le_mul_left 7 hi)
  rw [Nat.mul_comm D.length,← Nat.mul_assoc] at mid
  exact Nat.not_le_of_lt (Nat.mul_lt_mul_of_pos_right many pos) mid

private theorem rectangle {D T X : List K} {A : K → List K} {m b : Nat}
    (pos : 0 < D.length) (room : 42 * (b-1) ≤ D.length)
    (rows : ∀ t ∈ T, A t ⊆ D ∧ (A t).Nodup ∧ D.length ≤ 6 * (A t).length)
    (nx : X.Nodup) (inc : ∀ t ∈ T, X ⊆ A t)
    (k : Nat) (size : X.length + k = b) (many : 7^k * m < T.length) :
    ∃ (Y U : List K), Y.Nodup ∧ Y.length = b ∧ U.Sublist T ∧
      m < U.length ∧ ∀ t ∈ U, Y ⊆ A t := by
  induction k generalizing T X with
  | zero => exact ⟨X,T,nx,by omega,.refl _,by simpa using many,inc⟩
  | succ k ih =>
    rw [Nat.pow_succ', Nat.mul_assoc] at many
    obtain ⟨x,_,fresh,large⟩ := extend (D := D) (A := A) (X := X) pos many
      (fun t ht => fresh_count (rows t ht).2.1 (rows t ht).1 (rows t ht).2.2 (by omega))
    obtain ⟨Y,U,nd,sz,sub,gt,h⟩ := ih (T := agreeing T (fun t => x ∈ A t))
      (fun t ht => rows t (on_agreeing.mp ht).1)
      (List.nodup_cons.mpr ⟨fresh,nx⟩)
      (fun t ht => List.cons_subset.mpr ⟨(on_agreeing.mp ht).2, inc t (on_agreeing.mp ht).1⟩)
      (by simp only [List.length_cons]; omega) large
    exact ⟨Y,U,nd,sz,sub.trans List.filter_sublist,gt,h⟩

/-- At most |D| m scalars can touch a point covered by ≤ m scalars. -/
private theorem frequent {D T : List K} {A : K → List K} {m : Nat}
    (sub : ∀ t ∈ T, A t ⊆ D) (many : D.length * m < T.length) :
    ∃ t ∈ T, ∀ x ∈ A t, m < (agreeing T (fun s => x ∈ A s)).length := by
  let cold (x : K) := (agreeing T (fun s => x ∈ A s)).length ≤ m
  let hit (t x : K) := flag (x ∈ A t ∧ cold x)
  apply Classical.byContradiction
  intro none
  have lo : tally T (fun _ => 1) ≤ tally T (fun t => tally D (hit t)) := by
    apply tally_mono
    intro t ht
    have witness : ∃ x ∈ A t, cold x := by
      apply Classical.byContradiction
      intro never
      exact none ⟨t,ht,fun x hx => Nat.lt_of_not_le (fun h => never ⟨x,hx,h⟩)⟩
    obtain ⟨x,hx,c⟩ := witness
    exact tally_at_least D (fun y => y ∈ A t ∧ cold y) x (sub t ht hx) ⟨hx,c⟩
  rw [tally_const,Nat.mul_one,tally_swap] at lo
  apply Nat.not_le_of_lt many
  refine Nat.le_trans lo ?_
  rw [← tally_const]
  apply tally_mono
  intro x _
  by_cases c : cold x
  · simp only [hit,c,and_true,← agreeing_count]
    exact c
  · simp [hit,c,flag,tally_const]

variable [Field K]

private theorem interpolate_words (xs : List K) (nd : xs.Nodup) (words : List (K → K)) :
    Common xs.length words xs := by
  induction words with
  | nil => exact ⟨[],rfl,by simp,fun _ _ => rfl⟩
  | cons w ws ih =>
    obtain ⟨ps,len,deg,hit⟩ := ih
    obtain ⟨p,small,eq⟩ := interpolatingPolynomial xs nd w
    refine ⟨(fun x => evaluate p x) :: ps,by simp [len],?_,?_⟩
    · intro f hf
      rcases List.mem_cons.mp hf with rfl|h
      · exact ⟨p,small,fun _ => rfl⟩
      · exact deg _ h
    · intro x hx
      simp only [values,List.map_cons,eq x hx]
      exact congrArg (List.cons _) (hit x hx)

theorem represented_batch {ps : List (K → K)} {b : Nat}
    (deg : ∀ p ∈ ps, Represented b p) (t : K) : Represented b (batch ps t) := by
  induction ps with
  | nil => exact PolynomialBounds.mono PolynomialBounds.zero (Nat.zero_le _)
  | cons w ws ih =>
    have sum := PolynomialBounds.add (deg w (.head _))
      (PolynomialBounds.scale (ih (fun p h => deg p (.tail _ h))) t)
    rw [Nat.max_self] at sum
    change Represented b (fun x => w x + t * batch ws t x)
    simpa only [CommSemiring.mul_comm t] using sum

/-- A shared set of b positions forces a single interpolant for each word.
For any point still covered by more than M scalars, equality as polynomials
in the scalar forces equality of all M+1 word values there. -/
theorem small {D T : List K} {b : Nat} {words : List (K → K)} {A : K → List K}
    (nd : T.Nodup) (pos : 0 < D.length) (room : 42 * (b-1) ≤ D.length)
    (rows : ∀ t ∈ T, Fits D b words t (A t))
    (many : 7^b * (D.length * (words.length-1)) < T.length) :
    ∃ t ∈ T, Common b words (A t) := by
  obtain ⟨Y,U,ny,size,sub,large,inc⟩ := rectangle (X := []) (A := A) pos room
    (fun t ht => ⟨(rows t ht).subset,(rows t ht).unique,(rows t ht).dense⟩)
    (by simp) (by simp) b (by simp) many
  obtain ⟨ps,len,deg,hit⟩ := interpolate_words Y ny words
  rw [size] at deg
  have at_scalar (s : K) (hs : s ∈ U) (x : K) (hx : x ∈ A s) :
      batch words s x = batch ps s x := by
    obtain ⟨p,rep,same⟩ := (rows s (sub.subset hs)).explained
    have eq := polynomial_unique rep (represented_batch deg s) Y ny (Nat.le_of_eq size.symm)
      (fun y hy => (same y (inc s hs hy)).symm.trans (congrArg (fun u => evaluate u s) (hit y hy)))
    exact (same x hx).trans (congrFun eq x)
  obtain ⟨t,ht,hot⟩ := frequent (A := A) (fun s hs => (rows s (sub.subset hs)).subset) large
  refine ⟨t,sub.subset ht,ps,len,deg,?_⟩
  intro x hx
  apply OpeningPrivacy.sameCoefficients _ _ (agreeing U (fun s => x ∈ A s))
    ((nd.sublist sub).sublist List.filter_sublist)
  · simp [values,len]
  · simp only [values,List.length_map]
    have := hot x hx
    omega
  · intro s hs
    obtain ⟨hu,ha⟩ := on_agreeing.mp hs
    exact at_scalar s hu x ha

end
end Fastpq.Security.Agreement

